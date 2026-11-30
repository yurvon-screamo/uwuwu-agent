//! Query-юзкейсы (чтения для MCP-инструментов): тонкая оркестрация
//! портов без мутаций. Презентация (MCP) зовёт только их.

use crate::error::ViewError;
use crate::ports::{IssueView, RowRef, TaskBoardRepo, WikiRepo};
use std::sync::Arc;
use uwuwu_domain::Task;

/// Карточка task_get (#1604): носитель + `comments_fetched` — сколько
/// комментов прочитано с носителя до среза хвоста (страница фетча, ≤100;
/// честная пагинация — отдельное решение, вне #1604). Заголовок хвоста
/// «latest shown of total» рендерится из пары этих чисел.
pub struct CardView {
    pub issue: IssueView,
    pub comments_fetched: usize,
}

pub struct TaskView {
    board: Arc<dyn TaskBoardRepo>,
    boards: Vec<(String, String)>, // (project, board)
    /// Хаб-репозиторий: number-адресуемые MCP-тулы читают/пишут issue
    /// именно здесь, поэтому строка из другого репозитория не адресуема
    /// по номеру (#1812, ревью раунда 1).
    hub_repo: String,
}

impl TaskView {
    pub fn new(
        board: Arc<dyn TaskBoardRepo>,
        boards: Vec<(String, String)>,
        hub_repo: String,
    ) -> Self {
        Self {
            board,
            boards,
            hub_repo,
        }
    }

    pub fn projects(&self) -> Vec<String> {
        self.boards.iter().map(|(p, _)| p.clone()).collect()
    }

    fn board_of(&self, project: &str) -> Option<&str> {
        self.boards
            .iter()
            .find(|(p, _)| p == project)
            .map(|(_, b)| b.as_str())
    }

    /// Адресация строки по номеру (#1812). Номер не уникален между
    /// issue-пространствами: на доске проекта хаб-эпик и issue репозитория
    /// могут нести один номер. Одна строка — обычный путь; тёзки — громкий
    /// отказ с перечнем всех кандидатов (item id + репозиторий), до любой
    /// мутации. Второй ключ (item id) тем самым становится видимым агенту,
    /// а номер перестаёт молча указывать не на ту строку.
    pub async fn address(&self, project: &str, number: u64) -> Result<RowRef, ViewError> {
        let board = self.board_of(project).ok_or_else(|| {
            ViewError::NotFound(format!("project «{project}» is not in the config"))
        })?;
        let rows = self.board.rows_with_number(board, number).await?;
        disambiguate(board, number, rows, &self.hub_repo)
    }

    /// Список строк доски проекта (сводка).
    pub async fn list(&self, project: &str) -> Result<Vec<Task>, ViewError> {
        let board = self.board_of(project).ok_or_else(|| {
            ViewError::NotFound(format!("project «{project}» is not in the config"))
        })?;
        Ok(self.board.read_board(board).await?)
    }

    /// Карточка task_get: агрегат + тело + хвост комментов. Один клиент —
    /// tools.rs task_get, поэтому обёртка здесь, а не поле в порте
    /// (ревью #1604: без риппла по конструкторам IssueView).
    pub async fn card(&self, project: &str, number: u64) -> Result<CardView, ViewError> {
        let board = self.board_of(project).ok_or_else(|| {
            ViewError::NotFound(format!("project «{project}» is not in the config"))
        })?;
        let view = self.board.read_issue(board, number).await?;
        if view.task.status() == uwuwu_domain::Status::Empty && view.body.is_empty() {
            return Err(ViewError::NotFound(format!("task #{number}")));
        }
        let comments_fetched = view.comments.len();
        let comments = view
            .comments
            .into_iter()
            .rev()
            .take(crate::runtime_cfg::api::card_comments())
            .rev()
            .collect();
        Ok(CardView {
            issue: IssueView { comments, ..view },
            comments_fetched,
        })
    }
}

/// Чистая часть адресации. Опасность — не «много тёзок», а несовпадение
/// носителя адресованной строки с хаб-репозиторием, по которому MCP
/// читает/пишет issue. Поэтому отказ нужен и для одной строки чужого
/// репозитория (ревью раунда 1): иначе task_get/task_comment/task_body
/// молча мутируют хаб-issue того же номера.
pub fn disambiguate(
    board: &str,
    number: u64,
    rows: Vec<RowRef>,
    hub_repo: &str,
) -> Result<RowRef, ViewError> {
    let foreign = rows
        .iter()
        .find(|row| !hub_repo.is_empty() && !row.repo.is_empty() && row.repo != hub_repo);
    if let Some(foreign) = foreign {
        return Err(ViewError::Ambiguous(format!(
            "task #{number}: a row on board «{board}» belongs to repo {} while MCP addresses \
             issue #{number} in the hub repo {} — NO read or write is applied; the row is not \
             addressable by number. Candidates: {}",
            foreign.repo,
            hub_repo,
            rows.iter()
                .map(RowRef::describe)
                .collect::<Vec<_>>()
                .join("; ")
        )));
    }
    match rows.len() {
        0 => Err(ViewError::NotFound(format!(
            "task #{number} on board «{board}»"
        ))),
        1 => rows
            .into_iter()
            .next()
            .ok_or_else(|| ViewError::NotFound(format!("task #{number} on board «{board}»"))),
        _ => Err(ViewError::Ambiguous(format!(
            "task #{number} on board «{board}» is shared by {} rows — a number is unique only \
             within one issue space; NO read or write is applied to either row: {}; resolve by \
             the explicit item id",
            rows.len(),
            rows.iter()
                .map(RowRef::describe)
                .collect::<Vec<_>>()
                .join("; ")
        ))),
    }
}

pub struct DocsView {
    wiki: Arc<dyn WikiRepo>,
}

impl DocsView {
    pub fn new(wiki: Arc<dyn WikiRepo>) -> Self {
        Self { wiki }
    }

    /// markdown дока по слагу (docs/**, без .md).
    pub async fn read(&self, slug: &str) -> Result<String, ViewError> {
        let safe = sanitize_slug(slug);
        self.wiki
            .read_doc(&safe)
            .await?
            .ok_or_else(|| ViewError::NotFound(format!("doc «{slug}»")))
    }

    /// Пути .md под префиксом. Коллизия носителей (#1385): слаг X существует
    /// и есть дети X/… (в одном каталоге файл X.md и папка X/) — строка X
    /// получает честную пометку обоих носителей (канон «не тихая слепота»);
    /// якорь пометки « (ambiguous:» не встречается в слагах, префикс
    /// строки остаётся парсибельным.
    pub async fn list(&self, prefix: &str) -> Result<Vec<String>, ViewError> {
        let slugs = self.wiki.list_docs(&sanitize_slug(prefix)).await?;
        // Собственные префиксы всех путей = неявные дир-узлы дерева;
        // коллизия — файловый слаг, совпавший с дир-предком
        // (O(суммы сегментов), не O(n²) попарных сравнений)
        let mut dirs: std::collections::HashSet<String> = std::collections::HashSet::new();
        for s in &slugs {
            let parts: Vec<&str> = s.split('/').collect();
            let mut cur = String::new();
            for part in &parts[..parts.len() - 1] {
                if !cur.is_empty() {
                    cur.push('/');
                }
                cur.push_str(part);
                dirs.insert(cur.clone());
            }
        }
        Ok(slugs
            .into_iter()
            .map(|s| {
                if dirs.contains(&s) {
                    format!("{s} (ambiguous: file «{s}.md» + folder «{s}/»)")
                } else {
                    s
                }
            })
            .collect())
    }
}

/// Персона владельца: компактный док, ходит в каждый спавн.
pub struct PersonView {
    wiki: Arc<dyn WikiRepo>,
}

/// Слаг персоны — `[api] person_slug` (uwuwu#1726). Именованный доступ,
/// чтобы не держать копию значения в коде.
fn person_slug() -> String {
    crate::runtime_cfg::api::person_slug()
}

impl PersonView {
    pub fn new(wiki: Arc<dyn WikiRepo>) -> Self {
        Self { wiki }
    }

    pub async fn show(&self) -> Result<String, ViewError> {
        self.wiki
            .read_doc(&person_slug())
            .await?
            .ok_or_else(|| ViewError::NotFound("persona (PERSON)".into()))
    }
}

/// Слаг-гигиена: без ведущего docs/, без ../, без .md-суффикса.
/// Публична с #1613: write-пути нормализуют таргет тем же кодом, что
/// read/ls (асимметрия адресаций — окно семьи «запись не туда»).
pub fn sanitize_slug(slug: &str) -> String {
    let mut s = slug.trim().trim_start_matches("docs/").trim_matches('/');
    if let Some(stripped) = s.strip_suffix(".md") {
        s = stripped;
    }
    let parts: Vec<&str> = s
        .split('/')
        .filter(|p| !p.is_empty() && *p != "." && *p != "..")
        .collect();
    parts.join("/")
}
