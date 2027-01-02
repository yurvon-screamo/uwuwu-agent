//! Мок-hub: доска/issues/поля в памяти (E2E-стенд без GitHub и rate-limit).
//! Включается env UWUWU_HUB_DRIVER=memory. Совместим с остальным
//! контуром: тик, MCP-инструменты, мок-агенты — всё через порты.

use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::Mutex;
use uwuwu_domain::{Depth, PrUrl, Priority, Slot, Status, Task, TaskFields};
use uwuwu_usecase::{CommentRef, IssueView, RowRef, SessionOwner};
use uwuwu_usecase::{IssueFieldStore, TaskBoardRepo};
use uwuwu_usecase::{UsecaseError, UsecaseResult};

/// Имена полей сессий стенда (бывший github/fields, снесён с хабом #2349):
/// мок несёт fm-карту полей для контура тика.
pub const F_DEV_SESSION: &str = "Сессия dev";
pub const F_REVIEW_SESSION: &str = "Сессия ревью";
pub const F_PLAN_REVIEW_SESSION: &str = "Сессия план-ревью";
pub const F_RESULT_REVIEW_SESSION: &str = "Сессия ревью кода";
pub const F_TEST_REVIEW_SESSION: &str = "Сессия ревью тестов";
pub const F_TEST_SESSION: &str = "Сессия тест";

/// Канонические владельцы полей сессий. Design делит поле Dev.
pub const SESSION_FIELD_SLOTS: [Slot; 5] = [
    Slot::Dev,
    Slot::PlanReview,
    Slot::ResultReview,
    Slot::TestReview,
    Slot::Test,
];

/// Legacy-поле: имя для прогона, слот для мока.
pub struct LegacyReviewSession {
    pub field: &'static str,
    pub slot: Slot,
}

pub const LEGACY_REVIEW_SESSION: LegacyReviewSession = LegacyReviewSession {
    field: F_REVIEW_SESSION,
    slot: Slot::PlanReview,
};

pub fn session_field_slot(field: &str) -> Option<Slot> {
    SESSION_FIELD_SLOTS
        .into_iter()
        .find(|&slot| review_session_field(slot) == field)
}

pub fn review_session_field(slot: Slot) -> &'static str {
    match slot {
        Slot::Dev | Slot::Design => F_DEV_SESSION,
        Slot::PlanReview => F_PLAN_REVIEW_SESSION,
        Slot::ResultReview => F_RESULT_REVIEW_SESSION,
        Slot::TestReview => F_TEST_REVIEW_SESSION,
        Slot::Test => F_TEST_SESSION,
    }
}

/// Состояние мок-хаба: строки «доски» (все имена досок → один стенд).
#[derive(Default)]
struct HubState {
    next_number: u64,
    /// number → задача
    tasks: HashMap<u64, Task>,
    /// number → доска (тег; без тега — видна на всех досках стенда)
    board_tags: HashMap<u64, String>,
    /// number → поля (сессии/ветка/PR); Приоритет/Automerge — поле строки
    /// (#402/#1258: set_board_cells пишет в Task, load проектирует наружу)
    fields: HashMap<u64, TaskFields>,
    /// number → тело issue
    bodies: HashMap<u64, String>,
    /// number → история правок тела (#2270): create/replace дописывают
    /// после-образы по возрастанию; edited_ms — монотонный синтетический.
    body_history: HashMap<u64, Vec<uwuwu_usecase::BodyEdit>>,
    /// number → комменты
    comments: HashMap<u64, Vec<CommentRef>>,
    /// number → архивация строки (клин холодного ящика #1293):
    /// архивная строка покидает read_board, но задачи/тела живут
    archived: HashMap<u64, bool>,
    /// number → снос item'а (батч-чистка #1158): строка снята с доски
    /// (undo-журнал сервера возвращает — restore_row)
    removed: HashMap<u64, bool>,
    /// Каталог Status-опций стенда (rename #1447): (fake id, имя);
    /// канон-набор засеивается при первом обращении.
    status_options: Vec<(String, String)>,
    counter: u64,
    /// Журнал клеймов сессий (#2496): зеркало task_sessions PG —
    /// set_session снимает прежнюю строку слота (cleared), clear_session
    /// метит строку; lookup читает все строки включая cleared.
    session_owners: Vec<SessionOwner>,
    /// Слэг → markdown (вики стенда; seed UWUWU_MOCK_DOCS — JSON-карта).
    docs: HashMap<String, String>,
    /// Fault-режим (#2733): посты комментариев падают ошибкой —
    /// fail-open релея `owner_answer` запинен на падающем носителе.
    fail_comment_posts: bool,
    /// Fault-режим чтения доски (#3250): `read_board` падает ошибкой.
    fail_read_board: bool,
    /// Скоуп-актор последнего поста (#2733 Low-2 ревью кода): мок не
    /// моделирует журнал `task_events`, поэтому звено «адаптер зовёт
    /// порт под `scoped_actor("owner")`» держит эта запись.
    last_post_actor: Option<String>,
}

/// RFC3339 формата карточки (YYYY-MM-DDTHH:MM:SSZ) для журнала
/// сессий стенда (#2496) — та же форма, что PG to_char в session_lookup.
fn iso_utc_ms(ms: u64) -> String {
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

fn now_iso_ms() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    iso_utc_ms(ms)
}

/// Строка журнала сессий для store-пути (#2496): ключ слота семьи + id.
fn journal_row(slot: Slot, s: &uwuwu_domain::SessionRef) -> (String, String) {
    (
        uwuwu_usecase::slot_key(family_cell(slot)).to_string(),
        s.as_str().to_string(),
    )
}

/// Активные строки журнала слота — cleared с отметкой `now` (#2496):
/// единая точка зеркала PG-семантики для set/clear/store-путей.
fn mark_session_cleared(state: &mut HubState, number: u64, key: &str, now: &str) {
    for owner in state
        .session_owners
        .iter_mut()
        .filter(|o| o.number == number && o.slot == key && o.cleared_at.is_none())
    {
        owner.cleared_at = Some(now.to_string());
    }
}

/// Снятие слота в журнале (#2496): строки не удаляются — lookup обязан
/// видеть снятые (очистка clear_session).
fn clear_session_journal(state: &mut HubState, number: u64, key: &str) {
    let now = now_iso_ms();
    mark_session_cleared(state, number, key, &now);
}

/// Применение журнала (#2496): прежняя активная строка того же слота —
/// cleared, новая — клейм (зеркало set_session_tx PG). Общий путь
/// set_session и store-пути IssueFieldStore.
fn apply_session_journal(state: &mut HubState, number: u64, journal: Vec<(String, String)>) {
    for (key, session_id) in journal {
        let now = now_iso_ms();
        mark_session_cleared(state, number, &key, &now);
        state.session_owners.push(SessionOwner {
            number,
            slot: key,
            session_id,
            claimed_at: now,
            cleared_at: None,
        });
    }
}

/// Seed-строка стенда: доска (опционально), номер, стартовый статус,
/// приоритет (опционально — дефолт Empty; носитель приоритета для
/// преемпшена CUP #1259, чьё решение живёт в строке доски), дни со
/// дня закрытия issue (опционально — вход клина холодного ящика #1293).
struct SeedRow {
    board: Option<String>,
    number: u64,
    status: Status,
    priority: Priority,
    days_closed: u64,
    /// Классовые значения строки (#1933, #2163): пару `Direct`+не-Полная
    /// глубина MCP создать не даёт (инвариант записи), стенду она нужна
    /// как вход (`classes=direct+ft` — легаси-алиас `ft` → глубина Fast).
    direct: bool,
    depth: Depth,
}

/// Парсинг UWUWU_MOCK_SEED: «;»-раздельные строки «board:number:status»
/// или «number:status» (без тега — видна на всех досках стенда);
/// хвост «:high|medium|low» задаёт приоритет (преемпшен #1259 e2e);
/// пятая часть «:days» — возраст закрытия issue (клин #1293 e2e).
/// Хвост «:classes=direct+ft» — классовые флаги строки (#1933).
/// Трёхчастные сиды дискриминируются первой частью: число →
/// «number:status:priority», иначе — «board:number:status» (доска
/// нечисловая; «In Progress» номером быть не может — парсер отсечёт).
fn parse_seeds(raw: &str) -> Vec<SeedRow> {
    raw.split(';')
        .filter_map(|entry| {
            let mut parts: Vec<&str> = entry.split(':').collect();
            let (mut direct, mut depth) = (false, Depth::Full);
            if let Some(classes) = parts.last().and_then(|p| p.trim().strip_prefix("classes=")) {
                let has = |name: &str| classes.split('+').any(|c| c.trim() == name);
                direct = has("direct");
                // `ft`/`fact_track` — легаси-имя укороченного класса:
                // на стенде ставим глубину Fast (мост #2163)
                if has("fact_track") || has("ft") {
                    depth = Depth::Fast;
                }
                if has("full") {
                    depth = Depth::Full;
                }
                if has("lite") {
                    depth = Depth::Lite;
                }
                parts.pop();
            }
            let (board, number, status, prio, days) = match parts.as_slice() {
                [board, n, s, p, d] => (
                    Some((*board).trim().to_string()),
                    n,
                    s,
                    *p,
                    d.trim().parse::<u64>().unwrap_or(0),
                ),
                [board, n, s, p] => (Some((*board).trim().to_string()), n, s, *p, 0),
                [a, b, c] if a.trim().parse::<u64>().is_ok() => (None, a, b, *c, 0),
                // прочие трёхчастные — «board:number:status» (без тега с
                // приоритетом — 4-частная форма «board:number:status:pr»)
                [board, n, s] => (Some((*board).trim().to_string()), n, s, "", 0),
                [n, s] => (None, n, s, "", 0),
                _ => return None,
            };
            Some(SeedRow {
                board,
                number: number.trim().parse().ok()?,
                status: uwuwu_usecase::parse_status(status.trim()),
                priority: uwuwu_usecase::parse_priority(prio),
                days_closed: days,
                direct,
                depth,
            })
        })
        .collect()
}

/// Семейная ячейка слота: только дев-семья делит поле «Сессия dev»
/// (Design|Dev). Ревью-стадии с #1710 держат три независимых поля;
/// геометрия полей — одна, в github/fields.rs::review_session_field.
fn family_cell(slot: Slot) -> Slot {
    match slot {
        Slot::Design => Slot::Dev,
        other => other,
    }
}

/// Разворот семейных ячеек на выдаче (как github/hub.rs::map_task_fields):
/// только дев-семья видит одно значение —
/// Design-строка видит свою сессию, а после перехода в In Progress
/// тот же сеанс читается в дев-слоте (прод-геометрия «переезда»
/// дев-сессии, #1237): тик не спавнит дубль, wake-путь получает
/// адресата. Ревью-слоты не разворачиваются (#1710).
fn expand_families(fields: &TaskFields) -> TaskFields {
    let mut out = fields.clone();
    if let Some(s) = out.session(Slot::Dev).cloned() {
        out.set_session(Slot::Design, s);
    }
    out
}

/// Тестовая строка доски с опциональной привязкой к доске (#1812):
/// без доски — видна на всех досках стенда, с доской — только на ней.
/// Безусловный тип: не-тестовые версии методов возвращают пустые векторы.
#[derive(Clone)]
struct TaggedTask {
    task: Task,
    board: Option<String>,
}

/// Тестовая identity строки с опциональной привязкой к доске (#1812).
#[derive(Clone)]
struct TaggedRow {
    row: RowRef,
    board: Option<String>,
}

pub struct MemoryHub {
    state: Mutex<HubState>,
    /// seed-строки — создаются при пустой доске.
    seeds: Vec<SeedRow>,
    /// Тестовые строки-тёзки: вторая строка с тем же номером, что и issue
    /// на другом носителе (коллизия #1812). В проде такую пару даёт
    /// Projects v2 с issue двух репозиториев; мок держит её явно.
    #[cfg(test)]
    collision_rows: Mutex<Vec<TaggedTask>>,
    /// Тестовые identity строк (item id + репозиторий issue): пробы
    /// коллизии носителей без GraphQL/GitHub (#1812).
    #[cfg(test)]
    row_identities: Mutex<Vec<TaggedRow>>,
}

impl MemoryHub {
    /// Seed-строки для E2E-прогона (UWUWU_MOCK_SEED), «;»-раздельные:
    /// «1148:Design» (без тега — видна на всех досках) или
    /// «Задачи uwuwu:1148:Design» (тег доски — мульти-экзекьютор #1203).
    /// Вики-сид: UWUWU_MOCK_DOCS — JSON «слаг → markdown» (боты e2e).
    pub fn from_env() -> Self {
        let seeds = std::env::var("UWUWU_MOCK_SEED")
            .ok()
            .map(|raw| parse_seeds(&raw))
            .unwrap_or_default();
        Self::with_seeds(seeds)
    }

    /// Fault-режим постов (#2733): дальнейшие `post_comment_authored`
    /// падают ошибкой — пин fail-open релея на падающем носителе.
    #[cfg(test)]
    pub fn set_fail_comment_posts(&self, on: bool) {
        self.state.lock().expect("mockhub lock").fail_comment_posts = on;
    }

    /// Fault-режим чтения доски (#3250): дальнейшие `read_board` падают
    /// ошибкой — пин 503 публичной очереди на упавшем носителе.
    #[cfg(test)]
    pub fn set_fail_read_board(&self, on: bool) {
        self.state.lock().expect("mockhub lock").fail_read_board = on;
    }

    /// Скоуп-актор (`ACTOR_KIND`) последнего успешного поста (#2733).
    #[cfg(test)]
    pub fn last_comment_post_actor(&self) -> Option<String> {
        self.state
            .lock()
            .expect("mockhub lock")
            .last_post_actor
            .clone()
    }

    /// Явный сид на доске проекта (топология инстанса #1812): строка видна
    /// только на этой доске — дефолтная доска для номера пуста.
    #[cfg(test)]
    pub fn with_seed_on_board(board: &str, number: u64, status: Status) -> Self {
        Self::with_seeds(vec![SeedRow {
            board: Some(board.to_string()),
            number,
            status,
            priority: Priority::Empty,
            days_closed: 0,
            direct: false,
            depth: Depth::Full,
        }])
    }

    /// Явный сид (юнит-тесты): строка (номер, статус) на пустой доске,
    /// без тега — видна на всех досках стенда.
    #[cfg(test)]
    pub fn with_seed(seed: Option<(u64, Status)>) -> Self {
        Self::with_seeds(match seed {
            Some((number, status)) => vec![SeedRow {
                board: None,
                number,
                status,
                priority: Priority::Empty,
                days_closed: 0,
                direct: false,
                depth: Depth::Full,
            }],
            None => Vec::new(),
        })
    }

    /// Общий конструктор: готовый набор сидов (мульти-досочный стенд #1203).
    fn with_seeds(seeds: Vec<SeedRow>) -> Self {
        let docs: HashMap<String, String> = std::env::var("UWUWU_MOCK_DOCS")
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        if !docs.is_empty() {
            tracing::info!(
                event = "mockhub.docs_seeded",
                count = docs.len(),
                "Вики стенда засеяна (UWUWU_MOCK_DOCS)"
            );
        }
        Self {
            state: Mutex::new(HubState {
                next_number: 1,
                docs,
                ..HubState::default()
            }),
            seeds,
            #[cfg(test)]
            collision_rows: Mutex::new(Vec::new()),
            #[cfg(test)]
            row_identities: Mutex::new(Vec::new()),
        }
    }

    /// Добавить строку-тёзку уже существующему номеру — только для
    /// контрактных проб коллизии носителей (#1812). Issue-часть остаётся
    /// одной (как в мок-хабе), строка доски — вторая. Без доски — видна
    /// на всех досках стенда, с доской — только на ней (топология
    /// инстанса: тёзки стоят на доске проекта, а не на дефолтной).
    #[cfg(test)]
    pub fn inject_collision_row_on_board(
        &self,
        number: u64,
        title: &str,
        status: Status,
        board: Option<&str>,
    ) {
        self.collision_rows
            .lock()
            .expect("collision lock")
            .push(TaggedTask {
                task: Task::new(number, title.to_string(), status),
                board: board.map(str::to_string),
            });
    }

    #[cfg(test)]
    pub fn inject_row_identity_on_board(&self, identity: RowRef, board: Option<&str>) {
        self.row_identities
            .lock()
            .expect("identity lock")
            .push(TaggedRow {
                row: identity,
                board: board.map(str::to_string),
            });
    }

    fn with_state<T>(&self, f: impl FnOnce(&mut HubState) -> UsecaseResult<T>) -> UsecaseResult<T> {
        let mut guard = self.state.lock().expect("mockhub lock");
        f(&mut guard)
    }

    #[cfg(test)]
    fn collision_rows(&self) -> Vec<TaggedTask> {
        self.collision_rows.lock().expect("collision lock").clone()
    }

    #[cfg(not(test))]
    fn collision_rows(&self) -> Vec<TaggedTask> {
        Vec::new()
    }

    #[cfg(test)]
    fn row_identities(&self) -> Vec<TaggedRow> {
        self.row_identities.lock().expect("identity lock").clone()
    }

    #[cfg(not(test))]
    fn row_identities(&self) -> Vec<TaggedRow> {
        Vec::new()
    }

    fn ensure_seed(&self, state: &mut HubState) {
        // каталог Status-опций стенда (rename #1447): канон-набор доски —
        // засев независим от строк (доска без сидов тоже.renameable)
        if state.status_options.is_empty() {
            const CANON: &[Status] = &[
                Status::Draft,
                Status::Analys,
                Status::Todo,
                Status::Design,
                Status::ReviewPlan,
                Status::InProgress,
                Status::ReviewResult,
                Status::Testing,
                Status::ReviewTesting,
                Status::UserReview,
                Status::Done,
                Status::NeedsAttention,
                Status::Wait,
                Status::Deleted,
            ];
            state.status_options = CANON
                .iter()
                .map(|s| {
                    let name = uwuwu_usecase::status_name(*s);
                    (
                        format!("mopt-{}", name.to_lowercase().replace(' ', "-")),
                        name.to_string(),
                    )
                })
                .collect();
        }
        if !state.tasks.is_empty() {
            return;
        }
        for seed in &self.seeds {
            let mut task = Task::new(seed.number, "мок-цикл конвейера".into(), seed.status);
            // приоритет — свойство строки (носитель решения преемпшена
            // CUP #1259): сид задаёт стартовое значение
            if seed.priority != Priority::Empty {
                task.set_priority(seed.priority);
            }
            // возраст закрытия — вход клина #1293 (сид «N:Done:low:14»)
            if seed.days_closed > 0 {
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .expect("system clock после эпохи")
                    .as_millis() as u64;
                task.set_closed_at(now_ms - seed.days_closed * 86_400_000);
            }
            // классовые флаги (#1933): сид ставит пару, которую инвариант
            // записи (create/edit) не пропускает — вход B-сценария стенда.
            // Оба носителя, как set_board_cells: строка и state.fields.
            if seed.direct {
                task.set_direct(true);
                state
                    .fields
                    .entry(seed.number)
                    .or_default()
                    .set_direct(true);
            }
            if seed.depth.is_short() {
                task.set_depth(seed.depth);
                state
                    .fields
                    .entry(seed.number)
                    .or_default()
                    .set_depth(seed.depth);
            }
            state.tasks.insert(seed.number, task);
            if let Some(board) = &seed.board {
                state.board_tags.insert(seed.number, board.clone());
            }
            state
                .bodies
                .insert(seed.number, "## Постановка\n\nМок-E2E стенд.\n".into());
            state.next_number = state.next_number.max(seed.number + 1);
            tracing::info!(
                event = "mockhub.seeded",
                number = seed.number,
                board = seed.board.as_deref().unwrap_or("*"),
                "Seed-строка создана"
            );
        }
    }
}

#[async_trait]
impl TaskBoardRepo for MemoryHub {
    async fn rows_with_number(&self, board: &str, number: u64) -> UsecaseResult<Vec<RowRef>> {
        let identities = self.row_identities();
        Ok(self
            .read_board(board)
            .await?
            .into_iter()
            .filter(|task| task.number() == number)
            .map(|task| {
                identities
                    .iter()
                    .filter(|tagged| tagged.board.as_deref().is_none_or(|b| b == board))
                    .map(|tagged| &tagged.row)
                    .find(|row| row.number == number && row.title == task.title())
                    .cloned()
                    .unwrap_or(RowRef {
                        item_id: String::new(),
                        number,
                        title: task.title().to_string(),
                        status: task.status(),
                        repo: String::new(),
                    })
            })
            .collect())
    }

    async fn read_board(&self, board: &str) -> UsecaseResult<Vec<Task>> {
        if self
            .with_state(|state| Ok(state.fail_read_board))
            .unwrap_or(false)
        {
            return Err(UsecaseError::Board(
                "mockhub: fault-режим — чтение доски упало (#3250)".into(),
            ));
        }
        self.with_state(|state| {
            self.ensure_seed(state);
            let mut rows: Vec<Task> = state
                .tasks
                .values()
                .cloned()
                .chain(self.collision_rows().into_iter().filter_map(|tagged| {
                    if tagged.board.as_deref().is_none_or(|b| b == board) {
                        Some(tagged.task)
                    } else {
                        None
                    }
                }))
                // архивная строка покидает снапшот (клин #1293) — как
                // NOT_ARCHIVED-дефолт GitHub items; снесённая (#1158) — тем же
                // свойством: item'а на доске нет
                .filter(|t| !state.archived.contains_key(&t.number()))
                .filter(|t| !state.removed.contains_key(&t.number()))
                .filter(|t| match state.board_tags.get(&t.number()) {
                    Some(tag) => tag == board,
                    None => true,
                })
                .collect();
            // поля (сессии/ветка/PR) — часть строки: без них тик не видит
            // заявленных сессий и решает спавнить (гэп стенда, ловился как
            // «wakeup не стреляет» — находка e2e ре-энтри); семейные
            // ячейки разворачиваются на оба слота семьи (#1237)
            for t in rows.iter_mut() {
                if let Some(f) = state.fields.get(&t.number()) {
                    t.apply_fields(expand_families(f));
                }
            }
            rows.sort_by_key(|t| t.number());
            Ok(rows)
        })
    }

    async fn set_status(
        &self,
        _board: &str,
        number: u64,
        status: Status,
    ) -> UsecaseResult<uwuwu_usecase::StatusDelivery> {
        // Fault-режим phantom-записей (#1331/#1437): «успех» без записи
        // носителя — статусная ветка на живом хабе ловит это verify'ем
        // (точечный GraphQL-рид, #1437) и отвечает громким отказом из
        // settle; мок стенда воспроизводит наблюдаемый исход — тот же
        // класс отказа, чтобы e2e-фаза 11 проверяла контракт целиком.
        if phantom_writes() {
            return Err(UsecaseError::Board(format!(
                "status #{number}: write \"{}\" not confirmed by fresh carrier read — \
                 not applied (stand phantom mode)",
                uwuwu_usecase::status_name(status)
            )));
        }
        self.with_state(|state| {
            let task = state
                .tasks
                .get_mut(&number)
                .ok_or_else(|| UsecaseError::Board(format!("mockhub: #{number} нет")))?;
            // Канон проверен гардом в usecase до записи; ребро, открытое
            // ответом владельца (#1619), базовым `transition` не проходит.
            // Носитель стенда — как прод: фиксирует принятую запись, а не
            // молча игнорирует её и не выдаёт ложный «Confirmed» (#1619-pinned).
            // prev_status зеркалит прод (#2373): вход в NA запоминает
            // источник, выход из NA его сжигает.
            let current = task.status();
            if status == Status::NeedsAttention {
                state
                    .fields
                    .entry(number)
                    .or_default()
                    .set_prev_status(Some(current));
            } else if current == Status::NeedsAttention {
                state
                    .fields
                    .entry(number)
                    .or_default()
                    .set_prev_status(None);
            }
            task.set_status_from_carrier(status);
            // closed_at зеркалит прод (#2410): Done ставит дату, уход
            // из Done её чистит — инвариант носителя, не только колонка.
            if status == Status::Done {
                if task.closed_at().is_none() {
                    let now_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0);
                    task.set_closed_at(now_ms);
                }
            } else {
                task.clear_closed_at();
            }
            Ok(())
        })?;
        Ok(uwuwu_usecase::StatusDelivery::Confirmed {
            actual: uwuwu_usecase::status_name(status).to_string(),
        })
    }

    async fn row_status(&self, board: &str, number: u64) -> UsecaseResult<Option<Status>> {
        self.with_state(|state| {
            self.ensure_seed(state);
            Ok(state
                .tasks
                .get(&number)
                .filter(|t| match state.board_tags.get(&t.number()) {
                    Some(tag) => tag == board,
                    None => true,
                })
                .map(|t| {
                    // Канонична колонка статуса (#2495): внешний
                    // закрыватель в PG-эпоху отсутствует, close_issue_ext
                    // ставит Done в поле (прод-зеркало w_close_issue_ext);
                    // закрытость по дате поверх колонки не читается.
                    let column = t.status();
                    let closed = t.closed_at().is_some();
                    if closed != (column == Status::Done) {
                        tracing::warn!(
                            event = "board.status_divergent",
                            number,
                            column = %uwuwu_usecase::status_name(column),
                            closed,
                            "колонка status расходится с closed_at; канонична колонка"
                        );
                    }
                    column
                }))
        })
    }
    async fn row_exists(&self, board: &str, number: u64) -> UsecaseResult<bool> {
        self.with_state(|state| {
            self.ensure_seed(state);
            Ok(state
                .tasks
                .get(&number)
                .filter(|t| match state.board_tags.get(&t.number()) {
                    Some(tag) => tag == board,
                    None => true,
                })
                .is_some())
        })
    }

    async fn set_session(
        &self,
        _board: &str,
        number: u64,
        slot: Slot,
        session: &str,
    ) -> UsecaseResult<()> {
        let s = uwuwu_domain::SessionRef::parse(session)
            .ok_or_else(|| UsecaseError::Board("mockhub: session не ses_…".into()))?;
        self.with_state(|state| {
            // семейная ячейка: Design-спавн пишет в тот же ключ, что и
            // дев-спавн (прод-носитель — одно поле «Сессия dev», #1237)
            state
                .fields
                .entry(number)
                .or_default()
                .set_session(family_cell(slot), s.clone());
            // Журнал (#2496): тот же хелпер, что у store-пути.
            apply_session_journal(state, number, vec![journal_row(slot, &s)]);
            Ok(())
        })
    }

    async fn set_branch(
        &self,
        _board: &str,
        number: u64,
        branch: &uwuwu_domain::BranchName,
    ) -> UsecaseResult<()> {
        self.with_state(|state| {
            state
                .fields
                .entry(number)
                .or_default()
                .set_branch(branch.clone());
            Ok(())
        })
    }

    async fn set_pr(&self, _board: &str, number: u64, pr_url: &PrUrl) -> UsecaseResult<()> {
        self.with_state(|state| {
            state
                .fields
                .entry(number)
                .or_default()
                .open_pr(pr_url.clone())
                .map_err(|e| UsecaseError::Board(e.to_string()))?;
            Ok(())
        })
    }

    #[allow(clippy::too_many_arguments)] // техдолг #1662, контракт порта #1689
    async fn set_board_cells(
        &self,
        _board: &str,
        number: u64,
        priority: Option<&str>,
        automerge: Option<bool>,
        direct: Option<bool>,
        depth: Option<&str>,
        complexity: Option<&str>,
    ) -> UsecaseResult<()> {
        self.with_state(|state| {
            // сид материализуется лениво — симметрично row_status/set_status
            self.ensure_seed(state);
            let task = state
                .tasks
                .get_mut(&number)
                .ok_or_else(|| UsecaseError::Board(format!("mockhub: #{number} нет")))?;
            // ячейки снапшота — часть строки стенда; apply_fields при
            // read_board Empty-приоритет не стирает (домен)
            if let Some(p) = priority {
                task.set_priority(uwuwu_usecase::parse_priority(p));
            }
            if let Some(a) = automerge {
                task.set_automerge(a);
            }
            if let Some(d) = direct {
                task.set_direct(d);
                // carrier-истина для проекции (#1616): read_board/issue_fields
                // читают state.fields — без записи сюда apply_fields на каждом
                // чтении доски молча сбрасывал бы флаг в дефолтный false
                state.fields.entry(number).or_default().set_direct(d);
            }
            if let Some(d) = depth {
                let parsed = uwuwu_usecase::parse_depth(d);
                task.set_depth(parsed);
                // carrier-истина и для глубины (#2163): так же, как у
                // direct — без записи в state.fields обогащение сбрасывало
                // бы значение на каждом чтении доски
                state.fields.entry(number).or_default().set_depth(parsed);
            }
            if let Some(c) = complexity {
                let parsed = uwuwu_usecase::parse_complexity(c);
                task.set_complexity(parsed);
                // carrier-истина для проекции (#1689): без записи в
                // state.fields apply_fields на каждом чтении сбросил бы
                // сложность в дефолтную regular
                state
                    .fields
                    .entry(number)
                    .or_default()
                    .set_complexity(parsed);
            }
            Ok(())
        })
    }

    async fn clear_session(&self, _board: &str, number: u64, slot: Slot) -> UsecaseResult<()> {
        self.with_state(|state| {
            // clear одной стороны семьи снимает ячейку целиком (одно
            // поле носителя — mirror hub.rs clear_session, #1237)
            state
                .fields
                .entry(number)
                .or_default()
                .clear_session(family_cell(slot));
            // Журнал (#2496): снятые строки lookup обязан видеть.
            clear_session_journal(state, number, uwuwu_usecase::slot_key(family_cell(slot)));
            Ok(())
        })
    }

    async fn session_owner_by_id_or_prefix(
        &self,
        session: &str,
    ) -> UsecaseResult<Vec<SessionOwner>> {
        self.with_state(|state| {
            // Порядок — новейшая строка первой (PG: ORDER BY id DESC);
            // журнал pushится по времени клейма, значит reverse.
            Ok(state
                .session_owners
                .iter()
                .rev()
                .filter(|o| o.session_id.starts_with(session))
                .cloned()
                .collect())
        })
    }

    async fn issue_fields(&self, number: u64) -> UsecaseResult<TaskFields> {
        self.with_state(|state| {
            Ok(state
                .fields
                .get(&number)
                .map(expand_families)
                .unwrap_or_default())
        })
    }

    async fn post_comment(
        &self,
        number: u64,
        body: &str,
    ) -> UsecaseResult<uwuwu_usecase::PostedComment> {
        self.post_comment_in_channel(number, body, uwuwu_usecase::CommentChannel::System, None)
            .await
    }

    async fn post_comment_in_channel(
        &self,
        number: u64,
        body: &str,
        channel: uwuwu_usecase::CommentChannel,
        actor: Option<&str>,
    ) -> UsecaseResult<uwuwu_usecase::PostedComment> {
        let author = actor.map(uwuwu_usecase::CommentAuthor::role);
        self.post_comment_authored(number, body, channel, author.as_ref())
            .await
    }

    async fn post_comment_authored(
        &self,
        number: u64,
        body: &str,
        channel: uwuwu_usecase::CommentChannel,
        author: Option<&uwuwu_usecase::CommentAuthor>,
    ) -> UsecaseResult<uwuwu_usecase::PostedComment> {
        // Fault-режим постов (#2733): запись падает ошибкой носителя.
        if self
            .with_state(|state| Ok(state.fail_comment_posts))
            .unwrap_or(false)
        {
            return Err(UsecaseError::Board(
                "mockhub: fault-режим — пост комментария упал (#2733)".into(),
            ));
        }
        // Fault-режим phantom-записей (#1331): «успех» со стандартным id,
        // состояние носителя не меняется — контрольное чтение юзкейса
        // обязано отказывать громко. Не пустой id: пустой — отдельная
        // fail-open ветка нестандартного ответа.
        if phantom_writes() {
            return Ok(uwuwu_usecase::PostedComment {
                node_id: "phantom-comment".into(),
                ..Default::default()
            });
        }
        self.with_state(|state| {
            state.last_post_actor = Some(crate::board::current_actor());
            let counter = &mut state.counter;
            *counter += 1;
            let id = format!("mockc-{counter}");
            let database_id = 900_000 + *counter;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            state.comments.entry(number).or_default().push(CommentRef {
                actor_kind: author.map(|a| a.kind.clone()).unwrap_or("agent".into()),
                actor_ref: author.and_then(|a| a.actor_ref.clone()),
                channel,

                id: id.clone(),
                created_ms: now,
                database_id: Some(database_id),
                body: body.to_string(),
            });
            Ok(uwuwu_usecase::PostedComment {
                node_id: id,
                database_id: Some(database_id),
                channel,
                html_url: format!(
                    "https://mock.invalid/issues/{number}#issuecomment-{database_id}"
                ),
            })
        })
    }

    async fn issue_html_url(&self, number: u64) -> Option<String> {
        Some(format!("https://mock.invalid/issues/{number}"))
    }

    async fn close_issue(&self, number: u64) -> UsecaseResult<()> {
        self.close_issue_ext(number, false).await
    }

    async fn read_issue(&self, _board: &str, number: u64) -> UsecaseResult<IssueView> {
        self.with_state(|state| {
            self.ensure_seed(state);
            let mut task = state
                .tasks
                .get(&number)
                .cloned()
                .ok_or_else(|| UsecaseError::Board(format!("mockhub: #{number} нет")))?;
            // поля (сессии/ветка/PR) — часть строки: рид синхронен
            // read_board (реальный hub несёт поля inline в GET issue);
            // семейные ячейки разворачиваются на оба слота семьи (#1237)
            if let Some(f) = state.fields.get(&number) {
                task.apply_fields(expand_families(f));
            }
            let body = state.bodies.get(&number).cloned().unwrap_or_default();
            let comments = state.comments.get(&number).cloned().unwrap_or_default();
            let comments_total = comments.len();
            let (statement, result) = uwuwu_domain::split_body(&body);
            Ok(IssueView {
                task,
                body,
                statement,
                result,
                comments,
                comments_total: Some(comments_total),
            })
        })
    }

    async fn create_issue(
        &self,
        board: &str,
        _project: &str,
        title: &str,
        body: &str,
        kind_name: Option<&str>,
    ) -> UsecaseResult<u64> {
        self.with_state(|state| {
            let number = state.next_number;
            state.next_number += 1;
            let mut task = Task::new(number, title.to_string(), Status::Analys);
            // POST с type (#1271): имя «принято» — носитель видит парс
            task.set_kind(kind_name.and_then(uwuwu_usecase::parse_task_type));
            state.tasks.insert(number, task);
            state.board_tags.insert(number, board.to_string());
            state.bodies.insert(number, body.to_string());
            record_history(state, number, body);
            Ok(number)
        })
    }

    async fn set_issue_type(&self, number: u64, kind_name: &str) -> UsecaseResult<()> {
        // Fault-режим phantom-записей (#1331): «успех» без записи носителя —
        // контрольное чтение юзкейса обязано отказывать громко (семантика
        // семьи: post_comment/rename_issue)
        if phantom_writes() {
            return Ok(());
        }
        let kind = uwuwu_usecase::parse_task_type(kind_name).ok_or_else(|| {
            UsecaseError::Board(format!("mockhub: тип «{kind_name}» вне словаря issue Type"))
        })?;
        self.with_state(|state| {
            let task = state
                .tasks
                .get_mut(&number)
                .ok_or_else(|| UsecaseError::Board(format!("mockhub: #{number} нет")))?;
            task.set_kind(Some(kind));
            Ok(())
        })
    }

    async fn rename_issue(&self, number: u64, title: &str) -> UsecaseResult<()> {
        if phantom_writes() {
            return Ok(());
        }
        self.with_state(|state| {
            let task = state
                .tasks
                .get_mut(&number)
                .ok_or_else(|| UsecaseError::Board(format!("mockhub: #{number} нет")))?;
            *task = Task::new(number, title.to_string(), task.status());
            Ok(())
        })
    }

    async fn patch_cells(
        &self,
        _number: u64,
        _mutate: uwuwu_usecase::FmMutator,
    ) -> UsecaseResult<()> {
        Ok(())
    }

    async fn close_issue_ext(&self, number: u64, _not_planned: bool) -> UsecaseResult<()> {
        self.with_state(|state| {
            let task = state
                .tasks
                .get_mut(&number)
                .ok_or_else(|| UsecaseError::Board(format!("mockhub: #{number} нет")))?;
            // Прод-зеркало w_close_issue_ext (#2495): Done ставится в
            // колонку прямым UPDATE мимо transition-канона (ребро в Done
            // домену запрещено — закрытие идёт только через close).
            task.set_status_from_carrier(Status::Done);
            if task.closed_at().is_none() {
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                task.set_closed_at(now_ms);
            }
            Ok(())
        })
    }

    async fn archive_row(&self, board: &str, number: u64) -> UsecaseResult<()> {
        self.with_state(|state| {
            let on_board = state.tasks.contains_key(&number)
                && state
                    .board_tags
                    .get(&number)
                    .map(|t| t == board)
                    .unwrap_or(true);
            if !on_board {
                return Err(UsecaseError::Board(format!(
                    "строка #{number} не на доске «{board}»"
                )));
            }
            state.archived.insert(number, true);
            Ok(())
        })
    }

    fn gql_budget_remaining(&self) -> Option<u64> {
        // мок-хаб бюджета не имитирует: гард пропускает
        None
    }

    async fn issues_with_title(&self, title: &str) -> UsecaseResult<Vec<u64>> {
        self.with_state(|state| {
            Ok(state
                .tasks
                .values()
                .filter(|t| t.title() == title)
                .map(|t| t.number())
                .collect())
        })
    }

    async fn replace_body(&self, number: u64, body_md: &str) -> UsecaseResult<()> {
        if phantom_writes() {
            return Ok(());
        }
        self.with_state(|state| {
            if !state.bodies.contains_key(&number) {
                return Err(UsecaseError::Board(format!("mockhub: #{number} нет")));
            }
            state.bodies.insert(number, body_md.to_string());
            record_history(state, number, body_md);
            Ok(())
        })
    }

    async fn latest_comments(&self, number: u64) -> UsecaseResult<Vec<CommentRef>> {
        self.with_state(|state| Ok(state.comments.get(&number).cloned().unwrap_or_default()))
    }

    /// Окно ленты стенда (#2331): та же адресация от свежего края,
    /// что у живого носителя, поверх записанных комментариев.
    async fn comments_window(
        &self,
        number: u64,
        offset: usize,
        limit: usize,
    ) -> UsecaseResult<uwuwu_usecase::CommentsWindow> {
        self.with_state(|state| {
            let mut all = state.comments.get(&number).cloned().unwrap_or_default();
            all.sort_by_key(|c| c.created_ms);
            let total = all.len();
            let comments = all
                .into_iter()
                .rev()
                .skip(offset)
                .take(limit)
                .rev()
                .collect();
            Ok(uwuwu_usecase::CommentsWindow { comments, total })
        })
    }

    /// Окно по каналу стенда (#2399): фильтр до offset/limit.
    async fn comments_window_channel(
        &self,
        number: u64,
        offset: usize,
        limit: usize,
        channel: uwuwu_usecase::CommentChannel,
    ) -> UsecaseResult<uwuwu_usecase::CommentsWindow> {
        self.with_state(|state| {
            let mut all: Vec<CommentRef> = state
                .comments
                .get(&number)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|c| c.channel == channel)
                .collect();
            all.sort_by_key(|c| c.created_ms);
            let total = all.len();
            let comments = all
                .into_iter()
                .rev()
                .skip(offset)
                .take(limit)
                .rev()
                .collect();
            Ok(uwuwu_usecase::CommentsWindow { comments, total })
        })
    }

    /// История тела стенда (#2270): та же семантика окна, что у живого
    /// носителя, поверх записанных после-образов.
    async fn body_edits(
        &self,
        number: u64,
        after_ms: u64,
        limit: usize,
    ) -> UsecaseResult<uwuwu_usecase::BodyEdits> {
        self.with_state(|state| {
            let history = state.body_history.get(&number).cloned().unwrap_or_default();
            // desc: новейшие первыми
            let mut desc: Vec<uwuwu_usecase::BodyEdit> = history.into_iter().rev().collect();
            let mut filtered: Vec<uwuwu_usecase::BodyEdit> = Vec::new();
            let mut predecessor: Option<uwuwu_usecase::BodyEdit> = None;
            for edit in desc.drain(..) {
                if edit.edited_ms > after_ms {
                    filtered.push(edit);
                } else {
                    predecessor = Some(edit);
                    break;
                }
            }
            let total = filtered.len();
            let shown = total.min(limit);
            let predecessor = filtered.get(shown).cloned().or(predecessor);
            let edits: Vec<uwuwu_usecase::BodyEdit> = filtered[..shown].to_vec();
            Ok(uwuwu_usecase::BodyEdits {
                total,
                edits,
                predecessor,
            })
        })
    }

    /// Самая ранняя ревизия тела стенда (#2637): минимум по записанным
    /// после-образам истории номера; номер без истории в карту не попадает.
    async fn body_first_edits(
        &self,
        _board: &str,
        numbers: &[u64],
    ) -> UsecaseResult<std::collections::BTreeMap<u64, u64>> {
        self.with_state(|state| {
            let mut out = std::collections::BTreeMap::new();
            for number in numbers {
                if let Some(first) = state
                    .body_history
                    .get(number)
                    .and_then(|h| h.iter().map(|e| e.edited_ms).min())
                {
                    out.insert(*number, first);
                }
            }
            Ok(out)
        })
    }
}

impl MemoryHub {
    /// Тестовая фикстура (#2637): строка без записанных ревизий тела —
    /// носитель null-контракта поля body_first_edit_at.
    #[cfg(test)]
    pub(crate) fn clear_body_history_for_test(&self, number: u64) {
        let _ = self.with_state(|state| {
            state.body_history.remove(&number);
            Ok(())
        });
    }
}

/// Запись после-образа в историю мока (#2270) с монотонной synthetic
/// меткой: порядок правок детерминирован независимо от часов.
fn record_history(state: &mut HubState, number: u64, body: &str) {
    state.counter += 1;
    let edited_ms = 1_750_000_000_000 + state.counter * 1000;
    state
        .body_history
        .entry(number)
        .or_default()
        .push(uwuwu_usecase::BodyEdit {
            edited_ms,
            editor: "mock".to_string(),
            after_body: body.to_string(),
        });
}

#[async_trait]
impl uwuwu_usecase::WikiRepo for MemoryHub {
    async fn doc_shas(&self) -> UsecaseResult<Vec<(String, String)>> {
        self.with_state(|state| {
            Ok(state
                .docs
                .iter()
                .map(|(slug, md)| {
                    let sha = format!("{:x}", md.len());
                    (slug.clone(), sha)
                })
                .collect())
        })
    }

    async fn read_doc(&self, slug: &str) -> UsecaseResult<Option<String>> {
        self.with_state(|state| Ok(state.docs.get(slug).cloned()))
    }

    /// Снимок стенда для точного поиска: sha фиктивен, содержимое живое.
    /// Фильтр иглы и префикса — тем же контрактом, что у PG-адаптера:
    /// тела только доков с иглой под префиксом, счётчики отдельно.
    async fn grep_docs(
        &self,
        pattern: &str,
        prefix: &str,
    ) -> UsecaseResult<uwuwu_usecase::GrepSnapshot> {
        self.with_state(|state| {
            let mut docs_seen = 0usize;
            let mut docs: Vec<_> = Vec::new();
            for (slug, content) in &state.docs {
                if !uwuwu_usecase::prefix_matches(slug, prefix) {
                    continue;
                }
                docs_seen += 1;
                if content.contains(pattern) {
                    docs.push(uwuwu_usecase::BulkDoc {
                        slug: slug.clone(),
                        content: content.clone(),
                    });
                }
            }
            docs.sort_by(|a, b| a.slug.cmp(&b.slug));
            Ok(uwuwu_usecase::GrepSnapshot {
                sha: "0000000000000000000000000000000000000000".into(),
                total_docs: state.docs.len(),
                docs_seen,
                docs,
            })
        })
    }

    async fn read_doc_with_sha(
        &self,
        slug: &str,
    ) -> UsecaseResult<Option<uwuwu_usecase::DocSnapshot>> {
        self.with_state(|state| {
            Ok(state
                .docs
                .get(slug)
                .map(|content| uwuwu_usecase::DocSnapshot {
                    content: content.clone(),
                    blob_sha: format!("{:x}", content.len()),
                }))
        })
    }

    async fn read_doc_snapshot(
        &self,
        slug: &str,
    ) -> UsecaseResult<Option<uwuwu_usecase::DocSnapshot>> {
        self.read_doc_with_sha(slug).await
    }

    async fn delete_doc(
        &self,
        slug: &str,
        _old_blob_sha: &str,
        _message: &str,
    ) -> UsecaseResult<uwuwu_usecase::DocDeleteCommit> {
        self.with_state(|state| {
            state.docs.remove(slug);
            Ok(uwuwu_usecase::DocDeleteCommit {
                commit_sha: format!("mem-{}", slug.len()),
                post_check: uwuwu_usecase::PostCheck::ConfirmedAbsent,
            })
        })
    }

    async fn list_docs(&self, prefix: &str) -> UsecaseResult<Vec<String>> {
        self.with_state(|state| {
            let norm = prefix.trim_matches('/');
            let mut out: Vec<String> = state
                .docs
                .keys()
                .filter(|p| {
                    norm.is_empty() || p.starts_with(&format!("{norm}/")) || p.as_str() == norm
                })
                .cloned()
                .collect();
            out.sort();
            Ok(out)
        })
    }

    async fn write_doc(&self, slug: &str, content: &str, _message: &str) -> UsecaseResult<()> {
        self.with_state(|state| {
            state.docs.insert(slug.to_string(), content.to_string());
            Ok(())
        })
    }

    async fn append_doc(
        &self,
        slug: &str,
        line: &str,
        _message: &str,
        now: &str,
    ) -> UsecaseResult<uwuwu_usecase::AppendOutcome> {
        self.with_state(|state| {
            let Some(entry) = state.docs.get_mut(slug) else {
                return Err(UsecaseError::AppendMissing(format!(
                    "doc does not exist: {slug}"
                )));
            };
            let (next, fm) = crate::wiki::append_to(entry.clone(), line, now);
            // Дифф-гард дублей #2614 (S5): до мутации состояния стенда.
            if let Some(d) = uwuwu_usecase::docs_insert::duplicate_worsening(entry, &next) {
                return Err(UsecaseError::DocRefused(
                    uwuwu_usecase::docs_insert::duplicate_message(slug, &d),
                ));
            }
            let lines = next.lines().count();
            *entry = next;
            Ok(uwuwu_usecase::AppendOutcome { lines, fm })
        })
    }

    /// Атомарная выдача ID стенда (#2614, S2b): та же чистая функция под
    /// мьютексом состояния — проводной пин видит живую вставку.
    async fn insert_numbered_row(
        &self,
        slug: &str,
        anchor: &str,
        class: uwuwu_usecase::IdClass,
        row_template: &str,
        _message: &str,
        now: &str,
    ) -> UsecaseResult<uwuwu_usecase::InsertOutcome> {
        self.with_state(|state| {
            let Some(entry) = state.docs.get_mut(slug) else {
                return Err(UsecaseError::DocRefused(format!(
                    "refused: insert-nonexistent — doc «{slug}» does not exist; \
                     create it via docs_write; nothing was written"
                )));
            };
            let (next, plan, fm) =
                uwuwu_usecase::docs_insert::apply_insert(entry, anchor, class, row_template, now)
                    .map_err(|r| UsecaseError::DocRefused(r.message(slug, entry)))?;
            let outcome = uwuwu_usecase::docs_insert::outcome_of(entry, &next, &plan, fm);
            *entry = next;
            Ok(outcome)
        })
    }
}

/// Fault-режим e2e-фазы phantom-записей (#1331): мутации носителя
/// отвечают успехом, состояние не меняется — контрольное чтение юзкейса
/// обязано превращать «успех» в громкий отказ. Включение: env
/// UWUWU_MOCK_PHANTOM_WRITES=1 (только мок-хаб стенда, прод не касается).
fn phantom_writes() -> bool {
    std::env::var("UWUWU_MOCK_PHANTOM_WRITES").is_ok_and(|v| v == "1")
}

#[async_trait]
impl IssueFieldStore for MemoryHub {
    async fn load(&self, number: u64) -> UsecaseResult<HashMap<String, String>> {
        self.with_state(|state| {
            let mut out = HashMap::new();
            if let Some(f) = state.fields.get(&number) {
                for slot in SESSION_FIELD_SLOTS {
                    let name = review_session_field(slot);
                    if let Some(s) = f.session(slot) {
                        out.insert(name.into(), s.as_str().to_string());
                    }
                }
                // Legacy-когорта #1710: алиас план-слота остаётся на чтении.
                let legacy = LEGACY_REVIEW_SESSION;
                if let Some(s) = f.session(legacy.slot) {
                    out.insert(legacy.field.into(), s.as_str().to_string());
                }
                if let Some(b) = f.branch() {
                    out.insert("Branch".into(), b.as_str().to_string());
                }
                if let Some(p) = f.pr() {
                    out.insert("PR".into(), p.as_str().to_string());
                }
            }
            // автомерж — поле строки (#402/#1258: один механизм): наружу
            // нормализованное «Automerge» on/off — гейт #1280 читает здесь.
            // Приоритет — тоже поле строки: имя high/medium/low, Empty
            // не отдаётся (пустота = отсутствие ключа, как в живом fields.rs)
            if let Some(t) = state.tasks.get(&number) {
                out.insert(
                    uwuwu_usecase::F_AUTOMERGE.into(),
                    if t.automerge() { "on" } else { "off" }.into(),
                );
                // direct (#1357): поле строки, как automerge/priority на стенде
                out.insert(
                    uwuwu_usecase::F_DIRECT.into(),
                    if t.direct() { "on" } else { "off" }.into(),
                );
                // глубина (#2163): поле строки, как direct на стенде
                if t.depth().is_short() {
                    out.insert(
                        uwuwu_usecase::F_DEPTH.into(),
                        uwuwu_usecase::depth_name(t.depth()).into(),
                    );
                }
                let name = match t.priority() {
                    uwuwu_domain::Priority::High => Some("high"),
                    uwuwu_domain::Priority::Medium => Some("medium"),
                    uwuwu_domain::Priority::Low => Some("low"),
                    uwuwu_domain::Priority::Empty => None,
                };
                if let Some(n) = name {
                    out.insert(uwuwu_usecase::F_PRIORITY.into(), n.into());
                }
            }
            Ok(out)
        })
    }

    async fn store(&self, number: u64, patch: &[(&str, Option<String>)]) -> UsecaseResult<()> {
        if phantom_writes() {
            return Ok(());
        }
        self.with_state(|state| {
            if !state.tasks.contains_key(&number) {
                return Err(UsecaseError::Board(format!("mockhub: #{number} нет")));
            }
            // приоритет (#1259 e2e): задача task_edit пишет F_PRIORITY —
            // на стенде значение живёт в самой строке (Task::set_priority)
            if let Some(v) = patch
                .iter()
                .find(|(name, _)| matches!(*name, uwuwu_usecase::F_PRIORITY))
                .and_then(|(_, v)| v.as_deref())
            {
                let task = state.tasks.get_mut(&number).expect("checked above");
                task.set_priority(uwuwu_usecase::parse_priority(v));
            }
            let f = state.fields.entry(number).or_default();
            // Журнал сессий (#2496): применить после цикла (заимствование `f`).
            let mut journal: Vec<(String, String)> = Vec::new();
            for (name, value) in patch {
                let legacy = LEGACY_REVIEW_SESSION;
                let slot = session_field_slot(name)
                    .or_else(|| (*name == legacy.field).then_some(legacy.slot));
                if let (Some(slot), Some(v)) = (slot, value) {
                    if let Some(s) = uwuwu_domain::SessionRef::parse(v) {
                        journal.push(journal_row(slot, &s));
                        f.set_session(slot, s);
                    }
                    continue;
                }
                match (*name, value) {
                    ("Direct", Some(v)) => {
                        // флаг direct (#1357): поле строки + carrier-запись
                        // state.fields (проекция issue_fields/read_board) —
                        // симметрия set_board_cells, иначе enrichment видит
                        // дефолтный false (#1616)
                        let on = v == "on";
                        if let Some(task) = state.tasks.get_mut(&number) {
                            task.set_direct(on);
                        }
                        f.set_direct(on);
                    }
                    ("Direct", None) => {
                        if let Some(task) = state.tasks.get_mut(&number) {
                            task.set_direct(false);
                        }
                        f.set_direct(false);
                    }
                    ("Depth", Some(v)) => {
                        // глубина (#2163): поле строки + carrier-запись
                        // state.fields — симметрия set_board_cells
                        let parsed = uwuwu_usecase::parse_depth(v);
                        if let Some(task) = state.tasks.get_mut(&number) {
                            task.set_depth(parsed);
                        }
                        f.set_depth(parsed);
                    }
                    ("Branch", Some(v)) => {
                        if let Some(b) = uwuwu_domain::BranchName::parse(v) {
                            f.set_branch(b);
                        }
                    }
                    ("Automerge" | "Autodone", Some(v)) => {
                        // автомерж-ячейка (#1232): canonical «Automerge»,
                        // legacy «Autodone» — в одну клетку; on/true — вкл.
                        // Хранилище — поле строки (#402/#1258: один механизм,
                        // карта снесена; load нормализует наружу — #1280)
                        if let Some(task) = state.tasks.get_mut(&number) {
                            task.set_automerge(v == "on" || v == "true");
                        }
                    }
                    ("Automerge" | "Autodone", None) => {
                        // очистка по контракту store (None — снять);
                        // в поле строки два состояния — false как default
                        if let Some(task) = state.tasks.get_mut(&number) {
                            task.set_automerge(false);
                        }
                    }
                    ("PR", Some(v)) => {
                        if let Some(p) = uwuwu_domain::PrUrl::parse(v) {
                            // зеркально мапперу носителя (#1155): ветка есть —
                            // кодовый PullRequest, нет — безветочный артефакт
                            if f.branch().is_some() {
                                let _ = f.open_pr(p);
                            } else {
                                f.set_artifact(p);
                            }
                        }
                    }
                    // «Приоритет» — поле строки (#402 set_board_cells):
                    // issue-филд store больше не пишет приоритет, ветка
                    // выпилена (#1280 резолв мержа — мёртвый носитель)
                    _ => {}
                }
            }
            apply_session_journal(state, number, journal);
            Ok(())
        })
    }
}

#[async_trait]
impl uwuwu_usecase::GoalsRepo for MemoryHub {
    /// E2E-стенд: целей нет — goal_list честно отвечает «не заведены».
    async fn open_goals(&self, _project: &str) -> UsecaseResult<Vec<uwuwu_usecase::Goal>> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    //! Пины порта на MemoryHub (#1235): досочный фильтр row_status и
    //! свежесть носителя после записи. Гард канона edit() сверяется с
    //! row_status — семантика носителя (борд-уважение, read-your-writes)
    //! не должна ползти.

    use super::*;
    use crate::api::test_support::StubState;
    use crate::clock::SystemClock;
    use std::sync::Arc;
    use uwuwu_usecase::{TaskPatch, TaskWriteUseCase, TaskWriter};

    /// MemoryHub::set_pr без HTTP (#1519, ревью Low раунда 3): инвариант
    /// «PR требует ветку» (open_pr) и запись canonical ячейки — пин шва
    /// носителя рядом с соседними set_branch/set_board_cells.
    #[tokio::test]
    async fn set_pr_requires_branch_then_sets_cell() {
        let hub = MemoryHub::with_seeds(vec![SeedRow {
            board: Some("Задачи uwuwu".into()),
            number: 31,
            status: Status::ReviewResult,
            priority: Priority::Empty,
            days_closed: 0,
            direct: false,
            depth: Depth::Full,
        }]);
        let url = uwuwu_domain::PrUrl::parse("https://github.com/a/c/pull/31").unwrap();
        // без ветки — инвариант open_pr: PR без ветки не существует
        assert!(
            hub.set_pr("Задачи uwuwu", 31, &url).await.is_err(),
            "PR без ветки отвергается"
        );
        let branch = uwuwu_domain::BranchName::parse("work/task-31").unwrap();
        hub.set_branch("Задачи uwuwu", 31, &branch).await.unwrap();
        hub.set_pr("Задачи uwuwu", 31, &url).await.unwrap();
        let fields = hub.issue_fields(31).await.unwrap();
        assert_eq!(
            fields.pr().map(|u| u.as_str()),
            Some("https://github.com/a/c/pull/31"),
            "canonical ячейка несёт резолв"
        );
    }

    /// Закрытая строка стенда (#1403 в новой семантике #2495): issue
    /// закрыт мимо task_close — close_issue_ext стенда зеркалит прод
    /// (w_close_issue_ext): Done ставится в колонку статуса, внешнего
    /// закрывателя «поле против state» в PG-эпоху нет.
    async fn split_row() -> (MemoryHub, u64) {
        let hub = MemoryHub::with_seeds(vec![SeedRow {
            board: Some("Задачи uwuwu".into()),
            number: 21,
            status: Status::ReviewResult,
            priority: Priority::Empty,
            days_closed: 0,
            direct: false,
            depth: Depth::Full,
        }]);
        // сид стенда ленивый (ensure_seed на чтениях) — прогрев до close
        assert!(
            hub.row_exists("Задачи uwuwu", 21).await.expect("seed"),
            "сид-строка #21 на доске"
        );
        hub.close_issue_ext(21, false)
            .await
            .expect("закрытие issue мимо task_close");
        (hub, 21)
    }

    #[tokio::test]
    async fn close_issue_ext_puts_done_in_the_column() {
        let (hub, n) = split_row().await;
        let current = hub
            .row_status("Задачи uwuwu", n)
            .await
            .expect("чтение носителя");
        assert_eq!(
            current,
            Some(Status::Done),
            "Done стоит в колонке: гард и карточка читают одно"
        );
        let issue = hub.read_issue("Задачи uwuwu", n).await.expect("карточка");
        assert_eq!(issue.task.status(), Status::Done);
    }

    /// Расщеплённый сид (#2495): статус колонки — Needs attention при
    /// заполненной дате закрытия (days_closed) — row_status возвращает
    /// колонку, а не Done по дате, как прод после фикса w_row_status.
    #[tokio::test]
    async fn row_status_reads_column_over_stale_closed_at() {
        let hub = MemoryHub::with_seeds(vec![SeedRow {
            board: Some("Задачи uwuwu".into()),
            number: 22,
            status: Status::NeedsAttention,
            priority: Priority::Empty,
            days_closed: 1,
            direct: false,
            depth: Depth::Full,
        }]);
        let current = hub
            .row_status("Задачи uwuwu", 22)
            .await
            .expect("чтение носителя");
        assert_eq!(
            current,
            Some(Status::NeedsAttention),
            "канонична колонка: дата поверх статуса не подменяет Done"
        );
    }

    #[tokio::test]
    async fn edit_on_split_row_is_blocked_with_canon_error() {
        let (hub, n) = split_row().await;
        let hub = Arc::new(hub);
        let writer = TaskWriteUseCase {
            board: hub.clone() as Arc<dyn TaskBoardRepo>,
            fields: hub as Arc<dyn IssueFieldStore>,
            boards: vec![("uwuwu".to_string(), "Задачи uwuwu".to_string())],
            clock: Arc::new(SystemClock),
            state: Arc::new(StubState::default()),
        };
        let patch = TaskPatch {
            status: Some(Status::NeedsAttention),
            ..Default::default()
        };
        let err = writer
            .edit("uwuwu", n, patch)
            .await
            .expect_err("фантомный переход в закрытую строку отклонён гардом");
        assert!(
            format!("{err}").contains("outside the pipeline canon"),
            "громкая канон-ошибка про терминальность, получили: {err}"
        );
    }

    #[tokio::test]
    async fn row_status_respects_board_tag() {
        let hub = MemoryHub::with_seeds(vec![SeedRow {
            board: Some("Задачи uwuwu".into()),
            number: 11,
            status: Status::Analys,
            priority: Priority::Empty,
            days_closed: 0,
            direct: false,
            depth: Depth::Full,
        }]);
        let own = hub
            .row_status("Задачи uwuwu", 11)
            .await
            .expect("чтение своей доски");
        assert_eq!(own, Some(Status::Analys));
        // номер на чужой доске — None («строка не на доске»), а не статус
        // чужой доски: код-ревью #1235 Low-1, носители борд-уважающие
        let foreign = hub
            .row_status("Задачи demo-project", 11)
            .await
            .expect("чтение чужой доски");
        assert_eq!(foreign, None, "строка другой доски — None");
        // без тега — видна на любой доске стенда
        let hub_free = MemoryHub::with_seed(Some((7, Status::InProgress)));
        let any = hub_free
            .row_status("какая-то доска", 7)
            .await
            .expect("чтение без тега");
        assert_eq!(any, Some(Status::InProgress));
    }

    #[tokio::test]
    async fn row_exists_respects_board_tag_and_absent_rows() {
        // Pv2-путь close() (#1236): поиск доски строки — предикат
        // присутствия (строка без читаемого Status всё ещё строка),
        // борд-уважение — как у row_status (#1235 Low-1), мисса — false.
        let hub = MemoryHub::with_seeds(vec![SeedRow {
            board: Some("Задачи uwuwu".into()),
            number: 11,
            status: Status::Analys,
            priority: Priority::Empty,
            days_closed: 0,
            direct: false,
            depth: Depth::Full,
        }]);
        assert!(
            hub.row_exists("Задачи uwuwu", 11)
                .await
                .expect("чтение своей доски"),
            "строка своей доски — true"
        );
        assert!(
            !hub.row_exists("Задачи demo-project", 11)
                .await
                .expect("чтение чужой доски"),
            "номер другой доски — не наша строка"
        );
        assert!(
            !hub.row_exists("Задачи uwuwu", 99).await.expect("мисса"),
            "несуществующая строка — false"
        );
        // строка без тега видна на любой доске стенда (паритет row_status)
        let hub_free = MemoryHub::with_seed(Some((7, Status::InProgress)));
        assert!(
            hub_free
                .row_exists("какая-то доска", 7)
                .await
                .expect("чтение без тега"),
            "строка без тега — на любой доске"
        );
    }

    #[tokio::test]
    async fn set_status_is_visible_to_row_status_immediately() {
        // read-your-writes на носителе: запись статусного пути видна
        // свежему чтению без окна стэйла (#1235). Порядок — как в edit():
        // гард читает row_status ДО set_status (заодно материализует сид).
        let hub = MemoryHub::with_seed(Some((7, Status::Analys)));
        let current = hub.row_status("B", 7).await.expect("чтение до записи");
        assert_eq!(current, Some(Status::Analys));
        hub.set_status("B", 7, Status::Todo)
            .await
            .expect("легальное ребро Analys → Todo");
        let fresh = hub.row_status("B", 7).await.expect("чтение после записи");
        assert_eq!(fresh, Some(Status::Todo), "свежая запись видна сразу");
    }

    /// #1619: гейт канона пропустил возврат из Needs attention по ответу
    /// владельца — носитель стенда обязан зафиксировать принятую запись.
    /// До правки мок молча игнорировал ребро через `Task::transition` и
    /// отвечал «Confirmed», хотя task_get продолжал показывать старый статус.
    #[tokio::test]
    async fn owner_answer_reopen_is_visible_to_carrier_reads() {
        let hub = MemoryHub::with_seed(Some((7, Status::NeedsAttention)));
        hub.row_status("B", 7).await.expect("материализация сида");
        hub.set_status("B", 7, Status::Design)
            .await
            .expect("возврат по ответу владельца принят гардом");
        let issue = hub.read_issue("B", 7).await.expect("чтение носителя");
        assert_eq!(
            issue.task.status(),
            Status::Design,
            "принятая запись видна task_get — квитанция не врёт"
        );
        assert_eq!(
            hub.row_status("B", 7).await.expect("свежий статус"),
            Some(Status::Design),
            "повторный гард видит записанный статус"
        );
    }

    #[tokio::test]
    async fn automerge_field_persists_to_rows() {
        // #1155 (поручение владельца): mock-носитель хранит автомерж-ячейку —
        // write-path («Automerge», legacy «Autodone» в одну клетку) →
        // снапшот-риды несут флаг; без этого тик стенда слеп к мерж-гейту
        // (automerge_ready всегда false) и fm врёт «automerge: false».
        // Хранилище — поле строки (#1258: один механизм, карта снесена)
        let hub = MemoryHub::with_seed(Some((9, Status::UserReview)));
        use uwuwu_usecase::IssueFieldStore;
        // сид материализуется лениво (ensure_seed на ридах) — как в пине
        // row_status #1235: чтение до записи
        hub.read_board("B").await.expect("материализация сида");
        hub.store(9, &[(uwuwu_usecase::F_AUTOMERGE, Some("on".to_string()))])
            .await
            .expect("canonical write");
        let rows = hub.read_board("B").await.expect("board");
        assert!(
            rows.iter().find(|t| t.number() == 9).unwrap().automerge(),
            "canonical «Automerge»: on → true на строке снапшота"
        );
        assert!(hub.read_issue("B", 9).await.unwrap().task.automerge());

        hub.store(9, &[("Autodone", Some("off".to_string()))])
            .await
            .expect("legacy write");
        assert!(
            !hub.read_board("B").await.unwrap()[0].automerge(),
            "legacy «Autodone» пишет в ту же ячейку (off)"
        );

        hub.store(9, &[("Automerge", None)]).await.expect("clear");
        assert!(
            !hub.read_board("B").await.unwrap()[0].automerge(),
            "None — очистка по контракту store"
        );
    }

    /// Read-your-writes нестатусных ячеек снапшота (#1258): запись
    /// Приоритета/Automerge видна read_board сразу. До фикса поля шли
    /// мимо стейта (fields.store их терял) — task_list показывал
    /// до-мутационные значения до TTL (проба на проде 18.11).
    #[tokio::test]
    async fn board_cells_are_visible_to_read_board_immediately() {
        let hub = MemoryHub::with_seed(Some((7, Status::Analys)));
        hub.set_board_cells("B", 7, Some("high"), Some(true), None, None, None)
            .await
            .expect("запись ячеек");
        let rows = hub.read_board("B").await.expect("чтение доски");
        let t = rows
            .iter()
            .find(|t| t.number() == 7)
            .expect("строка на доске");
        assert_eq!(
            t.priority(),
            uwuwu_domain::Priority::High,
            "приоритет виден сразу"
        );
        assert!(t.automerge(), "automerge виден сразу");
    }

    /// Свежая строка (окно create: add_to_board инвалидирует снапшот ДО
    /// записи полей) — записанные поля приземляются в read_board (#1258).
    #[tokio::test]
    async fn created_row_board_cells_landed_in_read_board() {
        let hub = MemoryHub::with_seed(None);
        let n = hub
            .create_issue("B", "uwuwu", "строка", "тело", Some("Refactoring"))
            .await
            .expect("создание строки");
        hub.set_board_cells("B", n, Some("low"), Some(false), None, None, None)
            .await
            .expect("запись ячеек свежей строки");
        let rows = hub.read_board("B").await.expect("чтение доски");
        let t = rows
            .iter()
            .find(|t| t.number() == n)
            .expect("строка на доске");
        assert_eq!(t.priority(), uwuwu_domain::Priority::Low);
        assert_eq!(
            t.kind(),
            Some(uwuwu_domain::TaskType::Refactoring),
            "#1271: тип из POST create виден в read_board стенда"
        );
        assert!(!t.automerge());
    }

    #[test]
    fn parse_seeds_reads_class_flags_tail() {
        // #1933/#2163: пару `Direct` + укороченная глубина инвариант записи не пропускает
        // (create и task_edit), стенду она нужна входом гарда — хвост
        // сида. Оба написания класса (`ft` из доки, `fact_track`) — одно.
        let rows = parse_seeds(
            "stand:903:In Progress:high:0:classes=direct+ft;\
             stand:904:In Progress:high:0:classes=fact_track;\
             stand:905:In Progress:high:0:classes=direct\
             ;stand:906:In Progress:high:0:classes=lite",
        );
        let flags = |n: u64| {
            rows.iter()
                .find(|r| r.number == n)
                .map(|r| (r.direct, r.depth))
        };
        assert_eq!(flags(903), Some((true, Depth::Fast)), "пара: direct + ft");
        assert_eq!(flags(904), Some((false, Depth::Fast)), "одиночный быстрый");
        assert_eq!(flags(905), Some((true, Depth::Full)), "одиночный direct");
        assert_eq!(
            rows.iter().find(|r| r.number == 906).map(|r| r.depth),
            Some(Depth::Lite),
            "суффикс глубины lite читается сидом"
        );
        // хвост классов не съедает приоритет и возраст закрытия
        let pair = rows.iter().find(|r| r.number == 903).unwrap();
        assert_eq!(pair.priority, Priority::High);
        assert_eq!(pair.days_closed, 0);
    }

    /// #1933: пара классов — единственный вход сценария парковки на стенде
    /// (инвариант записи пару не пропускает). Сид обязан положить флаги в
    /// оба носителя тика: строку снапшота и REST-обогащение. Потеря любого
    /// делает гард пары слепым и стендовый e2e — пустым.
    #[tokio::test]
    async fn seeded_class_pair_reaches_snapshot_and_enrichment() {
        let hub = MemoryHub::with_seeds(parse_seeds(
            "stand:903:In Progress:high:0:classes=direct+ft;\
             stand:904:In Progress:high:0:classes=ft",
        ));
        let rows = hub.read_board("stand").await.expect("доска");
        let flags = |n: u64| {
            rows.iter()
                .find(|t| t.number() == n)
                .map(|t| (t.direct(), t.depth()))
        };
        assert_eq!(flags(903), Some((true, Depth::Fast)), "пара видна снапшоту");
        assert_eq!(flags(904), Some((false, Depth::Fast)), "одиночная глубина");

        let pair = hub.issue_fields(903).await.expect("обогащение");
        assert!(
            pair.direct() && pair.depth().is_short(),
            "пара видна REST-обогащению — гард тика её увидит"
        );
        let single = hub.issue_fields(904).await.expect("обогащение");
        assert!(
            !single.direct() && single.depth().is_short(),
            "обогащение не дорисовывает соседний флаг"
        );
    }

    /// #1933/#2163: глубина едет путём `direct`. Запись ячейки
    /// доски обязана попасть в оба носителя: иначе `apply_fields` сбросит
    /// флаг на первом же чтении (прецеденты direct #1616, complexity #1689).
    #[tokio::test]
    async fn depth_cell_write_reaches_snapshot_and_enrichment() {
        let hub = MemoryHub::with_seeds(parse_seeds("stand:905:In Progress:high:0"));
        hub.read_board("stand").await.expect("материализация сида");
        hub.set_board_cells("stand", 905, None, None, None, Some("fast"), None)
            .await
            .expect("запись глубины");
        let rows = hub.read_board("stand").await.expect("доска");
        let row = rows.iter().find(|t| t.number() == 905).expect("строка");
        assert_eq!(row.depth(), Depth::Fast, "глубина видна снапшоту");
        assert!(!row.direct(), "соседний флаг не задет");
        assert_eq!(
            hub.issue_fields(905).await.expect("обогащение").depth(),
            Depth::Fast,
            "глубина в REST-обогащении — apply_fields её не сбросит"
        );

        hub.set_board_cells("stand", 905, None, None, None, Some("full"), None)
            .await
            .expect("снятие глубины");
        let rows = hub.read_board("stand").await.expect("доска");
        assert_eq!(
            rows.iter()
                .find(|t| t.number() == 905)
                .expect("строка")
                .depth(),
            Depth::Full,
            "снятая глубина не держится в снапшоте"
        );
        assert_eq!(
            hub.issue_fields(905).await.expect("обогащение").depth(),
            Depth::Full,
            "снятая глубина не держится в обогащении"
        );
    }

    #[tokio::test]
    async fn seeded_priority_reaches_read_board() {
        // Носитель приоритета на стенде (преемпшен CUP #1259): сид с
        // хвостом «:priority» виден тику как приоритет строки доски
        let hub = MemoryHub::with_seeds(parse_seeds(
            "2046:In Progress:High;2048:In Progress:low;2049:Design",
        ));
        let rows = hub.read_board("Задачи uwuwu").await.expect("доска");
        let prio = |n: u64| rows.iter().find(|t| t.number() == n).map(|t| t.priority());
        assert_eq!(prio(2046), Some(Priority::High), "сид-приоритет High");
        assert_eq!(prio(2048), Some(Priority::Low), "регистр не влияет");
        assert_eq!(
            prio(2049),
            Some(Priority::Empty),
            "сид без хвоста — дефолт Empty"
        );
    }

    #[tokio::test]
    async fn task_edit_priority_updates_row() {
        // Понижение приоритета активной строки (#1259 e2e): task_edit
        // пишет F_PRIORITY через IssueFieldStore — строка меняет приоритет
        // (can_preempt живёт в строке доски, не в полях-носителях)
        let hub = MemoryHub::with_seeds(parse_seeds("2046:In Progress:High"));
        // материализация сида (в проде edit() гардит row_status ДО store)
        hub.read_board("Задачи uwuwu").await.expect("доска");
        hub.store(2046, &[(uwuwu_usecase::F_PRIORITY, Some("low".into()))])
            .await
            .expect("запись приоритета");
        let rows = hub.read_board("Задачи uwuwu").await.expect("доска");
        let prio = rows
            .iter()
            .find(|t| t.number() == 2046)
            .map(|t| t.priority());
        assert_eq!(
            prio,
            Some(Priority::Low),
            "task_edit-приоритет виден строке"
        );
    }

    #[tokio::test]
    async fn archived_row_leaves_board_but_stays_readable() {
        // Холодный ящик (#1293, сценарий «Проверки»): архивная строка
        // покидает read_board (снапшот сжат), но знание не теряется —
        // issue-first чтение (task_get) и статус доступны. Регресс до
        // archived-фильтра в read_issue/row_status краснит вторую половину.
        let hub = MemoryHub::with_seeds(parse_seeds("Задачи uwuwu:2049:Done:low:14"));
        let before = hub.read_board("Задачи uwuwu").await.expect("доска до");
        assert!(
            before.iter().any(|t| t.number() == 2049),
            "свежий Done-сид на доске до архивации"
        );
        hub.archive_row("Задачи uwuwu", 2049)
            .await
            .expect("архивация терминальной строки");
        let after = hub.read_board("Задачи uwuwu").await.expect("доска после");
        assert!(
            !after.iter().any(|t| t.number() == 2049),
            "архивная строка покинула снапшот"
        );
        let view = hub
            .read_issue("Задачи uwuwu", 2049)
            .await
            .expect("issue-first чтение архивной строки (task_get холодный путь)");
        assert_eq!(
            view.task.number(),
            2049,
            "тело/мета строки доступны после архива"
        );
        let status = hub
            .row_status("Задачи uwuwu", 2049)
            .await
            .expect("статус архивной строки");
        assert_eq!(status, Some(Status::Done), "статус не потерян");
    }

    /// Журнал сессий стенда (#2496): клейм пишет строку, повторный клейм
    /// того же слота и clear_session метят прежнюю cleared (не удаляют),
    /// lookup по префиксу отдаёт новейшую первой, точный id не цепляем
    /// чужих префиксов длиннее запрошенного за точный матч (фильтр
    /// вызывающего сравнивает строки целиком).
    #[tokio::test]
    async fn session_owners_journal_keeps_cleared_and_newest_first() {
        let hub = MemoryHub::with_seeds(parse_seeds("2049:Design"));
        hub.read_board("Задачи uwuwu")
            .await
            .expect("материализация сида");
        hub.set_session("Задачи uwuwu", 2049, Slot::Dev, "ses_aaaaaaaa111")
            .await
            .expect("клейм 1");
        hub.set_session("Задачи uwuwu", 2049, Slot::Dev, "ses_aaaaaaaa222")
            .await
            .expect("клейм 2 снимает первый");
        let owners = hub
            .session_owner_by_id_or_prefix("ses_aaaaaaaa")
            .await
            .expect("lookup по префиксу");
        assert_eq!(owners.len(), 2, "cleared-строка сохранена: {owners:?}");
        assert_eq!(owners[0].session_id, "ses_aaaaaaaa222", "новейшая первой");
        assert!(owners[0].cleared_at.is_none(), "активная строка жива");
        assert!(owners[1].cleared_at.is_some(), "прежняя — cleared");
        assert_eq!(owners[0].slot, "dev");
        assert!(!owners[0].claimed_at.is_empty(), "claimed_at — RFC3339");
        hub.clear_session("Задачи uwuwu", 2049, Slot::Dev)
            .await
            .expect("clear");
        let exact = hub
            .session_owner_by_id_or_prefix("ses_aaaaaaaa222")
            .await
            .expect("lookup по точному id");
        assert_eq!(exact.len(), 1);
        assert!(exact[0].cleared_at.is_some(), "снятая строка видна lookup");
        let none = hub
            .session_owner_by_id_or_prefix("ses_zzzzzzzz")
            .await
            .expect("lookup чужого id");
        assert!(none.is_empty());
    }

    /// Семейная семантика носителя стенда (#1237, mirror github/hub.rs):
    /// Design-спавн пишет в канонический ключ семьи («Сессия dev» = Dev),
    /// чтение разворачивает ячейку на оба слота — дев-сессия «переезжает»
    /// из Design в In Progress без нового спавна (прод-геометрия wake).
    /// До фикса: per-slot запись давала пустой дев-слот — тик спавнил
    /// свежего дева, wake-путь без адресата.
    #[tokio::test]
    async fn design_session_reads_in_dev_slot_after_transition() {
        let hub = MemoryHub::with_seeds(parse_seeds("2049:Design"));
        hub.read_board("Задачи uwuwu")
            .await
            .expect("материализация сида");
        hub.set_session("Задачи uwuwu", 2049, Slot::Design, "ses_design1")
            .await
            .expect("запись design-сессии");
        let rows = hub.read_board("Задачи uwuwu").await.expect("доска");
        let t = rows.iter().find(|t| t.number() == 2049).expect("строка");
        assert_eq!(
            t.session_of(Slot::Design),
            Some("ses_design1"),
            "Design-слот видит сессию"
        );
        assert_eq!(
            t.session_of(Slot::Dev),
            Some("ses_design1"),
            "семейная ячейка: та же сессия в дев-слоте — переход Design → In Progress не спавнит нового дева"
        );
    }

    /// Design-запись surfaceится в IssueFieldStore::load как «Сессия dev»
    /// (#1237): одна ячейка семьи — MCP-чтение полей согласовано с тиком
    /// (до фикса load был слеп к Design-ключу).
    #[tokio::test]
    async fn fields_load_surfaces_design_session_as_dev_field() {
        let hub = MemoryHub::with_seeds(parse_seeds("2049:Design"));
        hub.read_board("Задачи uwuwu")
            .await
            .expect("материализация сида");
        hub.set_session("Задачи uwuwu", 2049, Slot::Design, "ses_design1")
            .await
            .expect("запись design-сессии");
        let fields = uwuwu_usecase::IssueFieldStore::load(&hub, 2049)
            .await
            .expect("поля");
        assert_eq!(
            fields.get(F_DEV_SESSION).map(String::as_str),
            Some("ses_design1"),
            "Design-спавн виден как «Сессия dev»"
        );
    }

    /// Clear одной стороны семьи снимает ячейку целиком (#1237): одно
    /// поле носителя — clear_session(Dev) и clear_session(Design) равнозначны.
    #[tokio::test]
    async fn clear_session_removes_family_cell_from_both_sides() {
        let hub = MemoryHub::with_seeds(parse_seeds("2049:Design"));
        hub.read_board("Задачи uwuwu")
            .await
            .expect("материализация сида");
        hub.set_session("Задачи uwuwu", 2049, Slot::Design, "ses_design1")
            .await
            .expect("запись design-сессии");
        hub.clear_session("Задачи uwuwu", 2049, Slot::Dev)
            .await
            .expect("clear дев-слотом");
        let rows = hub.read_board("Задачи uwuwu").await.expect("доска");
        let t = rows.iter().find(|t| t.number() == 2049).expect("строка");
        assert_eq!(t.session_of(Slot::Design), None, "ячейка снята для Design");
        assert_eq!(t.session_of(Slot::Dev), None, "ячейка снята для Dev");
        // симметрично: запись дев-слотом, clear design-слотом
        hub.set_session("Задачи uwuwu", 2049, Slot::Dev, "ses_dev2")
            .await
            .expect("запись дев-сессии");
        hub.clear_session("Задачи uwuwu", 2049, Slot::Design)
            .await
            .expect("clear design-слотом");
        let rows = hub.read_board("Задачи uwuwu").await.expect("доска");
        let t = rows.iter().find(|t| t.number() == 2049).expect("строка");
        assert_eq!(t.session_of(Slot::Design), None);
        assert_eq!(t.session_of(Slot::Dev), None);
    }

    #[test]
    fn review_sessions_are_not_family_shared() {
        // #1710: геометрия мока обязана совпадать с продом — ревью-слоты
        // независимые ячейки, только дев-семья остаётся общей
        assert_eq!(family_cell(Slot::ResultReview), Slot::ResultReview);
        assert_eq!(family_cell(Slot::TestReview), Slot::TestReview);
        let mut fields = TaskFields::default();
        fields.set_session(
            Slot::PlanReview,
            uwuwu_domain::SessionRef::parse("ses_plan").expect("ses_"),
        );
        let expanded = expand_families(&fields);
        assert_eq!(
            expanded.session(Slot::PlanReview).map(|s| s.as_str()),
            Some("ses_plan")
        );
        assert_eq!(expanded.session(Slot::ResultReview), None);
    }

    /// Ревью-ячейки независимы (#1710): каждая стадия держит свою сессию.
    #[tokio::test]
    async fn review_session_cells_are_exclusive() {
        let hub = MemoryHub::with_seed(Some((9, Status::ReviewPlan)));
        hub.read_board("B").await.expect("материализация сида");
        hub.set_session("B", 9, Slot::PlanReview, "ses_review1")
            .await
            .expect("запись ревью-сессии");
        let rows = hub.read_board("B").await.expect("доска");
        let t = rows.iter().find(|t| t.number() == 9).expect("строка");
        assert_eq!(t.session_of(Slot::PlanReview), Some("ses_review1"));
        assert_eq!(t.session_of(Slot::ResultReview), None);
        hub.set_session("B", 9, Slot::ResultReview, "ses_result1")
            .await
            .expect("запись result-сессии");
        let rows = hub.read_board("B").await.expect("доска");
        let t = rows.iter().find(|t| t.number() == 9).expect("строка");
        assert_eq!(t.session_of(Slot::PlanReview), Some("ses_review1"));
        assert_eq!(t.session_of(Slot::ResultReview), Some("ses_result1"));
        hub.clear_session("B", 9, Slot::ResultReview)
            .await
            .expect("clear result-слотом");
        let rows = hub.read_board("B").await.expect("доска");
        let t = rows.iter().find(|t| t.number() == 9).expect("строка");
        assert_eq!(
            t.session_of(Slot::PlanReview),
            Some("ses_review1"),
            "clear result-слота не трогает план-сессию"
        );
        assert_eq!(t.session_of(Slot::ResultReview), None);
    }

    /// Владелец дев-поля (#1237 на границе): запись поля даёт Dev, а не
    /// Design — иначе `load` читает чужую ячейку и сессия теряется.
    #[tokio::test]
    async fn dev_field_store_load_keeps_dev_owner() {
        // Arrange
        let hub = MemoryHub::with_seed(Some((10, Status::ReviewTesting)));
        hub.read_board("B").await.expect("сид");
        // Act
        IssueFieldStore::store(&hub, 10, &[(F_DEV_SESSION, Some("ses_dev".into()))])
            .await
            .expect("запись дев-поля");
        // Assert
        let fields = IssueFieldStore::load(&hub, 10).await.expect("поля");
        assert_eq!(
            fields.get(F_DEV_SESSION).map(String::as_str),
            Some("ses_dev")
        );
        let task = hub.issue_fields(10).await.expect("issue_fields");
        assert_eq!(task.session(Slot::Dev).map(|s| s.as_str()), Some("ses_dev"));
        assert_eq!(
            task.session(Slot::Design).map(|s| s.as_str()),
            Some("ses_dev")
        );
    }

    /// Legacy-алиас #1710 сохраняется и на записи, и на чтении мока.
    #[tokio::test]
    async fn legacy_session_field_roundtrips_as_plan_alias() {
        // Arrange
        let hub = MemoryHub::with_seed(Some((12, Status::ReviewTesting)));
        hub.read_board("B").await.expect("сид");
        let legacy = LEGACY_REVIEW_SESSION;
        // Act
        IssueFieldStore::store(&hub, 12, &[(legacy.field, Some("ses_plan".into()))])
            .await
            .expect("запись legacy-поля");
        // Assert
        let fields = IssueFieldStore::load(&hub, 12).await.expect("поля");
        assert_eq!(
            fields.get(legacy.field).map(String::as_str),
            Some("ses_plan")
        );
        let task = hub.issue_fields(12).await.expect("issue_fields");
        assert_eq!(
            task.session(legacy.slot).map(|s| s.as_str()),
            Some("ses_plan")
        );
        assert_eq!(task.session(Slot::ResultReview), None);
    }

    /// Все канонические владельцы полей на границе `IssueFieldStore`:
    /// каждое поле пишется в свой слот и читается обратно тем же полем.
    /// Перебор идёт по контракту — новый владелец попадает в пин сам.
    #[tokio::test]
    async fn every_canonical_session_field_roundtrips_to_its_owner() {
        // Arrange
        let hub = MemoryHub::with_seed(Some((13, Status::ReviewTesting)));
        hub.read_board("B").await.expect("сид");
        let patch: Vec<_> = SESSION_FIELD_SLOTS
            .iter()
            .enumerate()
            .map(|(i, &slot)| (review_session_field(slot), Some(format!("ses_owner{i}"))))
            .collect();
        // Act
        IssueFieldStore::store(&hub, 13, &patch)
            .await
            .expect("запись канонических полей");
        let fields = IssueFieldStore::load(&hub, 13).await.expect("поля");
        let task = hub.issue_fields(13).await.expect("issue_fields");
        // Assert: локальная сессия слота, а не равенство двух `Option`.
        for (i, &slot) in SESSION_FIELD_SLOTS.iter().enumerate() {
            let marker = format!("ses_owner{i}");
            assert_eq!(
                fields.get(review_session_field(slot)).map(String::as_str),
                Some(marker.as_str()),
                "поле слота {slot:?} прочитано не из своей сессии"
            );
            assert_eq!(
                task.session(slot).map(|s| s.as_str()),
                Some(marker.as_str()),
                "слот {slot:?} получил чужую сессию"
            );
        }
        // Design — псевдоним дев-поля, не отдельный владелец (#1237).
        assert_eq!(
            task.session(Slot::Design).map(|s| s.as_str()),
            Some("ses_owner0")
        );
    }

    /// Граница носителя (#1710): три сессии проходят полный round-trip
    /// через IssueFieldStore — три разных поля, снятие среднего не трогает
    /// крайние. До правки мок разворачивал план в результат, пин красный.
    #[tokio::test]
    async fn review_sessions_roundtrip_through_issue_fields() {
        // Arrange
        let hub = MemoryHub::with_seed(Some((11, Status::ReviewTesting)));
        hub.read_board("B").await.expect("материализация сида");
        // Act
        hub.set_session("B", 11, Slot::PlanReview, "ses_plan")
            .await
            .expect("запись план-сессии");
        hub.set_session("B", 11, Slot::ResultReview, "ses_result")
            .await
            .expect("запись result-сессии");
        hub.set_session("B", 11, Slot::TestReview, "ses_test")
            .await
            .expect("запись test-сессии");
        let fields = IssueFieldStore::load(&hub, 11).await.expect("поля");
        // Assert
        assert_eq!(
            fields.get(F_PLAN_REVIEW_SESSION).map(String::as_str),
            Some("ses_plan")
        );
        assert_eq!(
            fields.get(F_RESULT_REVIEW_SESSION).map(String::as_str),
            Some("ses_result")
        );
        assert_eq!(
            fields.get(F_TEST_REVIEW_SESSION).map(String::as_str),
            Some("ses_test")
        );
        // Act: снимаем только среднюю стадию
        hub.clear_session("B", 11, Slot::ResultReview)
            .await
            .expect("clear result-слота");
        let after = IssueFieldStore::load(&hub, 11).await.expect("поля после");
        // Assert
        assert_eq!(
            after.get(F_PLAN_REVIEW_SESSION).map(String::as_str),
            Some("ses_plan")
        );
        assert_eq!(
            after.get(F_RESULT_REVIEW_SESSION),
            None,
            "result-поле снято"
        );
        assert_eq!(
            after.get(F_TEST_REVIEW_SESSION).map(String::as_str),
            Some("ses_test")
        );
    }
}
