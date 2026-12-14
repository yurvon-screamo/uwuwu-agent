//! Состояние вики-экранов (#2414): дерево `Структура` из слагов,
//! производный блок «Вложения» из markdown-ссылок тела, черновик
//! правки. Чистые функции + состояние; рендер — `app_wiki`.

use std::collections::BTreeSet;

/// Документ из DTO чтения сервера: fm уже нарезан сервером.
#[derive(Debug, Clone, PartialEq)]
pub struct WikiDoc {
    pub slug: String,
    pub title: String,
    pub updated: String,
    pub body: String,
    pub blob_sha: String,
}

/// Состояние загрузки списка префикса.
#[derive(Default, PartialEq)]
pub(crate) enum WikiLoad {
    #[default]
    Loading,
    Loaded,
    Failed(String),
}

/// Контекст вики: документация проекта или глобальный опыт.
/// Едет тегом в каждом канальном ответе (#2414 ревью Common-1):
/// ответ применяется только к состоянию своего контекста.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WikiCtx {
    Docs,
    Experience,
}

impl WikiCtx {
    /// Цель вложения этого контекста (#2414 ревью Common-2): пара
    /// «текст + attach-состояние» и сегмент загрузки — строго свой контекст.
    pub(crate) fn attach_target(self) -> crate::attach::AttachTarget {
        match self {
            WikiCtx::Docs => crate::attach::AttachTarget::WikiDocsBody,
            WikiCtx::Experience => crate::attach::AttachTarget::WikiExpBody,
        }
    }

    /// Префикс стора контекста (`Projects/{p}` или `Experience`).
    pub fn prefix(self, project: &str) -> String {
        match self {
            WikiCtx::Docs => format!("Projects/{project}"),
            WikiCtx::Experience => "Experience".to_string(),
        }
    }
}

/// Черновик формы правки/создания (инлайн-форма мока).
pub(crate) struct WikiEdit {
    pub(crate) title: String,
    pub(crate) path: String,
    pub(crate) body: String,
    /// None — новый документ; Some — sha открытого документа.
    pub(crate) expected_sha: Option<String>,
    pub(crate) move_from: Option<String>,
    pub(crate) is_new: bool,
    /// Новый документ открывается просмотром пустого документа
    /// эталона (#2531 S7), а не формой: карандаш переключает в форму.
    pub(crate) viewing_new: bool,
    pub(crate) attach: crate::attach::AttachState,
    pub(crate) error: Option<String>,
    pub(crate) saving: bool,
}

impl WikiEdit {
    /// Пара (тело, attach-состояние) для маршрутизации вложений.
    pub(crate) fn pair(&mut self) -> (&mut String, &mut crate::attach::AttachState) {
        (&mut self.body, &mut self.attach)
    }
    /// Изменён ли черновик относительно открытого документа.
    pub fn dirty_vs(&self, doc: &WikiDoc) -> bool {
        self.title != doc.title || self.body != doc.body || normalize_path(&self.path) != doc.slug
    }
}

/// Состояние одного контекста (Документация проекта или Опыт).
#[derive(Default)]
pub(crate) struct WikiState {
    /// Префикс, для которого загружены данные (`Projects/{p}`/`Experience`).
    pub(crate) context_key: String,
    pub(crate) load: WikiLoad,
    pub(crate) slugs: Vec<String>,
    pub(crate) active: Option<String>,
    pub(crate) doc: Option<WikiDoc>,
    pub(crate) doc_loading: bool,
    pub(crate) doc_error: Option<String>,
    pub(crate) collapsed: BTreeSet<String>,
    pub(crate) editing: Option<WikiEdit>,
    pub(crate) list_in_flight: bool,
    /// Слаг, который открыть после прихода списка (сообщение/первое сохранение).
    pub(crate) pending_open: Option<String>,
    pub(crate) confirm_delete: bool,
    /// Слаг для открытия после подтверждения сброса черновика.
    pub(crate) pending_switch: Option<String>,
}

/// Нормализация пути из формы: без ведущего docs/, суффикса .md и слэшей.
pub fn normalize_path(raw: &str) -> String {
    let s = raw.trim().trim_start_matches("docs/").trim_matches('/');
    let s = s.strip_suffix(".md").unwrap_or(s);
    s.split('/')
        .filter(|seg| !seg.is_empty() && *seg != "." && *seg != "..")
        .collect::<Vec<_>>()
        .join("/")
}

/// Узел дерева «Структура».
#[derive(Debug, Clone, PartialEq)]
pub struct TreeNode {
    pub name: String,
    pub path: String,
    pub slug: Option<String>,
    pub children: Vec<TreeNode>,
}

fn insert(node: &mut TreeNode, segs: &[&str], full: &str) {
    let seg = segs[0];
    if segs.len() == 1 {
        node.children.push(TreeNode {
            name: seg.to_string(),
            path: format!("{}/{}", node.path, seg),
            slug: Some(full.to_string()),
            children: Vec::new(),
        });
        return;
    }
    let child_path = format!("{}/{}", node.path, seg);
    let pos = match node
        .children
        .iter()
        .position(|c| c.name == seg && c.slug.is_none())
    {
        Some(p) => p,
        None => {
            node.children.push(TreeNode {
                name: seg.to_string(),
                path: child_path,
                slug: None,
                children: Vec::new(),
            });
            node.children.len() - 1
        }
    };
    insert(&mut node.children[pos], &segs[1..], full);
}

/// Дерево из слагов префикса: папки по имени, затем файлы по имени
/// (порядок мока); пути узлов — полные слаги для состояния свёртки.
pub fn tree_from_slugs(slugs: &[String], prefix: &str) -> Vec<TreeNode> {
    let mut root = TreeNode {
        name: String::new(),
        path: prefix.to_string(),
        slug: None,
        children: Vec::new(),
    };
    for slug in slugs {
        let Some(rel) = slug.strip_prefix(prefix).and_then(|r| r.strip_prefix('/')) else {
            continue;
        };
        let segs: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
        if segs.is_empty() {
            continue;
        }
        insert(&mut root, &segs, slug);
    }
    sort_level(&mut root);
    root.children
}

fn sort_level(node: &mut TreeNode) {
    for c in &mut node.children {
        sort_level(c);
    }
    node.children.sort_by(|a, b| {
        let af = a.children.is_empty() && a.slug.is_some();
        let bf = b.children.is_empty() && b.slug.is_some();
        af.cmp(&bf).then(a.name.cmp(&b.name))
    });
}

/// Кандидатный путь нового документа по моку: база, затем `-2`, `-3`.
pub fn candidate_slug(taken: &BTreeSet<String>, folder: &str, base: &str) -> String {
    let stem = if folder.is_empty() {
        base.to_string()
    } else {
        format!("{folder}/{base}")
    };
    if !taken.contains(&stem) {
        return stem;
    }
    for n in 2.. {
        let cand = format!("{stem}-{n}");
        if !taken.contains(&cand) {
            return cand;
        }
    }
    unreachable!("ряд кандидатов бесконечен")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_folders_first_then_files_and_paths() {
        let slugs = vec![
            "Projects/uwuwu/zeta".into(),
            "Projects/uwuwu/Alpha".into(),
            "Projects/uwuwu/Guide/intro".into(),
            "Projects/uwuwu/Guide/start".into(),
            "Experience/other".into(),
        ];
        let nodes = tree_from_slugs(&slugs, "Projects/uwuwu");
        let names: Vec<&str> = nodes.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["Guide", "Alpha", "zeta"], "{nodes:?}");
        assert_eq!(nodes[0].path, "Projects/uwuwu/Guide");
        assert_eq!(
            nodes[0].children[0].slug.as_deref(),
            Some("Projects/uwuwu/Guide/intro")
        );
    }

    #[test]
    fn candidate_slug_mock_scheme() {
        let mut taken = BTreeSet::new();
        assert_eq!(
            candidate_slug(&taken, "Projects/uwuwu/F", "новый-документ"),
            "Projects/uwuwu/F/новый-документ"
        );
        taken.insert("Projects/uwuwu/F/новый-документ".into());
        assert_eq!(
            candidate_slug(&taken, "Projects/uwuwu/F", "новый-документ"),
            "Projects/uwuwu/F/новый-документ-2"
        );
        taken.insert("Projects/uwuwu/F/новый-документ-2".into());
        assert_eq!(
            candidate_slug(&taken, "Projects/uwuwu/F", "новый-документ"),
            "Projects/uwuwu/F/новый-документ-3"
        );
    }

    #[test]
    fn normalize_path_strips_affixes() {
        assert_eq!(
            normalize_path(" docs/Projects/uwuwu/X.md "),
            "Projects/uwuwu/X"
        );
        assert_eq!(normalize_path("/Experience//Note/"), "Experience/Note");
    }
}
