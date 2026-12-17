//! Слаг-гард write-путей вики (#1613): запись по неполному слагу не
//! создаёт файл вне структуры. Ветки отказа: root-prefix (корень вики —
//! закрытый набор папок; одно-сегментный таргет — файл в корне),
//! parent-collision (родитель — живой файл и не папка), suffix-collision
//! (живой док с совпавшим путём-хвостом). Чистый предикат по живому
//! дереву слагов; проводка — тул-слой docs_write/docs_append. Родня
//! fm_guard: чистые функции в usecase, честное имя ветки в ответе тула.

/// Корень вики — закрытый набор (contents API, сверка 25.11.2026).
/// Динамический вывод первых сегментов дерева отвергнут: один паразит
/// легализует семью; новая корневая папка — осознанная правка кода.
/// Папка кронов — [pipeline] cron_dir загруженного конфига (uwuwu#1798).
pub const ROOT_FOLDERS: [&str; 3] = ["Experience", "Projects", "person"];

pub fn root_folders() -> Vec<String> {
    let mut roots: Vec<String> = ROOT_FOLDERS.iter().map(|s| (*s).to_string()).collect();
    roots.insert(2, crate::runtime_values::cron_dir());
    roots
}

/// Вердикт предиката — ветка отказа с кандидатами или чисто.
#[derive(Debug, PartialEq, Eq)]
pub enum SlugVerdict {
    /// Коллизий нет — прежнее поведение записи.
    Clear,
    /// Одно-сегментный таргет (файл в корне вики) либо первый сегмент
    /// вне ROOT_FOLDERS. Кандидаты — живые доки с совпавшим хвостом
    /// (класс «совпавший тайтл» #1219).
    RootPrefix(Vec<String>),
    /// Родительский путь — живой файл и при этом не папка (детей нет).
    /// Легаси-стем «файл + папка» записывать под собой разрешает.
    ParentCollision(String),
    /// Живой док, чей путь строго длиннее с границей по слешу и хвостом
    /// равным таргету (вырожденный класс вложенного корнеимени).
    SuffixCollision(Vec<String>),
}

/// Живые доки, чей путь — строго более длинный с границей по слешу, чей
/// хвост равен таргету. Единый источник кандидатов: ветка RootPrefix
/// предиката и append-тул при AppendMissing.
pub fn suffix_candidates(target: &str, live: &[String]) -> Vec<String> {
    let tail = format!("/{target}");
    live.iter()
        .filter(|l| l.len() > target.len() && l.ends_with(&tail))
        .cloned()
        .collect()
}

/// Живые доки с тем же последним сегментом, что у таргета, но другим
/// полным путём (класс миграции #2722: Experience/cli/… переехал в
/// Projects/uwuwu/…, имя файла сохранено). Точное совпадение таргета
/// исключено. Переименование последнего сегмента не ловится — честный
/// остаток эвристики; совпавшие имена нескольких статей перечисляются
/// все, выбор за читателем отказа.
pub fn last_segment_candidates(target: &str, live: &[String]) -> Vec<String> {
    let base = target.rsplit('/').next().unwrap_or_default();
    if base.is_empty() {
        return Vec::new();
    }
    live.iter()
        .filter(|l| l.as_str() != target && l.rsplit('/').next() == Some(base))
        .cloned()
        .collect()
}

/// Ветвление: root → parent → suffix → clear. Точное совпадение таргета
/// с элементом дерева ни в одну ветку не попадает (суффикс — строго
/// длиннее, родитель — другой путь): противоречие устаревшего дерева с
/// авторитетным чтением разрешается на проводке (read-first).
pub fn check(target: &str, live: &[String]) -> SlugVerdict {
    if !target.contains('/') || !root_folders().iter().any(|r| r == root_segment(target)) {
        return SlugVerdict::RootPrefix(suffix_candidates(target, live));
    }
    // parent-collision по всем префиксам пути: живой файл без детей на
    // любом уровне делает запись под собой невозможной (файл ≠ папка) —
    // иначе глубокий путь рождает папку рядом с файлом, новую пару
    // «файл + папка» того же класса
    let segments: Vec<&str> = target.split('/').collect();
    for depth in 1..segments.len() {
        let parent = segments[..depth].join("/");
        if !live.iter().any(|l| l == &parent) {
            continue;
        }
        let prefix = format!("{parent}/");
        if !live.iter().any(|l| l.starts_with(&prefix)) {
            return SlugVerdict::ParentCollision(parent);
        }
    }
    let candidates = suffix_candidates(target, live);
    if candidates.is_empty() {
        SlugVerdict::Clear
    } else {
        SlugVerdict::SuffixCollision(candidates)
    }
}

/// Root-ветка без дерева: одно-сегментный таргет (файл в корне вики) или
/// корень вне канона. Доступна при сбое чтения (существование неизвестно)
/// — ни от чтения, ни от дерева не зависит; кандидатов в этом окне нет.
/// None — root-проверка пройдена.
pub fn check_root(target: &str) -> Option<Vec<String>> {
    if target.contains('/') && root_folders().iter().any(|r| r == root_segment(target)) {
        return None;
    }
    Some(Vec::new())
}

fn root_segment(target: &str) -> &str {
    target.split('/').next().unwrap_or_default()
}
