//! Юнит-матрица blob-канала (#1292): лимит, дедуп-ключ, content-type,
//! идемпотентность, громкость отказа без конфига.

use super::{content_type_for, normalize_asset_name, sha8_hex, BlobLimits, BlobPlace, BlobUseCase};

/// Фикстур лимитов из `[blob]` — значения совпадают с живым носителем.
fn limits() -> BlobLimits {
    BlobLimits {
        max_bytes: 20 * 1024 * 1024,
        presign_ttl_secs: 7 * 24 * 60 * 60,
        presign_put_ttl_secs: 5 * 60,
        attachment_max_bytes: 100 * 1024 * 1024,
        attachment_gc_ttl_secs: 604_800,
    }
}
use crate::error::UsecaseError;
use async_trait::async_trait;
use std::sync::{Arc, Mutex};
use uwuwu_domain::BlobKey;

/// Пишет всё, что движок отдал наружу: реальные `put` (байты через сервер)
/// и вызовы `presign_put_url` (подпись на ключ). Разделение нужно, чтобы
/// пин пресайн-режима отличал «сервер получил байты» от «сервер только
/// подписал ключ, байты пойдут из shell».
#[derive(Default)]
struct RecordingStore {
    puts: Mutex<Vec<(String, Vec<u8>)>>,
    put_signatures: Mutex<Vec<(String, String)>>,
}

#[async_trait]
impl super::BlobStore for RecordingStore {
    async fn put(
        &self,
        key: &BlobKey,
        _content_type: &str,
        bytes: &[u8],
    ) -> crate::error::UsecaseResult<()> {
        self.puts
            .lock()
            .expect("lock")
            .push((key.as_str().to_string(), bytes.to_vec()));
        Ok(())
    }
    async fn get(&self, key: &BlobKey) -> crate::error::UsecaseResult<Vec<u8>> {
        self.puts
            .lock()
            .expect("lock")
            .iter()
            .find(|(stored, _)| stored == key.as_str())
            .map(|(_, bytes)| bytes.clone())
            .ok_or_else(|| UsecaseError::Blob(format!("get {}: no such object", key.as_str())))
    }
    async fn head(&self, key: &BlobKey) -> crate::error::UsecaseResult<Option<u64>> {
        Ok(self
            .puts
            .lock()
            .expect("lock")
            .iter()
            .find(|(stored, _)| stored == key.as_str())
            .map(|(_, bytes)| bytes.len() as u64))
    }
    async fn delete(&self, key: &BlobKey) -> crate::error::UsecaseResult<()> {
        self.puts
            .lock()
            .expect("lock")
            .retain(|(stored, _)| stored != key.as_str());
        Ok(())
    }
    fn presign_get_url(&self, key: &BlobKey) -> String {
        format!("presigned://{}", key.as_str())
    }
    fn presign_put_url(&self, key: &BlobKey, content_type: &str) -> String {
        self.put_signatures
            .lock()
            .expect("lock")
            .push((key.as_str().to_string(), content_type.to_string()));
        format!("presigned-put://{}", key.as_str())
    }
}

fn place(filename: &str) -> BlobPlace {
    BlobPlace {
        project: "uwuwu".to_string(),
        task: Some(1292),
        filename: filename.to_string(),
    }
}

fn case_with_store() -> (BlobUseCase, Arc<RecordingStore>) {
    let store = Arc::new(RecordingStore::default());
    (BlobUseCase::ready(store.clone(), limits()), store)
}

fn ready_case() -> BlobUseCase {
    case_with_store().0
}

#[tokio::test]
async fn place_builds_dedup_key_and_returns_presigned_url() {
    let case = ready_case();
    let bytes = b"\x89PNG-bytes";
    let receipt = case
        .place(&place("скрин от МПНЧ.png"), bytes)
        .await
        .expect("place ok");
    assert_eq!(receipt.content_type, "image/png");
    assert_eq!(receipt.size, bytes.len());
    let key = receipt.key.clone();
    let tail = key
        .strip_prefix("blobs/uwuwu/1292/")
        .unwrap_or_default()
        .to_string();
    assert!(!tail.is_empty(), "ключ в сегменте задачи: {key}");
    assert!(tail.starts_with(&sha8_hex(bytes)), "дедуп-сегмент: {key}");
    assert!(tail.ends_with("скрин от МПНЧ.png"), "имя сохранено: {key}");
    assert_eq!(receipt.url, format!("presigned://{key}"));
}

#[test]
fn reserve_builds_fresh_key_with_both_presigned_urls() {
    let case = ready_case();
    let first = case.reserve(&place("скрин от МПНЧ.png")).expect("first");
    let second = case.reserve(&place("скрин от МПНЧ.png")).expect("second");

    assert_eq!(first.content_type, "image/png");
    assert_eq!(first.put_ttl_secs, limits().presign_put_ttl_secs);
    let tail = first
        .key
        .strip_prefix("blobs/uwuwu/1292/")
        .unwrap_or_default();
    assert!(tail.ends_with("-скрин от МПНЧ.png"), "{tail}");
    assert_eq!(first.put_url, format!("presigned-put://{}", first.key));
    assert_eq!(first.url, format!("presigned://{}", first.key));
    assert_ne!(first.key, second.key, "каждая загрузка — новый ключ");
}

/// Главное НФТ смены: байты не проходят через сервер. Резервирование
/// подписывает ключ, но не зовёт `put`; Content-Type в подписи совпадает
/// с тем, что квитанция отдаёт агенту для shell-заливки. Сегмент ключа —
/// настоящий UUID v4, а не любая 8-символьная строка.
#[test]
fn reserve_signs_one_key_per_upload_and_never_sends_bytes_to_store() {
    let (case, store) = case_with_store();
    let first = case.reserve(&place("скрин.png")).expect("first");
    let second = case.reserve(&place("скрин.png")).expect("second");

    assert!(
        store.puts.lock().expect("lock").is_empty(),
        "резервирование не шлёт байты на носитель — агент заливает их сам"
    );
    let signed = store.put_signatures.lock().expect("lock");
    assert_eq!(signed.len(), 2, "одна PUT-подпись на каждый резерв");
    assert_eq!(signed[0].0, first.key);
    assert_eq!(signed[1].0, second.key);
    assert_eq!(signed[0].1, first.content_type);
    assert_eq!(signed[1].1, second.content_type);
    drop(signed);

    let tail = first
        .key
        .strip_prefix("blobs/uwuwu/1292/")
        .expect("ключ в сегменте задачи");
    let id = uuid::Uuid::parse_str(&tail[..36]).expect("UUID в сегменте ключа");
    assert_eq!(id.get_version_num(), 4, "свежий UUID v4: {tail}");
    assert!(
        tail[36..].starts_with('-'),
        "разделитель id и имени: {tail}"
    );
}

#[test]
fn reserve_sanitizes_filename_and_rejects_missing_config() {
    let case = ready_case();
    let reserved = case.reserve(&place("../../etc/passwd")).expect("санитайз");
    let segments: Vec<&str> = reserved.key.split('/').collect();
    assert_eq!(segments.len(), 4, "{}", reserved.key);
    assert!(
        segments
            .iter()
            .all(|s| !s.is_empty() && *s != "." && *s != ".."),
        "сегменты безопасны: {}",
        reserved.key
    );

    let missing = BlobUseCase::missing(vec!["UWUWU_S3_SECRET".to_string()], limits());
    let err = missing
        .reserve(&place("a.png"))
        .expect_err("громкий отказ без конфига");
    assert!(matches!(
        err,
        crate::error::UsecaseError::BlobNotConfigured(_)
    ));
}

#[tokio::test]
async fn same_file_placed_twice_lands_on_same_key() {
    // Идемпотентность: тот же контент + то же имя → тот же ключ
    // (sha8 + имя); имя в ключе — дедуп в рамках каталога.
    let case = ready_case();
    let first = case
        .place(&place("a.png"), b"identical")
        .await
        .expect("first");
    let second = case
        .place(&place("a.png"), b"identical")
        .await
        .expect("second");
    assert_eq!(first.key, second.key);
    let other = case
        .place(&place("a.png"), b"changed")
        .await
        .expect("other bytes");
    assert_ne!(first.key, other.key, "другой контент — другой ключ");
}

#[tokio::test]
async fn over_limit_file_is_a_loud_rejection() {
    let case = ready_case();
    let err = case
        .place(&place("big.bin"), &vec![0u8; limits().max_bytes + 1])
        .await
        .expect_err("громкий отказ");
    assert!(matches!(err, UsecaseError::BlobTooBig(_)), "{err}");
}

#[tokio::test]
async fn unconfigured_channel_names_missing_env_vars() {
    let case = BlobUseCase::missing(
        vec![
            "UWUWU_S3_ENDPOINT".to_string(),
            "UWUWU_S3_SECRET".to_string(),
        ],
        limits(),
    );
    let err = case
        .place(&place("a.png"), b"x")
        .await
        .expect_err("громкий отказ");
    match err {
        UsecaseError::BlobNotConfigured(msg) => {
            assert!(msg.contains("UWUWU_S3_ENDPOINT"), "{msg}");
            assert!(msg.contains("UWUWU_S3_SECRET"), "{msg}");
        }
        other => panic!("не тот класс: {other}"),
    }
}

#[tokio::test]
async fn unsanitized_filename_stays_single_component() {
    let case = ready_case();
    let receipt = case
        .place(&place("../../etc/passwd"), b"x")
        .await
        .expect("санитайз нейтрализует сепараторы");
    // Контракт BlobKey: ни один СЕГМЕНТ ключа не равен "."/".."
    // (подстрока ".." внутри нейтрализованного имени — не путь).
    let segments: Vec<&str> = receipt.key.split('/').collect();
    assert_eq!(segments.len(), 4, "4 сегмента: {}", receipt.key);
    assert!(
        segments
            .iter()
            .all(|s| *s != "." && *s != ".." && !s.is_empty()),
        "сегменты безопасны: {}",
        receipt.key
    );
}

#[tokio::test]
async fn fresh_url_resigns_by_key() {
    let case = ready_case();
    let key = BlobKey::parse("blobs/uwuwu/misc/a1b2c3d4-x.png").expect("валидный ключ");
    assert_eq!(
        case.fresh_url(&key).expect("fresh ok"),
        "presigned://blobs/uwuwu/misc/a1b2c3d4-x.png"
    );
}

#[test]
fn content_type_covers_screens_and_docs() {
    assert_eq!(content_type_for("скрин.png"), "image/png");
    assert_eq!(content_type_for("фото.JPG"), "image/jpeg");
    assert_eq!(content_type_for("runbook.md"), "text/plain");
    assert_eq!(content_type_for("chart.svg"), "image/svg+xml");
    assert_eq!(content_type_for("no-extension"), "application/octet-stream");
}

/// Приём текста по blob-ключу: байты читает сервер, агент не экранирует
/// большой литерал. Кавычки, слеши, переносы строк и кириллица доезжают
/// байт-в-байт — ровно тот случай, который ломал JS-строку в Code Mode.
#[tokio::test]
async fn read_text_returns_the_exact_uploaded_text() {
    let case = ready_case();
    let text = "## Итог\n\nкавычки \" и ' и ` и \\ и /;\nemoji 🎯; кириллица\n\n— хвост\n";
    let receipt = case
        .place(&place("report.md"), text.as_bytes())
        .await
        .expect("place ok");
    assert_eq!(case.read_text(&receipt.key).await.expect("read ok"), text);
}

#[tokio::test]
async fn read_text_refuses_non_utf8_invalid_key_and_missing_object() {
    let case = ready_case();
    let receipt = case
        .place(&place("bytes.bin"), &[0xff, 0xfe, 0x00])
        .await
        .expect("place ok");
    let err = case
        .read_text(&receipt.key)
        .await
        .expect_err("не UTF-8 — отказ");
    assert!(matches!(err, UsecaseError::Blob(_)), "{err}");
    assert!(err.to_string().contains("not UTF-8"), "{err}");

    for bad in ["../etc/passwd", "blobs/uwuwu/1292/../x", "assets/../etc"] {
        let err = case.read_text(bad).await.expect_err("ключ не прошёл гард");
        assert!(matches!(err, UsecaseError::BlobBadKey(_)), "{bad}: {err}");
    }

    let absent = "blobs/uwuwu/1292/a1b2c3d4-absent.md";
    let err = case
        .read_text(absent)
        .await
        .expect_err("объекта нет — отказ");
    assert!(matches!(err, UsecaseError::Blob(_)), "{err}");
}

#[tokio::test]
async fn read_text_refuses_empty_and_whitespace_objects() {
    let (case, store) = case_with_store();
    // Дедуп-ключ place() высчитывает по байтам; пустые объекты сюда
    // кладём напрямую — ровно то, что остаётся после промашной заливки.
    let empty_key = "blobs/uwuwu/1292/aaaaaaaa-empty.md";
    let blank_key = "blobs/uwuwu/1292/bbbbbbbb-blank.md";
    {
        let mut puts = store.puts.lock().expect("lock");
        puts.push((empty_key.to_string(), Vec::new()));
        puts.push((blank_key.to_string(), b" \n\t ".to_vec()));
    }
    for key in [empty_key, blank_key] {
        let err = case
            .read_text(key)
            .await
            .expect_err("пустой объект — отказ, а не пустое тело");
        assert!(matches!(err, UsecaseError::Blob(_)), "{key}: {err}");
        assert!(err.to_string().contains("empty"), "{key}: {err}");
    }
}

#[tokio::test]
async fn read_text_refuses_an_object_over_the_blob_limit() {
    let (case, store) = case_with_store();
    // place() лимит проверяет на записи; читающий путь обязан держать
    // тот же потолок — объект мог быть залит пресайном вне сервера.
    let key = "blobs/uwuwu/1292/cccccccc-huge.md";
    store
        .puts
        .lock()
        .expect("lock")
        .push((key.to_string(), vec![b'x'; limits().max_bytes + 1]));
    let err = case
        .read_text(key)
        .await
        .expect_err("сверх лимита — громкий отказ");
    assert!(matches!(err, UsecaseError::BlobTooBig(_)), "{err}");
}

/// Санитайз имени (#1171, переезд в blob-канал #2318 S1): сепараторы
/// сплющены в один компонент, вырожденное имя — фолбэк `file-<stamp>.bin`.
#[test]
fn normalize_asset_name_flattens_and_falls_back() {
    assert_eq!(
        normalize_asset_name(Some("../../etc/passwd"), "1"),
        ".._.._etc_passwd"
    );
    assert_eq!(normalize_asset_name(Some(".."), "222"), "file-222.bin");
    assert_eq!(normalize_asset_name(None, "333"), "file-333.bin");
    assert_eq!(normalize_asset_name(Some("скрин.png"), "111"), "скрин.png");
}

#[tokio::test]
async fn read_text_without_config_is_a_loud_refusal() {
    let case = BlobUseCase::missing(vec!["UWUWU_S3_ENDPOINT".to_string()], limits());
    let err = case
        .read_text("blobs/uwuwu/1292/a1b2c3d4-x.md")
        .await
        .expect_err("громкий отказ без конфига");
    assert!(matches!(err, UsecaseError::BlobNotConfigured(_)), "{err}");
}
