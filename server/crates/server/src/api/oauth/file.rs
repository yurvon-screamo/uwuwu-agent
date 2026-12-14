//! Файл DCR-регистраций (#1814): чтение с уликой, атомарная запись.
//! Битый файл — улика в сторону + громкий отказ (никакого «как пустой»:
//! ранбук велит править файл руками, опечатка не должна тихо всё снести).

use oauth_as::{Client, ScopeSet};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Запись файла: клиент, метка «авторизована», штамп обновления
/// и пауза (#2531 S5). При паузе клиент протоколу не виден:
/// authorize и выдача/обновление токенов запрещены, уже выданные
/// токены не отзываются (отзыв — удаление клиента). Default у
/// поля паузы: старые файлы читаются без миграции.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientRow {
    pub client: Client,
    #[serde(default)]
    pub authorized: bool,
    #[serde(default)]
    pub paused: bool,
    pub updated_ms: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ClientFile {
    #[serde(default)]
    pub clients: BTreeMap<String, ClientRow>,
}

/// Пустой DCR-scope заполняется конфигом: молчаливый отказ в подключении
/// хуже громкого. Вызывать под write_lock стора.
pub fn fill_empty_scopes(client: &mut Client, scope_fill: &[String]) {
    let allowed_empty = client.allowed_scopes.iter().next().is_none();
    let default_empty = client.default_scopes.iter().next().is_none();
    if !(allowed_empty && default_empty) {
        return;
    }
    if let Ok(fill) = ScopeSet::from_tokens(scope_fill.iter()) {
        client.allowed_scopes = fill.clone();
        client.default_scopes = fill;
    }
}

/// Чтение без побочных эффектов: нет файла — пусто; иначе — содержимое
/// или ошибка. Переименование битого файла — только через
/// `quarantine_corrupt` (старт), живые чтения файл не трогают.
pub fn read_clients(path: &Path) -> Result<ClientFile, oauth_as::StorageError> {
    use oauth_as::StorageError;
    match std::fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ClientFile::default()),
        Err(e) => Err(StorageError::new(format!("clients unreadable: {e}"))),
        Ok(raw) => serde_json::from_slice(&raw)
            .map_err(|e| StorageError::new(format!("clients corrupt: {e}"))),
    }
}

/// Карантин битого файла: улика рядом (`<имя>.corrupt-<unix сек>`,
/// удержание одной последней). Вызывает только старт — живые чтения
/// файл не переименовывают, иначе следующий старт видит «нет файла».
/// Возвращает true, если улика сохранена.
pub fn quarantine_corrupt(path: &Path) -> bool {
    let Ok(raw) = std::fs::read(path) else {
        return false;
    };
    if serde_json::from_slice::<ClientFile>(&raw).is_ok() {
        return false;
    }
    preserve_corrupt(path)
}

/// Атомарная запись: tmp + fsync + rename (по образцу `state.rs`).
/// Вызывать только под `write_lock` стора.
pub fn save_clients(path: &Path, file: &ClientFile) -> Result<(), oauth_as::StorageError> {
    use oauth_as::StorageError;
    let raw = serde_json::to_vec_pretty(file)
        .map_err(|e| StorageError::new(format!("clients serialize: {e}")))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| StorageError::new(format!("clients mkdir: {e}")))?;
    }
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp)
        .map_err(|e| StorageError::new(format!("clients write tmp: {e}")))?;
    use std::io::Write;
    f.write_all(&raw)
        .map_err(|e| StorageError::new(format!("clients write tmp: {e}")))?;
    f.sync_all()
        .map_err(|e| StorageError::new(format!("clients sync tmp: {e}")))?;
    drop(f);
    std::fs::rename(&tmp, path).map_err(|e| StorageError::new(format!("clients rename: {e}")))?;
    if let Some(dir) = path.parent() {
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
    }
    Ok(())
}

/// Улика битого файла — как `preserve_corrupt_state` в `state.rs`.
/// Возвращает true, только если улика реально сохранена.
fn preserve_corrupt(path: &Path) -> bool {
    let base = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("oauth-clients.json")
        .to_string();
    let prefix = format!("{base}.corrupt-");
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let backup = path.with_file_name(format!("{prefix}{stamp}"));
    if let Some(dir) = path.parent() {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().starts_with(&prefix) {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
    }
    if let Err(e) = std::fs::rename(path, &backup) {
        tracing::warn!(event = "oauth.corrupt_preserve_failed", error = %e, "улика не сохранена");
        return false;
    }
    true
}
