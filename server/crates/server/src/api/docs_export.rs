//! Тул `docs_export_fences` (uwuwu#3003, NFT-1/UC-1): дословная выборка
//! фенсов вики-дока в файлы на диске — тело фенса байт-в-байт из ответа
//! сервера, модель текст не перепечатывает. Чистая нарезка —
//! `uwuwu_usecase::docs_fences`; дескриптор и диспетчер — в `tools.rs`.

use serde_json::Value;
use std::path::{Component, Path, PathBuf};
use uwuwu_usecase::{sanitize_slug, DocsView};

/// Максимальная длина токена языка.
const LANG_MAX: usize = 32;

fn arg_str(args: &Value, key: &str) -> String {
    args.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Экспорт фенсов дока: квитанция — источник (слаг, язык, doc_hash), каталог
/// и по строке на файл «имя байты хеш». Ноль фенсов — не отказ.
pub(super) async fn export(args: &Value, docs: &DocsView) -> Result<String, String> {
    let slug = sanitize_slug(&arg_str(args, "slug"));
    if slug.is_empty() {
        return Err("slug is required (nothing left after sanitization)".to_string());
    }
    let lang = arg_str(args, "lang");
    if lang.is_empty()
        || lang.len() > LANG_MAX
        || !lang
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '_'))
    {
        return Err(format!(
            "refused: lang — «{lang}» must be 1..={LANG_MAX} chars of [A-Za-z0-9+_-]; nothing was written"
        ));
    }
    let dir_raw = arg_str(args, "dir");
    let dir = PathBuf::from(&dir_raw);
    let depth_ok = dir
        .components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .count()
        >= 2;
    if dir_raw.is_empty() || !dir.is_absolute() || !depth_ok {
        return Err(format!(
            "refused: dir — «{dir_raw}» must be an absolute path of two or more components; nothing was written"
        ));
    }
    let md = docs.read(&slug).await.map_err(|e| e.to_string())?;
    let fences = uwuwu_usecase::docs_fences::extract_fences(&md, &lang);
    if !fences.is_empty() {
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("refused: dir — cannot create {}: {e}", dir.display()))?;
    }
    let ext = lang.to_ascii_lowercase();
    let mut files = Vec::new();
    let mut written = Vec::new();
    for f in &fences {
        let path = dir.join(format!("{}.{}", f.name, ext));
        // Отказ в середине: уже записанные файлы остаются на диске —
        // отказ обязан их назвать, молчаливый полу-экспорт хуже отката.
        if let Err(e) = write_file(&path, f.body.as_bytes()) {
            return Err(if written.is_empty() {
                format!("{e}; no file of «{slug}» was written")
            } else {
                format!(
                    "{e}; files already written and left on disk: {}",
                    written.join(", ")
                )
            });
        }
        written.push(format!("{}.{}", f.name, ext));
        files.push(format!(
            "{}.{ext} {} {}",
            f.name,
            f.body.len(),
            crate::db::doc_hash(&f.body)
        ));
    }
    let list = if files.is_empty() {
        String::new()
    } else {
        format!("\n{}", files.join("\n"))
    };
    Ok(format!(
        "exported {} fence(s) of «{slug}» (lang {lang}, doc_hash {}) to {}{list}",
        fences.len(),
        crate::db::doc_hash(&md),
        dir.display()
    ))
}

/// Запись файла: каталог на месте файла — отказ до записи.
fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if path.is_dir() {
        return Err(format!(
            "refused: target is a directory — {}; nothing was written",
            path.display()
        ));
    }
    std::fs::write(path, bytes).map_err(|e| format!("refused: write {}: {e}", path.display()))
}
