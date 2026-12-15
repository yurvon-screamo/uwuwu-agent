//! Состояние публичной документации гостя (#2446): плоский список
//! статей встроенного гайда и открытый документ. Отдельно от
//! авторизованной вики: у гостя нет правок, вложений и ревизий.

/// Строка списка из DTO сервера: слаг, название статьи, группа (`##`).
#[derive(Debug, Clone, PartialEq)]
pub struct PublicEntry {
    pub slug: String,
    pub title: String,
    pub group: String,
}

/// Документ из DTO чтения сервера.
#[derive(Debug, Clone, PartialEq)]
pub struct PublicDoc {
    pub slug: String,
    pub title: String,
    pub body: String,
}

/// Состояние загрузки публичного списка.
#[derive(Clone, Default, PartialEq)]
pub(crate) enum PublicLoad {
    #[default]
    Loading,
    Loaded,
    Failed(String),
}

/// Состояние гостевого экрана документации.
#[derive(Default)]
pub(crate) struct PublicState {
    /// Заголовок справочника (H1 гайда) из DTO списка.
    pub(crate) guide_title: String,
    pub(crate) load: PublicLoad,
    pub(crate) entries: Vec<PublicEntry>,
    pub(crate) active: Option<String>,
    pub(crate) doc: Option<PublicDoc>,
    pub(crate) doc_loading: bool,
    pub(crate) doc_error: Option<String>,
    /// Запрос клиентского фильтра по загруженному списку.
    pub(crate) query: String,
    pub(crate) list_in_flight: bool,
}

/// Совпадение строки с запросом фильтра: подстрока в нижнем регистре
/// по названию, группе или слагу (как `filterDocs` в макете #2446).
pub(crate) fn entry_matches(entry: &PublicEntry, query_lower: &str) -> bool {
    query_lower.is_empty()
        || entry.title.to_lowercase().contains(query_lower)
        || entry.group.to_lowercase().contains(query_lower)
        || entry.slug.to_lowercase().contains(query_lower)
}
