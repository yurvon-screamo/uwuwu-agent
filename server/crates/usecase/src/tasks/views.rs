//! Query-юзкейсы (чтения для MCP-инструментов): тонкая оркестрация
//! портов без мутаций. Презентация (MCP) зовёт только их.

use crate::error::ViewError;
use crate::ports::{CommentChannel, IssueView, RowRef, SessionOwner, TaskBoardRepo, WikiRepo};
use std::sync::Arc;
use uwuwu_domain::Task;

/// Границы окна комментариев (#2331): размер окна за один вызов —
/// 1..=50 по образцу окна истории (#2270), конец окна от свежего края
/// (offset+limit) — не глубже 500 комментариев: скан носителя громче
/// капа отказывается, а не обрезает ленту молча.
pub const COMMENTS_LIMIT_MAX: usize = 50;
pub const COMMENTS_WINDOW_CAP: usize = 500;

/// Карточка task_get (#1604): носитель + окно ленты (#2331).
/// Заголовок хвоста «shown of total» рендерится из `comments_total` —
/// честного числа носителя, а не размера страницы фетча;
/// `comments_offset` называет сдвиг показанного окна от свежего края.
pub struct CardView {
    pub issue: IssueView,
    pub comments_total: usize,
    pub comments_offset: usize,
    /// Фильтр канала окна (#2399); None — вся лента.
    pub comments_channel: Option<CommentChannel>,
}

pub struct TaskView {
    board: Arc<dyn TaskBoardRepo>,
    boards: Vec<(String, String)>, // (project, board)
    /// Хаб-репозиторий: number-адресуемые MCP-тулы читают/пишут issue
    /// именно здесь, поэтому строка из другого репозитория не адресуема
    /// по номеру (#1812).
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

    /// Адресация строки по номеру (#1812): номер адресует issue только в
    /// хаб-репозитории. Опасность — число глобальное (чужая строка с этим
    /// номером на любой доске), поэтому скан идёт по всем доскам
    /// независимо от значения `project`: явный проект на доске без строки
    /// гард не отключает. Первая Ambiguous побеждает; все NotFound —
    /// строке нет нигде.
    pub async fn address_any(&self, number: u64) -> Result<RowRef, ViewError> {
        let mut found: Option<RowRef> = None;
        for (_, board) in &self.boards {
            let rows = self.board.rows_with_number(board, number).await?;
            match disambiguate(board, number, rows, &self.hub_repo) {
                Ok(row) => {
                    if found.is_none() {
                        found = Some(row);
                    }
                }
                Err(ViewError::NotFound(_)) => continue,
                Err(e) => return Err(e),
            }
        }
        found.ok_or_else(|| ViewError::NotFound(format!("task #{number} on any board")))
    }

    /// Список строк доски проекта (сводка). По умолчанию — только
    /// открытые: Done и Deleted отсекаются (#2411, слово владельца:
    /// выдача была на 95% трупами); include_closed возвращает всё.
    pub async fn list(&self, project: &str, include_closed: bool) -> Result<Vec<Task>, ViewError> {
        let board = self.board_of(project).ok_or_else(|| {
            ViewError::NotFound(format!("project «{project}» is not in the config"))
        })?;
        let rows = self.board.read_board(board).await?;
        if include_closed {
            return Ok(rows);
        }
        Ok(rows
            .into_iter()
            .filter(|t| {
                t.status() != uwuwu_domain::Status::Done
                    && t.status() != uwuwu_domain::Status::Deleted
            })
            .collect())
    }

    /// Список строк вместе с самой ранней правкой тела (#2637):
    /// зеркало сигнатуры `list(project, include_closed)` — тот же
    /// фильтр открытых строк; возврат — строки в порядке `list` и
    /// метка edited_ms старейшей записанной ревизии тела (создание —
    /// первая ревизия) либо None при пустой истории ревизий. Порт
    /// зовётся ровно по показанным номерам одной картой.
    pub async fn list_with_first_edit(
        &self,
        project: &str,
        include_closed: bool,
    ) -> Result<Vec<(Task, Option<u64>)>, ViewError> {
        let rows = self.list(project, include_closed).await?;
        let board = self.board_of(project).ok_or_else(|| {
            ViewError::NotFound(format!("project «{project}» is not in the config"))
        })?;
        let numbers: Vec<u64> = rows.iter().map(|t| t.number()).collect();
        let first = self.board.body_first_edits(board, &numbers).await?;
        Ok(rows
            .into_iter()
            .map(|t| {
                let stamp = first.get(&t.number()).copied();
                (t, stamp)
            })
            .collect())
    }

    /// Карточка task_get: агрегат + тело + хвост комментов. Один клиент —
    /// tools.rs task_get, поэтому обёртка здесь, а не поле в порте
    /// (ревью #1604: без риппла по конструкторам IssueView).
    pub async fn card(&self, project: &str, number: u64) -> Result<CardView, ViewError> {
        self.card_window(project, number, 0, crate::runtime_values::card_comments())
            .await
    }

    /// Карточка с окном комментариев (#2331): окно адресуется от
    /// свежего края — `offset` новейших пропускается, берутся ещё
    /// `limit`; внутри окна порядок хронологический, как прежде.
    /// Дефолт (offset 0, limit = card_comments) — прежняя карточка.
    /// Окно за пределами первой страницы фетча дочитывает порт
    /// `comments_window` носителя; короткая первая страница означает,
    /// что лента исчерпана, и срез делается локально.
    pub async fn card_window(
        &self,
        project: &str,
        number: u64,
        offset: usize,
        limit: usize,
    ) -> Result<CardView, ViewError> {
        self.card_window_channel(project, number, offset, limit, None)
            .await
    }

    /// Карточка с окном комментариев по каналу (#2399 UC-4): фильтр
    /// применяется до offset/limit, `comments_total` — честное число
    /// канала. Полностью прочитанная лента фильтруется локально;
    /// окно за прочитанным уходит в канальный порт носителя.
    pub async fn card_window_channel(
        &self,
        project: &str,
        number: u64,
        offset: usize,
        limit: usize,
        channel: Option<CommentChannel>,
    ) -> Result<CardView, ViewError> {
        let board = self.board_of(project).ok_or_else(|| {
            ViewError::NotFound(format!("project «{project}» is not in the config"))
        })?;
        let view = self.board.read_issue(board, number).await?;
        if view.task.status() == uwuwu_domain::Status::Empty && view.body.is_empty() {
            return Err(ViewError::NotFound(format!("task #{number}")));
        }
        let comments_fetched = view.comments.len();
        let fetched_total = view.comments_total;
        let need_end = offset.saturating_add(limit);
        // Маршрутизация окна (#2331, ревью): при известном total носителя
        // порт зовётся ровно когда окно уходит за прочитанное при ленте
        // длиннее прочитанного; прокси «страница полна» — только фолбэк
        // для носителей без total.
        let carrier_needed = match fetched_total {
            Some(total) => need_end > comments_fetched && total > comments_fetched,
            None => {
                need_end > comments_fetched
                    && comments_fetched >= crate::runtime_values::rest_per_page()
            }
        };
        // Канал (#2399): лента прочитана целиком — фильтр локален и
        // точен; иначе окно по отфильтрованному множеству строит порт.
        let feed_complete = fetched_total == Some(comments_fetched)
            || (fetched_total.is_none()
                && comments_fetched < crate::runtime_values::rest_per_page());
        let (comments, comments_total) = if let Some(ch) = channel {
            if feed_complete {
                let filtered: Vec<_> = view
                    .comments
                    .into_iter()
                    .filter(|c| c.channel == ch)
                    .collect();
                let total = filtered.len();
                let window = filtered
                    .into_iter()
                    .rev()
                    .skip(offset)
                    .take(limit)
                    .rev()
                    .collect();
                (window, total)
            } else {
                let window = self
                    .board
                    .comments_window_channel(number, offset, limit, ch)
                    .await?;
                (window.comments, window.total)
            }
        } else if !carrier_needed {
            let total = fetched_total.unwrap_or(comments_fetched);
            let window = view
                .comments
                .into_iter()
                .rev()
                .skip(offset)
                .take(limit)
                .rev()
                .collect();
            (window, total)
        } else {
            let window = self.board.comments_window(number, offset, limit).await?;
            (window.comments, window.total)
        };
        Ok(CardView {
            issue: IssueView { comments, ..view },
            comments_total,
            comments_offset: offset,
            comments_channel: channel,
        })
    }

    /// Владельцы сессии по id/префиксу (#2496): проброс порта для
    /// вердикта session_export; различие точного/префиксного матча и
    /// выбор новейшей строки — вызывающий (API-слой тула).
    pub async fn session_owner_by_id_or_prefix(
        &self,
        session: &str,
    ) -> Result<Vec<SessionOwner>, ViewError> {
        Ok(self.board.session_owner_by_id_or_prefix(session).await?)
    }

    /// Дельта тела (#2270): порт истории → рендер блока. Границы
    /// (after/limit) валидирует хендлер; здесь — только композиция.
    pub async fn body_history(
        &self,
        number: u64,
        after_ms: u64,
        limit: usize,
    ) -> Result<String, ViewError> {
        let edits = self.board.body_edits(number, after_ms, limit).await?;
        Ok(render_body_history(&edits))
    }
}

/// Рендер блока истории тела (#2270): заголовок `shown X of Y` (Y —
/// отфильтрованное множество строго после after, не totalCount
/// носителя) + записи по возрастанию: время, редактор, построчный
/// diff между соседними после-образами. Предшественник старейшей
/// показанной правки — поле predecessor порта; его нет только у
/// старейшей правки истории (earliest recorded).
pub fn render_body_history(edits: &crate::ports::BodyEdits) -> String {
    let total = edits.total;
    let shown = edits.edits.len();
    let truncated = total > shown;
    let mut out = format!(
        "history: shown {shown} of {total} edits; truncated: {}\n",
        if truncated { "yes" } else { "no" }
    );
    // Окно newest-first → печать по возрастанию; predecessor — база
    // диффа старейшей показанной.
    let ascending: Vec<&crate::ports::BodyEdit> = edits.edits.iter().rev().collect();
    let predecessor = edits.predecessor.as_ref();
    let mut prev_body: Option<&str> = predecessor.map(|p| p.after_body.as_str());
    let mut first = true;
    for edit in ascending {
        out.push_str("---\n");
        let stamp = iso_utc(edit.edited_ms);
        if first && prev_body.is_none() {
            out.push_str(&format!("{stamp} {} (earliest recorded)\n", edit.editor));
            for line in diff_lines("", &edit.after_body) {
                out.push_str(&line);
                out.push('\n');
            }
        } else {
            out.push_str(&format!("{stamp} {}\n", edit.editor));
            for line in diff_lines(prev_body.unwrap_or_default(), &edit.after_body) {
                out.push_str(&line);
                out.push('\n');
            }
        }
        prev_body = Some(&edit.after_body);
        first = false;
    }
    out
}

/// Построчный diff между соседними после-образами: префиксы «-»/«+»/
/// пробел. LCS по строкам; при взрыве произведения (гигантские тела) —
/// честная полная замена (все строки минус, затем плюс), без молчаливой
/// обрезки содержимого.
pub fn diff_lines(prev: &str, next: &str) -> Vec<String> {
    let a: Vec<&str> = prev.lines().collect();
    let b: Vec<&str> = next.lines().collect();
    let cap = 4_000_000usize;
    if a.len().saturating_mul(b.len()) > cap {
        let mut out: Vec<String> = a.iter().map(|l| format!("-{l}")).collect();
        out.extend(b.iter().map(|l| format!("+{l}")));
        return out;
    }
    // LCS-таблица снизу вверх.
    let (n, m) = (a.len(), b.len());
    let mut dp = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if a[i] == b[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let mut out = Vec::with_capacity(n + m);
    let (mut i, mut j) = (0usize, 0usize);
    while i < n && j < m {
        if a[i] == b[j] {
            out.push(format!(" {}", a[i]));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            out.push(format!("-{}", a[i]));
            i += 1;
        } else {
            out.push(format!("+{}", b[j]));
            j += 1;
        }
    }
    while i < n {
        out.push(format!("-{}", a[i]));
        i += 1;
    }
    while j < m {
        out.push(format!("+{}", b[j]));
        j += 1;
    }
    out
}

/// RFC3339 UTC того же формата, что метки карточки (YYYY-MM-DDTHH:MM:SSZ).
fn iso_utc(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let (y, mo, d) = uwuwu_domain::civil_from_days(secs.div_euclid(86400));
    let tod = secs.rem_euclid(86400);
    format!(
        "{y:04}-{mo:02}-{d:02}T{:02}:{:02}:{:02}Z",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

/// Чистая часть адресации. Опасность — несовпадение носителя адресованной
/// строки с хаб-репозиторием, по которому MCP читает/пишет issue. Поэтому
/// отказ нужен и для одной строки чужого репозитория: иначе
/// task_get/task_comment/task_body молча мутируют хаб-issue того же номера.
/// Сравнение репозиториев — без учёта регистра и краевых пробелов: несовпадение
/// написания не должно ни пропускать чужую строку, ни отклонять свою.
pub fn disambiguate(
    board: &str,
    number: u64,
    rows: Vec<RowRef>,
    hub_repo: &str,
) -> Result<RowRef, ViewError> {
    fn same_repo(a: &str, b: &str) -> bool {
        a.trim().eq_ignore_ascii_case(b.trim())
    }
    let foreign = rows.iter().find(|row| {
        !hub_repo.is_empty() && !row.repo.is_empty() && !same_repo(&row.repo, hub_repo)
    });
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
             within one issue space; NO read or write is applied; the row is not addressable \
             by number: {}",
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
    crate::runtime_values::person_slug()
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
