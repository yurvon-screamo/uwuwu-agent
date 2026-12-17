//! PG-контракт вики и импорта (uwuwu#2216, срезы S2/S4): CRUD, CAS-токены,
//! append, delete, листинги в порядке COLLATE "C", ревизии, идемпотентный
//! импорт снимка архива. Крейт бинарный — модули зеркалятся по #[path].

#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;
#[allow(dead_code)]
#[path = "../src/gherr.rs"]
mod gherr;

mod wiki;

use uwuwu_usecase::{UsecaseError, WikiRepo};
use wiki::postgres_wiki::PostgresWiki;

// PG-хелпер живёт в search/support зеркала; здесь — минимальный свой,
// чтобы не тащить семантику в вики-тесты. Логика та же: своя БД на тест.
async fn pg_wiki(label: &str) -> Option<(PostgresWiki, deadpool_postgres::Pool, String, String)> {
    let url = match std::env::var("TEST_DATABASE_URL") {
        Ok(v) if !v.trim().is_empty() => v,
        _ => {
            if std::env::var_os("CI").is_some() {
                panic!("TEST_DATABASE_URL обязателен под CI (PG-тесты #2216)");
            }
            eprintln!("SKIP: TEST_DATABASE_URL не задан — вики-тест «{label}» пропущен");
            return None;
        }
    };
    assert!(
        url.contains("localhost") || url.contains("127.0.0.1"),
        "TEST_DATABASE_URL обязан быть локальным (NFT-9)"
    );
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    // Имя ≤63 байт: Postgres обрезает идентификаторы, pid+nanos обязаны влезать (#2750).
    let dbname = format!(
        "uwuwu_w_{}_{}_{nanos}",
        &label[..label.len().min(24)],
        std::process::id()
    );
    let admin = db::open_pool(&url).expect("admin pool");
    {
        let client = admin.get().await.expect("admin client");
        client
            .execute(&format!("CREATE DATABASE \"{dbname}\""), &[])
            .await
            .expect("create test database");
    }
    admin.close();
    let test_url = replace_dbname(&url, &dbname);
    db::migrations::migrate(&test_url).await.expect("миграции");
    let pool = db::open_pool(&test_url).expect("test pool");
    Some((PostgresWiki::new(pool.clone()), pool, dbname, url))
}

fn replace_dbname(url: &str, dbname: &str) -> String {
    let (base, query) = match url.find('?') {
        Some(i) => (&url[..i], &url[i..]),
        None => (url, ""),
    };
    match base.rfind('/') {
        Some(i) => format!("{}/{dbname}{query}", &base[..i]),
        None => url.to_string(),
    }
}

async fn cleanup(pool: deadpool_postgres::Pool, dbname: String, admin_url: String) {
    pool.close();
    if let Ok(admin) = db::open_pool(&admin_url) {
        if let Ok(client) = admin.get().await {
            let _ = client
                .execute(
                    &format!("DROP DATABASE IF EXISTS \"{dbname}\" WITH (FORCE)"),
                    &[],
                )
                .await;
        }
        admin.close();
    }
}

const SLUG: &str = "Projects/uwuwu/Контракт";
const BODY: &str =
    "---\ntitle: Контракт\nlastmod: 2026-12-01T00:00:00+09:00\n---\n\n# Контракт\n\nтело\n";

#[tokio::test]
async fn write_read_list_and_shas_roundtrip() {
    let Some((wiki, pool, dbname, admin)) = pg_wiki("crud").await else {
        return;
    };
    wiki.write_doc(SLUG, BODY, "seed").await.expect("write");
    wiki.write_doc("Projects/uwuwu/ADR/ADR-1", "# ADR\n", "seed")
        .await
        .expect("write adr");
    wiki.write_doc("Experience/x", "# X\n", "seed")
        .await
        .expect("write x");

    assert_eq!(
        wiki.read_doc(SLUG).await.expect("read").as_deref(),
        Some(BODY)
    );
    assert_eq!(
        wiki.read_doc("Projects/uwuwu/Нет").await.expect("miss"),
        None
    );

    let snap = wiki
        .read_doc_with_sha(SLUG)
        .await
        .expect("snapshot")
        .expect("present");
    assert_eq!(snap.content, BODY);
    assert_eq!(
        snap.blob_sha.len(),
        40,
        "doc_hash — 40 hex: {}",
        snap.blob_sha
    );
    assert!(snap.blob_sha.bytes().all(|b| b.is_ascii_hexdigit()));

    assert_eq!(
        wiki.list_docs("Projects/uwuwu").await.expect("list"),
        vec!["Projects/uwuwu/ADR/ADR-1".to_string(), SLUG.to_string(),],
        "порядок COLLATE C (байты), папка раньше файла"
    );
    assert_eq!(wiki.list_docs(SLUG).await.expect("list exact").len(), 1);
    assert_eq!(wiki.list_docs("").await.expect("list all").len(), 3);

    let shas = wiki.doc_shas().await.expect("shas");
    assert_eq!(shas.len(), 3);
    assert_eq!(
        shas.iter().find(|(s, _)| s == SLUG).map(|(_, h)| h.clone()),
        Some(snap.blob_sha)
    );

    // SQL-фильтр (#2612): игла «тело» есть только в SLUG; тела остальных
    // доков в снимок не приходят, счётчики корпуса и префикса — отдельно.
    let snap = wiki.grep_docs("тело", "").await.expect("grep_docs");
    assert_eq!(snap.sha.len(), 40);
    assert_eq!(snap.total_docs, 3);
    assert_eq!(snap.docs_seen, 3);
    assert_eq!(snap.docs.len(), 1);
    assert!(snap
        .docs
        .iter()
        .any(|d| d.slug == SLUG && d.content == BODY));
    // Префикс без доков — честный ноль, корпус при этом жив.
    let miss = wiki
        .grep_docs("тело", "Нет/такого")
        .await
        .expect("prefix miss");
    assert_eq!(
        (miss.total_docs, miss.docs_seen, miss.docs.len()),
        (3, 0, 0)
    );
    // Игла нигде не встречается — доков с иглой нет, просмотрено все три.
    let absent = wiki
        .grep_docs("отсутствует", "")
        .await
        .expect("absent needle");
    assert_eq!((absent.docs_seen, absent.docs.len()), (3, 0));
    cleanup(pool, dbname, admin).await;
}

#[tokio::test]
async fn checked_write_honors_token_and_absent_row() {
    let Some((wiki, pool, dbname, admin)) = pg_wiki("cas").await else {
        return;
    };
    // Создание без токена — ок; с токеном поверх отсутствующей строки — DocAbsentAtRef.
    let err = wiki
        .write_doc_checked(
            SLUG,
            BODY,
            "x",
            Some("0123456789abcdef0123456789abcdef01234567"),
        )
        .await
        .expect_err("токен поверх отсутствующего дока — отказ");
    assert!(matches!(err, UsecaseError::DocAbsentAtRef(_)), "{err:?}");

    wiki.write_doc_checked(SLUG, BODY, "create", None)
        .await
        .expect("create без токена");
    let snap = wiki
        .read_doc_with_sha(SLUG)
        .await
        .expect("snap")
        .expect("doc");

    wiki.write_doc_checked(SLUG, "# v2\n", "update", Some(&snap.blob_sha))
        .await
        .expect("совпавший токен");
    let err = wiki
        .write_doc_checked(SLUG, "# v3\n", "race", Some(&snap.blob_sha))
        .await
        .expect_err("устаревший токен — RaceRef");
    assert!(matches!(err, UsecaseError::RaceRef(_)), "{err:?}");
    assert_eq!(
        wiki.read_doc(SLUG).await.expect("read").as_deref(),
        Some("# v2\n"),
        "отклонённая запись контент не тронула"
    );
    cleanup(pool, dbname, admin).await;
}

#[tokio::test]
async fn append_and_delete_semantics() {
    let Some((wiki, pool, dbname, admin)) = pg_wiki("append").await else {
        return;
    };
    let err = wiki
        .append_doc(SLUG, "строка", "a", "2026-12-10T00:00:00+09:00")
        .await;
    assert!(
        matches!(err, Err(UsecaseError::AppendMissing(_))),
        "{err:?}"
    );

    wiki.write_doc(SLUG, BODY, "seed").await.expect("write");
    let out = wiki
        .append_doc(SLUG, "новая запись", "a", "2026-12-10T00:00:00+09:00")
        .await
        .expect("append");
    assert!(out.lines > BODY.lines().count(), "{out:?}");
    let after = wiki.read_doc(SLUG).await.expect("read").expect("doc");
    assert!(
        after.contains("lastmod: 2026-12-10T00:00:00+09:00"),
        "{after}"
    );
    assert!(after.ends_with("новая запись\n"), "{after}");

    let snap = wiki
        .read_doc_with_sha(SLUG)
        .await
        .expect("snap")
        .expect("doc");
    let err = wiki
        .delete_doc(SLUG, "0123456789abcdef0123456789abcdef01234567", "d")
        .await
        .expect_err("чужой токен — RaceRef");
    assert!(matches!(err, UsecaseError::RaceRef(_)), "{err:?}");

    let commit = wiki
        .delete_doc(SLUG, &snap.blob_sha, "d")
        .await
        .expect("delete");
    assert_eq!(commit.commit_sha.len(), 40);
    assert_eq!(commit.post_check, uwuwu_usecase::PostCheck::ConfirmedAbsent);
    assert_eq!(wiki.read_doc(SLUG).await.expect("read"), None);
    let err = wiki
        .delete_doc(SLUG, &snap.blob_sha, "d")
        .await
        .expect_err("повторное удаление — DocAbsentAtRef");
    assert!(matches!(err, UsecaseError::DocAbsentAtRef(_)), "{err:?}");
    cleanup(pool, dbname, admin).await;
}

#[tokio::test]
async fn revisions_record_post_images_and_import_baseline() {
    let Some((wiki, pool, dbname, admin)) = pg_wiki("revisions").await else {
        return;
    };
    // Сид прежнего импортёра заменён прямой записью: ревизии пишет сам стор.
    wiki.write_doc(SLUG, BODY, "import").await.expect("seed");

    wiki.write_doc(SLUG, "# v2\n", "edit").await.expect("write");
    let client = pool.get().await.expect("client");
    let rows = client
        .query(
            "SELECT op, content FROM wiki_doc_revisions WHERE slug = $1 ORDER BY id",
            &[&SLUG],
        )
        .await
        .expect("revisions");
    let ops: Vec<(String, Option<String>)> = rows.iter().map(|r| (r.get(0), r.get(1))).collect();
    assert_eq!(ops.len(), 2, "{ops:?}");
    assert_eq!(ops[0].0, "write");
    assert_eq!(ops[0].1.as_deref(), Some(BODY), "пост-образ сида");
    assert_eq!(ops[1].0, "write");
    assert_eq!(ops[1].1.as_deref(), Some("# v2\n"));
    cleanup(pool, dbname, admin).await;
}

#[tokio::test]
async fn grep_docs_caps_refuse_loudly() {
    let Some((wiki, pool, dbname, admin)) = pg_wiki("caps").await else {
        return;
    };
    wiki.write_doc(SLUG, BODY, "seed").await.expect("write");
    wiki.write_doc("Experience/cap", "# Cap\n", "seed")
        .await
        .expect("write2");

    // Кап по числу доков: снимок из двух доков при капе 1 — громкий отказ.
    let mut values = uwuwu_usecase::runtime_values::test_values();
    values.docs_grep_docs_cap = 1;
    let _guard = uwuwu_usecase::runtime_values::override_for_test(values);
    let err = wiki.grep_docs("тело", "").await.expect_err("кап по докам");
    assert!(err.to_string().contains("docs cap"), "{err}");

    // Кап по байтам: корпус больше капа — тот же класс отказа.
    let mut values = uwuwu_usecase::runtime_values::test_values();
    values.docs_grep_text_cap_bytes = 10;
    let _guard = uwuwu_usecase::runtime_values::override_for_test(values);
    let err = wiki.grep_docs("тело", "").await.expect_err("кап по байтам");
    assert!(err.to_string().contains("text cap"), "{err}");
    drop(_guard);
    cleanup(pool, dbname, admin).await;
}

/// PG-эквивалент живого слаг-гарда по носителю (перенос из удалённого
/// slug_guard_live_e2e, Low ревью кода): файл и папка-тезка сосуществуют
/// в PG без файловой системы, листинг отдаёт обоих — пометку коллизии
/// ставит usecase-слой (DocsView), адаптер ничего не прячет.
#[tokio::test]
async fn file_and_folder_twins_coexist_in_listing() {
    let Some((wiki, pool, dbname, admin)) = pg_wiki("twins").await else {
        return;
    };
    wiki.write_doc("Projects/uwuwu/ADR", "# ADR файл\n", "seed")
        .await
        .expect("file twin");
    wiki.write_doc("Projects/uwuwu/ADR/ADR-001", "# ADR-001\n", "seed")
        .await
        .expect("folder twin");
    let list = wiki.list_docs("Projects/uwuwu").await.expect("list");
    assert!(list.iter().any(|s| s == "Projects/uwuwu/ADR"), "{list:?}");
    assert!(
        list.iter().any(|s| s == "Projects/uwuwu/ADR/ADR-001"),
        "{list:?}"
    );
    cleanup(pool, dbname, admin).await;
}

/// #2614 (UC-1/NFT-1): два одновременных insert после одного якоря на
/// живом PG получают разные последовательные ID (множество и уникальность;
/// физический порядок пары за один якорь контрактом не обещан); явный
/// дубль-шаблон и append дублем — отказы с неизменным документом.
#[tokio::test]
async fn concurrent_insert_row_issues_distinct_ids() {
    let Some((wiki, pool, dbname, admin)) = pg_wiki("insert").await else {
        return;
    };
    let body = "---\ntitle: Спека\nlastmod: 2026-12-01T00:00:00+09:00\n---\n\n\
                # Спека\n\n| ID | Рамка |\n|---|---|\n| UC-1 | а |\n";
    wiki.write_doc(SLUG, body, "seed").await.expect("seed");
    let other = PostgresWiki::new(pool.clone());
    let a = wiki.insert_numbered_row(
        SLUG,
        "| UC-1 |",
        uwuwu_usecase::IdClass::Uc,
        "| {id} | первая |",
        "ins a",
        "2026-12-15T00:00:00+09:00",
    );
    let b = other.insert_numbered_row(
        SLUG,
        "| UC-1 |",
        uwuwu_usecase::IdClass::Uc,
        "| {id} | вторая |",
        "ins b",
        "2026-12-15T00:00:00+09:00",
    );
    let (ra, rb) = tokio::join!(a, b);
    let mut ids = vec![
        ra.expect("insert a").issued_id,
        rb.expect("insert b").issued_id,
    ];
    ids.sort();
    assert_eq!(
        ids,
        vec!["UC-2".to_string(), "UC-3".to_string()],
        "множество ID"
    );
    let doc = wiki.read_doc(SLUG).await.expect("read").expect("doc");
    assert_eq!(doc.matches("| UC-2 |").count(), 1, "{doc}");
    assert_eq!(doc.matches("| UC-3 |").count(), 1, "{doc}");
    let err = wiki
        .insert_numbered_row(
            SLUG,
            "| UC-1 |",
            uwuwu_usecase::IdClass::Uc,
            "| UC-2 | дубль |",
            "dup",
            "2026-12-15T00:00:00+09:00",
        )
        .await
        .expect_err("явный дубль");
    assert!(err.to_string().contains("id-placeholder"), "{err}");
    assert_eq!(
        wiki.read_doc(SLUG).await.expect("read").as_deref(),
        Some(doc.as_str())
    );
    let err = wiki
        .append_doc(SLUG, "| UC-2 | дубль |", "a", "2026-12-15T00:00:00+09:00")
        .await
        .expect_err("append дубль");
    assert!(err.to_string().contains("duplicate-id"), "{err}");
    assert_eq!(
        wiki.read_doc(SLUG).await.expect("read").as_deref(),
        Some(doc.as_str())
    );
    // Plan S5: каждый отказ — без записи ревизии (сид+2 insert = 3).
    let client = pool.get().await.expect("client");
    let revs: i64 = client
        .query_one(
            "SELECT count(*) FROM wiki_doc_revisions WHERE slug = $1",
            &[&SLUG],
        )
        .await
        .expect("revisions count")
        .get(0);
    assert_eq!(revs, 3, "отказы ревизий не писали");
    drop(client);
    cleanup(pool, dbname, admin).await;
}

/// #2614 (тестер): PG-insert в несуществующий док — громкий отказ
/// insert-nonexistent, документа не появляется.
#[tokio::test]
async fn insert_row_into_missing_doc_refused() {
    let Some((wiki, pool, dbname, admin)) = pg_wiki("insertabsent").await else {
        return;
    };
    let err = wiki
        .insert_numbered_row(
            SLUG,
            "| UC-1 |",
            uwuwu_usecase::IdClass::Uc,
            "| {id} | новая |",
            "ins",
            "2026-12-15T00:00:00+09:00",
        )
        .await
        .expect_err("нет дока");
    assert!(
        err.to_string().contains("insert-nonexistent"),
        "ветка PG-адаптера: {err}"
    );
    assert_eq!(
        wiki.read_doc(SLUG).await.expect("read"),
        None,
        "док не создался"
    );
    cleanup(pool, dbname, admin).await;
}
