//! Персистентное состояние тика: JSON-файл (volume), атомарная запись.
//! Реализация порта TickStateStore.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use uwuwu_domain::{Slot, Status};
use uwuwu_usecase as naming;
use uwuwu_usecase::Clock;
use uwuwu_usecase::CronRow;
use uwuwu_usecase::CronRunTrack;
use uwuwu_usecase::CronStateStore;
use uwuwu_usecase::DreamerMark;
use uwuwu_usecase::McpSurfaceStore;
use uwuwu_usecase::QuestionRecord;
use uwuwu_usecase::TaskDream;
use uwuwu_usecase::TaskDreamerStore;
use uwuwu_usecase::TickStateStore;
use uwuwu_usecase::TASK_DREAM_RETENTION_MS;
use uwuwu_usecase::{UsecaseError, UsecaseResult};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct RowState {
    /// Вход строки в текущий статус (ms) — факт носителя: раунд сталла
    /// стартует со смены статуса, а не с хода держателя (#2016).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    status_entry_ms: Option<u64>,
    /// Последний статус, виденный тиком (детект переходов стадии —
    /// канон сессий: переход стадии = раунд слота; мастер-сессии
    /// ревьюверов переживают циклы, #1626).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_status: Option<String>,
    /// Сталл-детект: (статус раунда, ms пинга, счётчик) — смена статуса
    /// обнуляется записью нового статуса (см. mark_stall_ping).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stall: Option<(String, u64, u32)>,
    /// Потерянные доставки (#1288): (статус раунда, счётчик подряд) —
    /// смена статуса = новый раунд; успех доставки сбрасывает.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lost: Option<(String, u32)>,
    /// Pending раунд-промпт мастер-сессии ревьювера (#1626): re-entry в
    /// ревью-стадию с живой сессией ждёт доставки (компакт + промпт).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    round_reentry: bool,
    /// Компакция дева на границе плана: (attempts, admitted); presence —
    /// открытая доставка, снимается на любом другом переходе строки.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dev_boundary: Option<(u32, bool)>,
    /// Возврат дева из паузы (#2271 срез D): счётчик отказов доставки
    /// промпта реализации без компакции; presence — открытая доставка.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dev_resume: Option<u32>,
    /// Пара классов объяснена владельцу (#1933/#2163): комментарий-причина
    /// `Direct` + укороченная глубина доставлен — на этом эпизоде второй
    /// не пишется.
    /// Снимается на любом тике, где строка вне активной стадии (в том
    /// числе после парковки): возврат строки с той же парой — новый эпизод.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    class_conflict: bool,
    /// Маркер эпизода отказа автомерж-пробы (#2382): Some(ключ эпизода) —
    /// эпизод открыт и уже опубликован; Some("") — закрыт успешной пробой;
    /// None — маркера нет (легаси-строки до введения поля).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    automerge_probe_episode: Option<String>,
    /// Гейт повторного тестирования (#2526): HEAD ветки на момент fail
    /// тестера; None — fail-состояния нет.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tester_fail_head: Option<String>,
    /// Число удержаний входа в Testing на неизменном HEAD (#2526).
    #[serde(default, skip_serializing_if = "is_zero")]
    tester_fail_holds: u32,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

/// Владелец seen-курсора (#2016): слот стадии и сессия, которой хвост
/// доставлен. Курсор без сессии не имеет смысла — смена держателя
/// возвращает слоту недочитанный хвост.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SeenEntry {
    session: String,
    id: String,
    /// Момент записи курсора — основа возрастного GC реестра.
    at_ms: u64,
}

/// Мастер-привязка роли проекта (#1634, форма роль x проект общая
/// с #1607): вечная сессия волны + модель рождения + checkout.
/// Пересоздание - перезапись записи, старая сессия не гасится.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct MasterRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checkout: Option<String>,
    /// Метка последней адмиссии компакта (ms; None - не было):
    /// коулдаун переживает рестарт сервера.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    compact_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct StateFile {
    /// «board:number» → состояние строки.
    #[serde(default)]
    rows: BTreeMap<String, RowState>,
    /// Метки дример-обработки: id сессии → watermark/вечный скип (#1306).
    #[serde(default)]
    dreamer: BTreeMap<String, DreamerMark>,
    /// «исходная → дример-сессия» — инвариант 1:1 ADR-005 (#1306).
    #[serde(default)]
    dreamer_links: BTreeMap<String, String>,
    /// «исходная → (финал шага 10 проверен, повторов без финала)» —
    /// посессионный контур проверки финала дример-рана (uwuwu#2826).
    #[serde(default)]
    dreamer_finals: BTreeMap<String, (bool, u32)>,
    /// Задачный ран дримера (#1956): seed-миграция и метки Done-циклов
    /// строк «{board}#{number}» → {pos, dreamer}.
    #[serde(default)]
    dreamer_tasks: TaskDreams,
    /// Legacy вечных маркеров (эпоха до #1306): читается со старого ключа,
    /// мигрирует при загрузке в `UpTo(now)`, в новом файле не пишется.
    #[serde(
        default,
        rename = "dreamer_done",
        skip_serializing_if = "Vec::is_empty"
    )]
    legacy_dreamer_done: Vec<String>,
    /// «board:number:slot» → ms последнего спавна (анти-шторм).
    #[serde(default)]
    spawns: BTreeMap<String, u64>,
    /// «board:number:slot» → (статус на прошлом спавне, повторов) —
    /// attention-механика.
    #[serde(default)]
    spawn_loops: BTreeMap<String, (String, u32)>,
    /// «board:number» → подряд request_changes ревью-контура без approve
    /// (#1311): персистентный счётчик, смены статуса внутри цикла не
    /// сбрасывают.
    #[serde(default)]
    review_rounds: BTreeMap<String, u32>,
    /// «board:number» → вердикт последней статусной записи (#1837):
    /// ключ значения тула («approve»/«request_changes»), читается через
    /// ReviewVerdict::parse — мусорное значение читается как None.
    #[serde(default)]
    review_verdicts: BTreeMap<String, String>,
    /// «board:number» → (статус цикла, кругов) — цикл-гвард аналитики (#1135).
    #[serde(default)]
    analys_loops: BTreeMap<String, (String, u32)>,
    /// Seed посессионного пути дримера выполнен (#2302/#2320): старые
    /// state-файлы читаются с false и сеются на первом полном тике.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    dreamer_sessions_seeded: bool,
    /// «имя крона» → машинный учёт ранов (#1480, снос журнала):
    /// last_fire — источник is_due, run — детект тишины UC-02,
    /// deferred_since — детект пропуска файра, fails — счётчик отказов
    /// (канон ADR-103 «runtime-факты — в state»).
    #[serde(default)]
    crons: BTreeMap<String, CronRowState>,
    /// Seen-курсор wake-пути: «board:number:slot» → (сессия, id коммента).
    /// Смена сессии слота сбрасывает курсор: новый держатель видит хвост,
    /// который его предшественник мог съесть как само-эхо (#2016).
    #[serde(default)]
    seen: BTreeMap<String, SeenEntry>,
    /// Реестр серверных постов: node_id → ms поста (self-эхо-фильтр #1204).
    /// Id GitHub глобально уникальны — плоский map без ключа доски.
    #[serde(default)]
    own_comments: BTreeMap<String, u64>,
    /// Идентичности авторов посессионных меток (#2789): node_id →
    /// идентичность автора (`ses_…`/`oauth:<имя>`). Добавочная карта
    /// рядом с неизменным `own_comments`: старый файл/бинарник поле
    /// игнорирует и деградирует к глобальным меткам, не к сбросу.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    own_comment_identities: BTreeMap<String, String>,
    /// Мастер-привязки волн (#1634, форма роль:проект общая с #1607).
    #[serde(default)]
    master: BTreeMap<String, MasterRow>,
    /// Вопросы агентов роли задачи (#2007): «board:number» → записи строки.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    questions: BTreeMap<String, Vec<QuestionRecord>>,
    /// Счётчики капа пары (#2007): «board:number:role» → (статус раунда,
    /// вопросов). Живут до смены статуса, GC записей не подчиняются.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    question_caps: BTreeMap<String, (String, u32)>,
    /// Нумерация вопросов строки (#2007): «board:number» → последний номер.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    question_seq: BTreeMap<String, u64>,
    /// Адресованные комменты (#2007): «board:number:comment_id» → ms.
    /// Живут, пока строка на досках, — переживают GC записей: фильтрованный
    /// хвост иначе не двигает курсор и Q&A всплывает обычным wakeup.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    addressed: BTreeMap<String, u64>,
    /// Маркеры watcher красного master (uwuwu#2492):
    /// «board:repo» → эпизод (sha, вердикт, задача).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    master_ci: BTreeMap<String, uwuwu_usecase::MasterCiMark>,
    /// Watermark поверхности MCP-тулов (#2658): «base\tdirectory» →
    /// surface_hash, для которого локация переподключена эффективным
    /// переходом. Старые state без поля читаются пустой картой.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    mcp_surface: BTreeMap<String, String>,
    /// Реестр мёртвых локаций поверхности MCP (#2684):
    /// «base\tdirectory» → "1"; ключ поверхности не содержит —
    /// переживает смену поверхности навсегда. Старые state без
    /// поля читаются пустой картой.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    mcp_surface_dead: BTreeMap<String, String>,
    /// Dirty-флаг отметок реестра (не персистится): flush_dead
    /// пишет один save_now в конце boot-pass, не на каждую отметку.
    #[serde(skip)]
    mcp_dead_dirty: bool,
}

/// Машинный учёт крона на носителе (срез #1480): SERDE-форма CronRow
/// (usecase::ports); трек без сессии = краш между записью и спавном.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CronRowState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_fire_ms: Option<u64>,
    /// Якорь первой встречи (#1517): None не файрит — крон без факта
    /// ждёт ближайшей плановой минуты. serde default — старые state
    /// (без поля) читаются.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    anchor_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    deferred_since_ms: Option<u64>,
    /// Jst-индекс плановой минуты отложенного файра (#2828): вытеснение
    /// следующей минутой = потерянный файр. serde default — старые
    /// state читаются.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    deferred_minute: Option<u64>,
    /// Держатель эпизода отложения (#2828): причина вытеснения в записи
    /// потери переживает освобождение капа к тику обнаружения.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    deferred_cause: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    run: Option<CronRunState>,
    #[serde(default)]
    fails: u32,
    /// Время/причина последнего отказа (#2828): видимая запись для
    /// `cron_list`; serde default — старые state читаются.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_fail_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_fail_reason: Option<String>,
    /// Последняя потерянная плановая минута (#2828): отдельный слот от
    /// периодических причин — пороговый детект его не затирает.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_miss_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_miss_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CronRunState {
    session: String,
    fired_ms: u64,
}

impl From<&CronRow> for CronRowState {
    fn from(row: &CronRow) -> Self {
        Self {
            last_fire_ms: row.last_fire_ms,
            anchor_ms: row.anchor_ms,
            deferred_since_ms: row.deferred_since_ms,
            deferred_minute: row.deferred_minute,
            deferred_cause: row.deferred_cause.clone(),
            run: row.run.as_ref().map(|r| CronRunState {
                session: r.session.clone(),
                fired_ms: r.fired_ms,
            }),
            fails: row.fails,
            last_fail_ms: row.last_fail_ms,
            last_fail_reason: row.last_fail_reason.clone(),
            last_miss_ms: row.last_miss_ms,
            last_miss_reason: row.last_miss_reason.clone(),
        }
    }
}

impl From<CronRowState> for CronRow {
    fn from(s: CronRowState) -> Self {
        CronRow {
            last_fire_ms: s.last_fire_ms,
            anchor_ms: s.anchor_ms,
            deferred_since_ms: s.deferred_since_ms,
            deferred_minute: s.deferred_minute,
            deferred_cause: s.deferred_cause,
            run: s.run.map(|r| CronRunTrack {
                session: r.session,
                fired_ms: r.fired_ms,
            }),
            fails: s.fails,
            last_fail_ms: s.last_fail_ms,
            last_fail_reason: s.last_fail_reason,
            last_miss_ms: s.last_miss_ms,
            last_miss_reason: s.last_miss_reason,
        }
    }
}

/// Носитель персиста состояния (#2347): JSON-файл (memory-стенды) или
/// PostgreSQL server_state (прод). Порты и in-memory StateFile общие.
pub(crate) enum StateBackend {
    Json,
    Pg(crate::state_pg::PgHandle),
}

pub struct StateStore {
    pub(crate) path: PathBuf,
    pub(crate) state: std::sync::Mutex<StateFile>,
    /// Сериализация записи файла: конкурентные save сайдкаров писали общий tmp с truncate — интерливинг двух
    /// записей портил state.json, следующий старт брал тихий сброс
    /// (класс масс-догона кронов, #1517).
    pub(crate) save_lock: std::sync::Mutex<()>,
    /// Штамп времени возрастного GC реестра серверных постов.
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) backend: StateBackend,
    /// PG-режим: реестр серверных постов кэшем в памяти (секция
    /// own_comments в server_state не живёт — бут наполняет из
    /// task_comments по actor_kind, mark дополняет вживую, #2347).
    pub(crate) pg_own: std::sync::Mutex<std::collections::HashMap<String, Option<String>>>,
    /// PG-режим: последний персистнутый снимок секций (дифф записи).
    pub(crate) pg_persisted: std::sync::Mutex<Option<crate::state_pg::PgSnapshot>>,
}

/// Парсинг state.json с прежней громкой семантикой (#1517): нет файла —
/// None тихо; нечитаем/не парсится — error-лог плюс улика rename'ом и
/// None. Общий путь файлового старта и boot-миграции в PG (#2347).
pub(crate) fn parse_state_file(path: &std::path::Path, clock: &dyn Clock) -> Option<StateFile> {
    // Чтение в bytes: невалидный UTF-8 доходит до парсера и ловится
    // как коррупция (громко + улика), а не тихим InvalidData чтения.
    let mut state: StateFile = match std::fs::read(path) {
        // Файла нет — первый старт: тихо.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        // Иная ошибка чтения (права, сбой тома) — громко: тихий сброс
        // учёта кронов невидим оператору (#1517). Улика — попыткой
        // rename: ему нужны права на каталог, не на чтение файла.
        Err(e) => {
            tracing::error!(
                event = "state.load_unreadable",
                path = %path.display(),
                error = %e,
                "state.json не читается — старт с пустым state, улика сохраняется rename'ом (сброс учёта кронов: окна тишины UC-02 обнулены, файры возобновятся с ближайших плановых минут)"
            );
            preserve_corrupt_state(path, clock.now_ms());
            return None;
        }
        Ok(raw) => match serde_json::from_slice(&raw) {
            Ok(state) => state,
            // Битый файл — громко: класс инцидента #1517 (тихий сброс
            // раньше давал масс-догон, ныне — якоря и тишину до
            // плановых минут; оператору важно знать о сбросе учёта).
            // Улика сохраняется рядом (одна последняя), старт
            // продолжается.
            Err(e) => {
                tracing::error!(
                    event = "state.load_corrupt",
                    path = %path.display(),
                    error = %e,
                    "state.json не парсится — старт с пустым state, битый файл сохранён рядом (сброс учёта кронов: окна тишины UC-02 обнулены, файры возобновятся с ближайших плановых минут)"
                );
                preserve_corrupt_state(path, clock.now_ms());
                return None;
            }
        },
    };
    // Миграция legacy вечных маркеров (#1306): все когорты — включая
    // бывшие бот-сессии (механика ботов снесена #2318, реестра больше
    // нет) — помечаются UpTo(момент загрузки): revival'ы после деплоя
    // дообрабатываются, старые сессии молчат (шторм исключён).
    if !state.legacy_dreamer_done.is_empty() {
        let boot = clock.now_ms();
        for id in state.legacy_dreamer_done.drain(..) {
            state.dreamer.entry(id).or_insert(DreamerMark::UpTo(boot));
        }
    }
    Some(state)
}

impl StateStore {
    pub fn load(path: PathBuf, clock: Arc<dyn Clock>) -> Self {
        let state = parse_state_file(&path, clock.as_ref()).unwrap_or_default();
        Self {
            path,
            state: std::sync::Mutex::new(state),
            save_lock: std::sync::Mutex::default(),
            clock,
            backend: StateBackend::Json,
            pg_own: std::sync::Mutex::default(),
            pg_persisted: std::sync::Mutex::new(None),
        }
    }

    fn key(board: &str, number: u64) -> String {
        format!("{board}:{number}")
    }

    /// Атомарная запись файла (единая точка: оба трейта — делегаты).
    /// save_lock захватывается до снапшота: сериализация и запись под
    /// одним замком — порядок файлов = порядок вызовов save (иначе
    /// писатель со старым снапшотом, захватив лок позже, перезаписал бы
    /// более свежий файл).
    fn save_now(&self) -> UsecaseResult<()> {
        let _writer = self.save_lock.lock().expect("save lock");
        self.gc_locked();
        match &self.backend {
            StateBackend::Json => self.write_file_now(),
            StateBackend::Pg(_) => self.save_pg_now(),
        }
    }

    /// Кап- и возрастной GC памяти состояния перед персистом (общий у обоих бэкендов).
    fn gc_locked(&self) {
        {
            let mut guard = self.state.lock().expect("state lock");
            if guard.spawns.len() > uwuwu_usecase::runtime_values::state_cap() {
                let keys: Vec<String> = guard.spawns.keys().cloned().collect();
                let cut = guard.spawns.len() - uwuwu_usecase::runtime_values::state_cap();
                for k in keys.into_iter().take(cut) {
                    guard.spawns.remove(&k);
                }
            }
            if guard.spawn_loops.len() > uwuwu_usecase::runtime_values::state_cap() {
                let keys: Vec<String> = guard.spawn_loops.keys().cloned().collect();
                let cut = guard.spawn_loops.len() - uwuwu_usecase::runtime_values::state_cap();
                for k in keys.into_iter().take(cut) {
                    guard.spawn_loops.remove(&k);
                }
            }
            if guard.review_rounds.len() > uwuwu_usecase::runtime_values::state_cap() {
                let keys: Vec<String> = guard.review_rounds.keys().cloned().collect();
                let cut = guard.review_rounds.len() - uwuwu_usecase::runtime_values::state_cap();
                for k in keys.into_iter().take(cut) {
                    guard.review_rounds.remove(&k);
                }
            }
            if guard.review_verdicts.len() > uwuwu_usecase::runtime_values::state_cap() {
                let keys: Vec<String> = guard.review_verdicts.keys().cloned().collect();
                let cut = guard.review_verdicts.len() - uwuwu_usecase::runtime_values::state_cap();
                for k in keys.into_iter().take(cut) {
                    guard.review_verdicts.remove(&k);
                }
            }
            // Возрастной GC реестров постов и курсоров: горизонт — [api] post_retention_days.
            let week_ago = self.clock.now_ms().saturating_sub(7 * 24 * 60 * 60 * 1000);
            guard.seen.retain(|_, entry| entry.at_ms >= week_ago);
            if guard.seen.len() > uwuwu_usecase::runtime_values::state_cap() {
                // Вытесняем самые старые записи, а не первые по ключу:
                // иначе живая строка теряет курсор по алфавиту ключа.
                let mut oldest: Vec<(String, u64)> = guard
                    .seen
                    .iter()
                    .map(|(key, entry)| (key.clone(), entry.at_ms))
                    .collect();
                oldest.sort_by_key(|(_, at)| *at);
                for (key, _) in oldest
                    .into_iter()
                    .take(guard.seen.len() - uwuwu_usecase::runtime_values::state_cap())
                {
                    guard.seen.remove(&key);
                }
            }
            // legacy-ключи триажа (эпоха до #1135) — вечный мёртвый груз
            guard.spawns.retain(|k, _| !k.ends_with(":triage"));
            // Реестр серверных постов (#1204): записи старше [api] post_retention_days мертвы
            // (журнал комментов задачи держит последнюю сотню) — возрастной
            // GC; кап — страховка от аномального роста.
            let week_ago = self.clock.now_ms().saturating_sub(
                uwuwu_usecase::runtime_values::post_retention_days() * 24 * 60 * 60 * 1000,
            );
            guard.own_comments.retain(|_, posted| *posted >= week_ago);
            // #2789: идентичности живут ровно вместе с метками.
            let orphaned_identities: Vec<String> = guard
                .own_comment_identities
                .keys()
                .filter(|id| !guard.own_comments.contains_key(*id))
                .cloned()
                .collect();
            for id in orphaned_identities {
                guard.own_comment_identities.remove(&id);
            }
            if guard.own_comments.len() > uwuwu_usecase::runtime_values::state_cap() {
                let keys: Vec<String> = guard.own_comments.keys().cloned().collect();
                let cut = guard.own_comments.len() - uwuwu_usecase::runtime_values::state_cap();
                for k in keys.into_iter().take(cut) {
                    guard.own_comments.remove(&k);
                    guard.own_comment_identities.remove(&k);
                }
            }
        }
    }

    /// Атомарная запись state.json (только файловый бэкенд; save_lock держит вызывающий).
    fn write_file_now(&self) -> UsecaseResult<()> {
        let raw = {
            let guard = self.state.lock().expect("state lock");
            serde_json::to_vec_pretty(&*guard)
        };
        let raw = raw.map_err(|e| UsecaseError::State(format!("сериализация: {e}")))?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| UsecaseError::State(format!("mkdir {}: {e}", dir.display())))?;
        }
        // fsync tmp перед rename + fsync каталога после: без сброса
        // каталога rename может не дожить до диска при падении хоста
        // (процессный рестарт безопасен — содержимое tmp уже на диске).
        // Битый state на следующем старте — тихий сброс учёта кронов
        // (класс масс-догона, #1517).
        let tmp = self.path.with_extension("tmp");
        let mut file = std::fs::File::create(&tmp)
            .map_err(|e| UsecaseError::State(format!("create {}: {e}", tmp.display())))?;
        file.write_all(&raw)
            .map_err(|e| UsecaseError::State(format!("write {}: {e}", tmp.display())))?;
        file.sync_all()
            .map_err(|e| UsecaseError::State(format!("sync {}: {e}", tmp.display())))?;
        std::fs::rename(&tmp, &self.path)
            .map_err(|e| UsecaseError::State(format!("rename {}: {e}", self.path.display())))?;
        if let Some(dir) = self.path.parent() {
            if let Ok(d) = std::fs::File::open(dir) {
                let _ = d.sync_all();
            }
        }
        Ok(())
    }
}

impl StateFile {
    /// Число записей реестра серверных постов (диагностика boot-миграции).
    pub(crate) fn own_comments_len(&self) -> usize {
        self.own_comments.len()
    }

    /// Снимок секций для server_state (#2347): (section, [(key, json)]),
    /// json нормализован через Value (порядок ключей стабилен для диффа).
    /// own_comments и legacy_dreamer_done не едут: реестр постов — кэш из
    /// task_comments, legacy разобран в dreamer ещё при парсинге файла.
    pub(crate) fn sections_snapshot(&self) -> Result<crate::state_pg::PgSnapshot, String> {
        fn enc<T: serde::Serialize>(v: &T) -> Result<String, String> {
            let value = serde_json::to_value(v).map_err(|e| e.to_string())?;
            serde_json::to_string(&value).map_err(|e| e.to_string())
        }
        fn enc_map<T: serde::Serialize>(
            section: &str,
            map: &BTreeMap<String, T>,
            out: &mut crate::state_pg::PgSnapshot,
        ) -> Result<(), String> {
            let mut rows = Vec::new();
            for (k, v) in map {
                rows.push((k.clone(), enc(v)?));
            }
            out.push((section.to_string(), rows));
            Ok(())
        }
        let mut out: crate::state_pg::PgSnapshot = Vec::new();
        enc_map("rows", &self.rows, &mut out)?;
        enc_map("dreamer", &self.dreamer, &mut out)?;
        enc_map("dreamer_links", &self.dreamer_links, &mut out)?;
        enc_map("dreamer_finals", &self.dreamer_finals, &mut out)?;
        out.push((
            "dreamer_tasks".to_string(),
            vec![(String::new(), enc(&self.dreamer_tasks)?)],
        ));
        enc_map("spawns", &self.spawns, &mut out)?;
        enc_map("spawn_loops", &self.spawn_loops, &mut out)?;
        enc_map("review_rounds", &self.review_rounds, &mut out)?;
        enc_map("review_verdicts", &self.review_verdicts, &mut out)?;
        enc_map("analys_loops", &self.analys_loops, &mut out)?;
        enc_map("crons", &self.crons, &mut out)?;
        enc_map("seen", &self.seen, &mut out)?;
        enc_map("master", &self.master, &mut out)?;
        enc_map("questions", &self.questions, &mut out)?;
        enc_map("question_caps", &self.question_caps, &mut out)?;
        enc_map("question_seq", &self.question_seq, &mut out)?;
        enc_map("addressed", &self.addressed, &mut out)?;
        enc_map("mcp_surface", &self.mcp_surface, &mut out)?;
        enc_map("mcp_surface_dead", &self.mcp_surface_dead, &mut out)?;
        if self.dreamer_sessions_seeded {
            out.push((
                "dreamer_sessions_seeded".to_string(),
                vec![(String::new(), "true".to_string())],
            ));
        }
        Ok(out)
    }

    /// Восстановление StateFile из строк server_state. Битые строки и
    /// неизвестные секции — warn и пропуск (старт продолжается).
    pub(crate) fn from_sections(sections: &crate::state_pg::PgSnapshot) -> StateFile {
        fn dec_map<T: serde::de::DeserializeOwned>(
            section: &str,
            rows: &[(String, String)],
        ) -> BTreeMap<String, T> {
            let mut m = BTreeMap::new();
            for (k, json) in rows {
                match serde_json::from_str(json) {
                    Ok(v) => {
                        m.insert(k.clone(), v);
                    }
                    Err(e) => tracing::warn!(
                        event = "state_pg.row_bad",
                        section,
                        key = %k,
                        error = %e,
                        "server_state: строка секции не парсится — пропущена"
                    ),
                }
            }
            m
        }
        let mut state = StateFile::default();
        for (section, rows) in sections {
            match section.as_str() {
                "rows" => state.rows = dec_map(section, rows),
                "dreamer" => state.dreamer = dec_map(section, rows),
                "dreamer_links" => state.dreamer_links = dec_map(section, rows),
                "dreamer_finals" => state.dreamer_finals = dec_map(section, rows),
                "dreamer_tasks" => {
                    if let Some((_, json)) = rows.first() {
                        match serde_json::from_str(json) {
                            Ok(v) => state.dreamer_tasks = v,
                            Err(e) => tracing::warn!(
                                event = "state_pg.row_bad",
                                section,
                                error = %e,
                                "server_state: dreamer_tasks не парсится — пропущена"
                            ),
                        }
                    }
                }
                "spawns" => state.spawns = dec_map(section, rows),
                "spawn_loops" => state.spawn_loops = dec_map(section, rows),
                "review_rounds" => state.review_rounds = dec_map(section, rows),
                "review_verdicts" => state.review_verdicts = dec_map(section, rows),
                "analys_loops" => state.analys_loops = dec_map(section, rows),
                "crons" => state.crons = dec_map(section, rows),
                "seen" => state.seen = dec_map(section, rows),
                "master" => state.master = dec_map(section, rows),
                "questions" => state.questions = dec_map(section, rows),
                "question_caps" => state.question_caps = dec_map(section, rows),
                "question_seq" => state.question_seq = dec_map(section, rows),
                "addressed" => state.addressed = dec_map(section, rows),
                "mcp_surface" => state.mcp_surface = dec_map(section, rows),
                "mcp_surface_dead" => state.mcp_surface_dead = dec_map(section, rows),
                "dreamer_sessions_seeded" => {
                    state.dreamer_sessions_seeded = rows.iter().any(|(_, j)| j == "true");
                }
                other => tracing::warn!(
                    event = "state_pg.section_unknown",
                    section = %other,
                    "server_state: неизвестная секция — пропущена"
                ),
            }
        }
        state
    }
}

fn mcp_surface_key(base: &str, directory: &str) -> String {
    format!("{base}\t{directory}")
}

/// Watermark поверхности MCP-тулов (#2658): запись — в StateFile и
/// немедленный персист (save_now): потеря watermark при краше между
/// тиками стоила бы повторного connect на следующем boot/спавне —
/// дёшево, но событие обязано быть переживающим рестарт фактом.
impl McpSurfaceStore for StateStore {
    fn mcp_surface_get(&self, base: &str, directory: &str) -> Option<String> {
        let key = mcp_surface_key(base, directory);
        self.state
            .lock()
            .expect("state lock")
            .mcp_surface
            .get(&key)
            .cloned()
    }

    fn mcp_surface_set(&self, base: &str, directory: &str, surface_hash: &str) {
        let key = mcp_surface_key(base, directory);
        {
            let mut guard = self.state.lock().expect("state lock");
            if guard.mcp_surface.get(&key).map(String::as_str) == Some(surface_hash) {
                return;
            }
            guard.mcp_surface.insert(key, surface_hash.to_string());
        }
        if let Err(e) = self.save_now() {
            tracing::warn!(
                event = "mcp_surface.save_failed",
                base,
                directory,
                error = %e,
                "watermark поверхности не персистился — повторный переход при случае"
            );
        }
    }

    /// Реестр мёртвых (#2684): отметка ленивая (без save_now на
    /// каждую) — персист собирает flush_dead в конце boot-pass.
    fn mcp_surface_dead_marked(&self, base: &str, directory: &str) -> bool {
        let key = mcp_surface_key(base, directory);
        self.state
            .lock()
            .expect("state lock")
            .mcp_surface_dead
            .contains_key(&key)
    }

    fn mcp_surface_dead_mark(&self, base: &str, directory: &str) {
        let key = mcp_surface_key(base, directory);
        let mut guard = self.state.lock().expect("state lock");
        guard.mcp_surface_dead.insert(key, "1".to_string());
        guard.mcp_dead_dirty = true;
    }

    fn mcp_surface_dead_clear(&self, base: &str, directory: &str) {
        let key = mcp_surface_key(base, directory);
        let mut guard = self.state.lock().expect("state lock");
        if guard.mcp_surface_dead.remove(&key).is_some() {
            guard.mcp_dead_dirty = true;
        }
    }

    fn mcp_surface_dead_proven(&self, base: &str) -> bool {
        // Префикс с разделителем: более короткий адрес чужой базы
        // ключи не накрывает (#2684).
        let prefix = format!("{base}\t");
        self.state
            .lock()
            .expect("state lock")
            .mcp_surface
            .keys()
            .any(|k| k.starts_with(&prefix))
    }

    fn mcp_surface_flush_dead(&self) {
        let dirty = {
            let mut guard = self.state.lock().expect("state lock");
            std::mem::take(&mut guard.mcp_dead_dirty)
        };
        if !dirty {
            return;
        }
        if let Err(e) = self.save_now() {
            self.state.lock().expect("state lock").mcp_dead_dirty = true;
            tracing::warn!(
                event = "mcp_surface.dead_save_failed",
                error = %e,
                "отметки реестра мёртвых не персистились — повтор на следующем boot"
            );
        }
    }
}

/// Улика битого state: переименовать в `<имя>.corrupt-<unix сек>`,
/// предыдущие копии снести (удержание одной последней). Отказ сохранения
/// — warn, старт продолжается (громкий error уже отдан).
fn preserve_corrupt_state(path: &std::path::Path, now_ms: u64) {
    let base = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("state.json")
        .to_string();
    let prefix = format!("{base}.corrupt-");
    let backup = path.with_file_name(format!("{prefix}{}", now_ms / 1000));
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
        tracing::warn!(
            event = "state.corrupt_preserve_failed",
            error = %e,
            "Битый state.json не сохранён как улика (старт продолжен)"
        );
    }
}

impl TickStateStore for StateStore {
    fn last_seen_status(&self, board: &str, number: u64) -> Option<Status> {
        let guard = self.state.lock().expect("state lock");
        guard
            .rows
            .get(&Self::key(board, number))
            .and_then(|r| r.last_status.as_deref())
            .map(naming::parse_status)
    }

    fn set_last_seen_status(&self, board: &str, number: u64, status: Status) {
        let mut guard = self.state.lock().expect("state lock");
        let name = naming::status_name(status).to_string();
        guard
            .rows
            .entry(Self::key(board, number))
            .or_default()
            .last_status = Some(name);
    }

    fn stall_ping(&self, board: &str, number: u64) -> Option<(uwuwu_domain::Status, u64, u32)> {
        let guard = self.state.lock().expect("state lock");
        guard
            .rows
            .get(&Self::key(board, number))
            .and_then(|r| r.stall.as_ref())
            .map(|(st, ms, c)| (naming::parse_status(st), *ms, *c))
    }

    fn mark_stall_ping(&self, board: &str, number: u64, status: uwuwu_domain::Status, at_ms: u64) {
        let mut guard = self.state.lock().expect("state lock");
        let row = guard.rows.entry(Self::key(board, number)).or_default();
        // счётчик растёт внутри раунда (одинаковый статус); смена статуса = 1
        let count = match &row.stall {
            Some((st, _, c)) if naming::parse_status(st) == status => *c + 1,
            _ => 1,
        };
        row.stall = Some((naming::status_name(status).to_string(), at_ms, count));
    }

    fn clear_stall(&self, board: &str, number: u64) {
        let mut guard = self.state.lock().expect("state lock");
        if let Some(row) = guard.rows.get_mut(&Self::key(board, number)) {
            row.stall = None;
        }
    }

    fn lost_session(&self, board: &str, number: u64) -> Option<(Status, u32)> {
        let guard = self.state.lock().expect("state lock");
        guard
            .rows
            .get(&Self::key(board, number))
            .and_then(|r| r.lost.as_ref())
            .map(|(st, c)| (naming::parse_status(st), *c))
    }

    fn mark_lost_session(&self, board: &str, number: u64, status: Status) {
        let mut guard = self.state.lock().expect("state lock");
        let row = guard.rows.entry(Self::key(board, number)).or_default();
        // счётчик растёт внутри раунда (одинаковый статус); смена статуса = 1
        let count = match &row.lost {
            Some((st, c)) if naming::parse_status(st) == status => *c + 1,
            _ => 1,
        };
        row.lost = Some((naming::status_name(status).to_string(), count));
    }

    fn clear_lost_session(&self, board: &str, number: u64) {
        let mut guard = self.state.lock().expect("state lock");
        if let Some(row) = guard.rows.get_mut(&Self::key(board, number)) {
            row.lost = None;
        }
    }

    fn class_conflict_explained(&self, board: &str, number: u64) -> bool {
        self.state
            .lock()
            .expect("state lock")
            .rows
            .get(&Self::key(board, number))
            .is_some_and(|row| row.class_conflict)
    }

    fn set_class_conflict_explained(&self, board: &str, number: u64, explained: bool) {
        let mut guard = self.state.lock().expect("state lock");
        if explained {
            guard
                .rows
                .entry(Self::key(board, number))
                .or_default()
                .class_conflict = true;
        } else if let Some(row) = guard.rows.get_mut(&Self::key(board, number)) {
            row.class_conflict = false;
        }
    }

    fn master_ci_mark(&self, board: &str, repo: &str) -> Option<uwuwu_usecase::MasterCiMark> {
        self.state
            .lock()
            .expect("state lock")
            .master_ci
            .get(&format!("{board}:{repo}"))
            .cloned()
    }

    fn set_master_ci_mark(
        &self,
        board: &str,
        repo: &str,
        mark: Option<uwuwu_usecase::MasterCiMark>,
    ) {
        let mut guard = self.state.lock().expect("state lock");
        let key = format!("{board}:{repo}");
        match mark {
            Some(m) => {
                guard.master_ci.insert(key, m);
            }
            None => {
                guard.master_ci.remove(&key);
            }
        }
    }

    fn tester_fail_state(&self, board: &str, number: u64) -> Option<(String, u32)> {
        self.state
            .lock()
            .expect("state lock")
            .rows
            .get(&Self::key(board, number))
            .and_then(|row| {
                row.tester_fail_head
                    .clone()
                    .map(|head| (head, row.tester_fail_holds))
            })
    }

    fn set_tester_fail_state(&self, board: &str, number: u64, value: Option<(String, u32)>) {
        let mut guard = self.state.lock().expect("state lock");
        match value {
            Some((head, holds)) => {
                let row = guard.rows.entry(Self::key(board, number)).or_default();
                row.tester_fail_head = Some(head);
                row.tester_fail_holds = holds;
            }
            None => {
                if let Some(row) = guard.rows.get_mut(&Self::key(board, number)) {
                    row.tester_fail_head = None;
                    row.tester_fail_holds = 0;
                }
            }
        }
    }

    fn automerge_probe_episode(&self, board: &str, number: u64) -> Option<String> {
        self.state
            .lock()
            .expect("state lock")
            .rows
            .get(&Self::key(board, number))
            .and_then(|row| row.automerge_probe_episode.clone())
    }

    fn set_automerge_probe_episode(&self, board: &str, number: u64, value: Option<String>) {
        let mut guard = self.state.lock().expect("state lock");
        match value {
            Some(v) => {
                guard
                    .rows
                    .entry(Self::key(board, number))
                    .or_default()
                    .automerge_probe_episode = Some(v);
            }
            None => {
                if let Some(row) = guard.rows.get_mut(&Self::key(board, number)) {
                    row.automerge_probe_episode = None;
                }
            }
        }
    }

    fn last_comment_id_for(
        &self,
        board: &str,
        number: u64,
        slot: Slot,
        session: &str,
    ) -> Option<String> {
        let guard = self.state.lock().expect("state lock");
        let key = format!("{board}:{number}:{}", naming::slot_key(slot));
        match guard.seen.get(&key) {
            // Курсор другого держателя не действует на этого: вердикт,
            // сдвинувший seen автора, остаётся в хвосте следующей стадии.
            Some(entry) => (entry.session == session).then(|| entry.id.clone()),
            // Row-wide курсор из старого state НЕ читаем: он мог указывать
            // на вердикт, адресованный следующему держателю. Пустой хвост
            // тогда не самоизлечивался. Цена — один повтор последнего
            // коммента на выкате, доставка at-least-once.
            None => None,
        }
    }

    fn set_last_comment_id_for(
        &self,
        board: &str,
        number: u64,
        slot: Slot,
        session: &str,
        id: &str,
    ) {
        let mut guard = self.state.lock().expect("state lock");
        guard.seen.insert(
            format!("{board}:{number}:{}", naming::slot_key(slot)),
            SeenEntry {
                session: session.to_string(),
                id: id.to_string(),
                at_ms: self.clock.now_ms(),
            },
        );
        // Legacy-поле НЕ трогаем: иначе слот без своей записи унаследует
        // курсор автора и хвост вердикта снова пропадёт.
    }

    fn mark_status_entry(&self, board: &str, number: u64, at_ms: u64) {
        self.state
            .lock()
            .expect("state lock")
            .rows
            .entry(Self::key(board, number))
            .or_default()
            .status_entry_ms = Some(at_ms);
    }

    fn status_entry_ms(&self, board: &str, number: u64) -> Option<u64> {
        self.state
            .lock()
            .expect("state lock")
            .rows
            .get(&Self::key(board, number))
            .and_then(|r| r.status_entry_ms)
    }

    fn dreamer_mark(&self, session: &str) -> Option<DreamerMark> {
        self.state
            .lock()
            .expect("state lock")
            .dreamer
            .get(session)
            .copied()
    }

    fn mark_dreamer(&self, session: &str, mark: DreamerMark) {
        self.state
            .lock()
            .expect("state lock")
            .dreamer
            .insert(session.to_string(), mark);
    }

    fn dreamer_session(&self, source: &str) -> Option<String> {
        self.state
            .lock()
            .expect("state lock")
            .dreamer_links
            .get(source)
            .cloned()
    }

    fn link_dreamer_session(&self, source: &str, dreamer: &str) {
        self.state
            .lock()
            .expect("state lock")
            .dreamer_links
            .insert(source.to_string(), dreamer.to_string());
    }

    fn dreamer_final(&self, source: &str) -> (bool, u32) {
        self.state
            .lock()
            .expect("state lock")
            .dreamer_finals
            .get(source)
            .copied()
            .unwrap_or((true, 0))
    }

    fn set_dreamer_final(&self, source: &str, checked: bool, retries: u32) {
        self.state
            .lock()
            .expect("state lock")
            .dreamer_finals
            .insert(source.to_string(), (checked, retries));
    }

    fn prune_dreamer(&self, live: &std::collections::HashSet<String>, now_ms: u64) {
        let mut guard = self.state.lock().expect("state lock");
        guard.dreamer.retain(|id, mark| {
            live.contains(id)
                || match mark {
                    // Предмет вечного скипа умер — удерживать нечего (#2320).
                    DreamerMark::Forever => false,
                    DreamerMark::UpTo(pos) => now_ms.saturating_sub(*pos) < TASK_DREAM_RETENTION_MS,
                }
        });
        // Линк сносится вместе с меткой источника.
        let kept_marks: std::collections::HashSet<String> = guard.dreamer.keys().cloned().collect();
        guard
            .dreamer_links
            .retain(|source, _| live.contains(source) || kept_marks.contains(source));
        guard
            .dreamer_finals
            .retain(|source, _| live.contains(source) || kept_marks.contains(source));
    }

    fn dreamer_sessions_seeded(&self) -> bool {
        self.state
            .lock()
            .expect("state lock")
            .dreamer_sessions_seeded
    }

    fn mark_dreamer_sessions_seeded(&self) {
        self.state
            .lock()
            .expect("state lock")
            .dreamer_sessions_seeded = true;
    }

    fn last_spawn_ms(&self, board: &str, number: u64, slot: Slot) -> Option<u64> {
        let key = format!("{board}:{number}:{}", naming::slot_key(slot));
        self.state
            .lock()
            .expect("state lock")
            .spawns
            .get(&key)
            .copied()
    }

    fn clear_spawn_ms(&self, board: &str, number: u64, slot: Slot) {
        self.state
            .lock()
            .expect("state lock")
            .spawns
            .remove(&format!("{board}:{number}:{}", naming::slot_key(slot)));
    }

    fn mark_spawn(&self, board: &str, number: u64, slot: Slot, at_ms: u64) {
        self.state.lock().expect("state lock").spawns.insert(
            format!("{board}:{number}:{}", naming::slot_key(slot)),
            at_ms,
        );
    }

    fn round_reentry_pending(&self, board: &str, number: u64) -> bool {
        self.state
            .lock()
            .expect("state lock")
            .rows
            .get(&Self::key(board, number))
            .map(|r| r.round_reentry)
            .unwrap_or(false)
    }

    fn set_round_reentry_pending(&self, board: &str, number: u64) {
        self.state
            .lock()
            .expect("state lock")
            .rows
            .entry(Self::key(board, number))
            .or_default()
            .round_reentry = true;
    }

    fn clear_round_reentry_pending(&self, board: &str, number: u64) {
        let mut guard = self.state.lock().expect("state lock");
        if let Some(row) = guard.rows.get_mut(&Self::key(board, number)) {
            row.round_reentry = false;
        }
    }

    fn dev_boundary(&self, board: &str, number: u64) -> Option<(u32, bool)> {
        self.state
            .lock()
            .expect("state lock")
            .rows
            .get(&Self::key(board, number))
            .and_then(|r| r.dev_boundary)
    }

    fn set_dev_boundary(&self, board: &str, number: u64, value: Option<(u32, bool)>) {
        self.state
            .lock()
            .expect("state lock")
            .rows
            .entry(Self::key(board, number))
            .or_default()
            .dev_boundary = value;
    }

    fn dev_resume(&self, board: &str, number: u64) -> Option<u32> {
        self.state
            .lock()
            .expect("state lock")
            .rows
            .get(&Self::key(board, number))
            .and_then(|r| r.dev_resume)
    }

    fn set_dev_resume(&self, board: &str, number: u64, value: Option<u32>) {
        self.state
            .lock()
            .expect("state lock")
            .rows
            .entry(Self::key(board, number))
            .or_default()
            .dev_resume = value;
    }

    fn last_analys_ms(&self, board: &str, number: u64) -> Option<u64> {
        self.state
            .lock()
            .expect("state lock")
            .spawns
            .get(&format!("{board}:{number}:analys"))
            .copied()
    }

    fn mark_analys_spawn(&self, board: &str, number: u64, at_ms: u64) {
        self.state
            .lock()
            .expect("state lock")
            .spawns
            .insert(format!("{board}:{number}:analys"), at_ms);
    }

    fn last_analys_review_ms(&self, board: &str, number: u64) -> Option<u64> {
        self.state
            .lock()
            .expect("state lock")
            .spawns
            .get(&format!("{board}:{number}:analys-review"))
            .copied()
    }

    fn mark_analys_review_spawn(&self, board: &str, number: u64, at_ms: u64) {
        self.state
            .lock()
            .expect("state lock")
            .spawns
            .insert(format!("{board}:{number}:analys-review"), at_ms);
    }

    fn analys_loop(&self, board: &str, number: u64) -> Option<(Status, u32)> {
        self.state
            .lock()
            .expect("state lock")
            .analys_loops
            .get(&Self::key(board, number))
            .map(|(s, r)| (naming::parse_status(s), *r))
    }

    fn set_analys_loop(&self, board: &str, number: u64, status: Status, rounds: u32) {
        self.state.lock().expect("state lock").analys_loops.insert(
            Self::key(board, number),
            (naming::status_name(status).to_string(), rounds),
        );
    }

    fn clear_analys_loop(&self, board: &str, number: u64) {
        self.state
            .lock()
            .expect("state lock")
            .analys_loops
            .remove(&Self::key(board, number));
    }

    fn analys_review_loop(&self, board: &str, number: u64) -> Option<(Status, u32)> {
        self.state
            .lock()
            .expect("state lock")
            .spawn_loops
            .get(&format!("{board}:{number}:analys-review-loop"))
            .map(|(s, r)| (naming::parse_status(s), *r))
    }

    fn set_analys_review_loop(&self, board: &str, number: u64, status: Status, repeats: u32) {
        self.state.lock().expect("state lock").spawn_loops.insert(
            format!("{board}:{number}:analys-review-loop"),
            (naming::status_name(status).to_string(), repeats),
        );
    }

    fn clear_analys_review_loop(&self, board: &str, number: u64) {
        self.state
            .lock()
            .expect("state lock")
            .spawn_loops
            .remove(&format!("{board}:{number}:analys-review-loop"));
    }

    fn prune_analys_guards(&self, live: &std::collections::HashSet<String>) {
        let mut guard = self.state.lock().expect("state lock");
        guard.analys_loops.retain(|k, _| live.contains(k));
        let suffix = ":analys-review-loop";
        let dead: Vec<String> = guard
            .spawn_loops
            .keys()
            .filter(|k| k.ends_with(suffix))
            .filter(|k| !live.contains(k.strip_suffix(suffix).expect("суффикс проверен")))
            .cloned()
            .collect();
        for k in dead {
            guard.spawn_loops.remove(&k);
        }
    }

    fn spawn_loop(&self, board: &str, number: u64, slot: Slot) -> Option<(Status, u32)> {
        self.state
            .lock()
            .expect("state lock")
            .spawn_loops
            .get(&format!("{board}:{number}:{}", naming::slot_key(slot)))
            .map(|(s, r)| (naming::parse_status(s), *r))
    }

    fn set_spawn_loop(&self, board: &str, number: u64, slot: Slot, status: Status, repeats: u32) {
        self.state.lock().expect("state lock").spawn_loops.insert(
            format!("{board}:{number}:{}", naming::slot_key(slot)),
            (naming::status_name(status).to_string(), repeats),
        );
    }

    fn clear_spawn_loop(&self, board: &str, number: u64, slot: Slot) {
        self.state
            .lock()
            .expect("state lock")
            .spawn_loops
            .remove(&format!("{board}:{number}:{}", naming::slot_key(slot)));
    }

    fn reset_stale_spawn_loops(&self, board: &str, number: u64, current: Status) {
        let prefix = format!("{board}:{number}:");
        let current_name = naming::status_name(current);
        let mut guard = self.state.lock().expect("state lock");
        let stale: Vec<String> = guard
            .spawn_loops
            .iter()
            .filter(|(k, (status, _))| k.starts_with(&prefix) && status != current_name)
            .map(|(k, _)| k.clone())
            .collect();
        for key in stale {
            guard.spawn_loops.remove(&key);
        }
    }

    fn review_rounds(&self, board: &str, number: u64) -> u32 {
        let key = Self::key(board, number);
        self.state
            .lock()
            .expect("state lock")
            .review_rounds
            .get(&key)
            .copied()
            .unwrap_or(0)
    }

    fn set_review_rounds(&self, board: &str, number: u64, rounds: u32) {
        let key = Self::key(board, number);
        self.state
            .lock()
            .expect("state lock")
            .review_rounds
            .insert(key, rounds);
    }

    fn review_verdict(&self, board: &str, number: u64) -> Option<uwuwu_domain::ReviewVerdict> {
        let key = Self::key(board, number);
        self.state
            .lock()
            .expect("state lock")
            .review_verdicts
            .get(&key)
            .and_then(|raw| uwuwu_domain::ReviewVerdict::parse(raw))
    }

    fn set_review_verdict(
        &self,
        board: &str,
        number: u64,
        verdict: Option<uwuwu_domain::ReviewVerdict>,
    ) {
        let key = Self::key(board, number);
        let mut guard = self.state.lock().expect("state lock");
        match verdict {
            // ключ значения — на типе домена:
            // новое значение вердикта — одна правка в крейте домена
            Some(v) => {
                guard.review_verdicts.insert(key, v.key().to_string());
            }
            None => {
                guard.review_verdicts.remove(&key);
            }
        }
    }

    fn own_comment(&self, id: &str, reader: Option<&str>) -> bool {
        // #2789: глобальная метка срезает любого читателя; метка с
        // идентичностью — только читателя с той же идентичностью
        // (ADR-050: резать можно только эхо самой сессии).
        let hit = |identity: Option<&str>| match identity {
            None => true,
            Some(owner) => reader == Some(owner),
        };
        match &self.backend {
            StateBackend::Json => {
                let guard = self.state.lock().expect("state lock");
                guard.own_comments.contains_key(id)
                    && hit(guard.own_comment_identities.get(id).map(String::as_str))
            }
            // PG: реестр кэшем из task_comments(actor agent) + живые метки (#2347).
            StateBackend::Pg(_) => {
                let guard = self.pg_own.lock().expect("pg own lock");
                guard
                    .get(id)
                    .is_some_and(|identity| hit(identity.as_deref()))
            }
        }
    }

    fn mark_own_comment(&self, id: &str, posted_ms: u64, identity: Option<&str>) {
        match &self.backend {
            StateBackend::Json => {
                let mut guard = self.state.lock().expect("state lock");
                guard.own_comments.insert(id.to_string(), posted_ms);
                match identity {
                    Some(identity) => {
                        guard
                            .own_comment_identities
                            .insert(id.to_string(), identity.to_string());
                    }
                    None => {
                        guard.own_comment_identities.remove(id);
                    }
                }
            }
            StateBackend::Pg(_) => {
                self.pg_own
                    .lock()
                    .expect("pg own lock")
                    .insert(id.to_string(), identity.map(str::to_string));
            }
        }
    }

    fn questions(&self, board: &str, number: u64) -> Vec<QuestionRecord> {
        let key = format!("{board}:{number}");
        self.state
            .lock()
            .expect("state lock")
            .questions
            .get(&key)
            .cloned()
            .unwrap_or_default()
    }

    fn open_questions(&self) -> Vec<(String, u64, QuestionRecord)> {
        let guard = self.state.lock().expect("state lock");
        let mut out = Vec::new();
        for (key, records) in &guard.questions {
            let Some((board, number)) = key.rsplit_once(':') else {
                continue;
            };
            let Ok(number) = number.parse::<u64>() else {
                continue;
            };
            for record in records {
                // Незавершённая нога: открытый вопрос, неопубликованный
                // исход или недоставленная обратная нога — один предикат
                // с `asker_awaits` и `prune` (#2007).
                if record.awaits_asker() {
                    out.push((board.to_string(), number, record.clone()));
                }
            }
        }
        out
    }

    fn append_question(&self, board: &str, number: u64, record: QuestionRecord) {
        let key = format!("{board}:{number}");
        self.state
            .lock()
            .expect("state lock")
            .questions
            .entry(key)
            .or_default()
            .push(record);
    }

    fn update_question(&self, board: &str, number: u64, record: QuestionRecord) {
        let key = format!("{board}:{number}");
        let mut guard = self.state.lock().expect("state lock");
        if let Some(records) = guard.questions.get_mut(&key) {
            if let Some(slot) = records.iter_mut().find(|r| r.qid == record.qid) {
                *slot = record;
                return;
            }
        }
        // Запись не найдена (потерянный append) — принимаем как новую.
        guard.questions.entry(key).or_default().push(record);
    }

    fn mutate_question(
        &self,
        board: &str,
        number: u64,
        qid: &str,
        f: uwuwu_usecase::QuestionMutator,
    ) -> Result<Option<QuestionRecord>, uwuwu_domain::TransitionError> {
        let key = format!("{board}:{number}");
        let mut guard = self.state.lock().expect("state lock");
        let Some(record) = guard
            .questions
            .get_mut(&key)
            .and_then(|records| records.iter_mut().find(|r| r.qid == qid))
        else {
            return Ok(None);
        };
        f(record)?;
        Ok(Some(record.clone()))
    }

    fn release_question_cap(&self, board: &str, number: u64, role: &str, round: &str) {
        let key = format!("{board}:{number}:{role}");
        let mut guard = self.state.lock().expect("state lock");
        if let Some((stored, count)) = guard.question_caps.get_mut(&key) {
            if stored == round {
                *count = count.saturating_sub(1);
            }
        }
    }

    fn take_question_cap(
        &self,
        board: &str,
        number: u64,
        role: &str,
        round: &str,
        cap: u32,
    ) -> Option<u32> {
        let key = format!("{board}:{number}:{role}");
        let mut guard = self.state.lock().expect("state lock");
        let used = guard
            .question_caps
            .get(&key)
            .filter(|(stored, _)| stored == round)
            .map(|(_, count)| *count)
            .unwrap_or(0);
        if used >= cap {
            return None;
        }
        guard
            .question_caps
            .insert(key, (round.to_string(), used + 1));
        Some(cap - used - 1)
    }

    fn question_cap(&self, board: &str, number: u64, role: &str) -> Option<(String, u32)> {
        let key = format!("{board}:{number}:{role}");
        self.state
            .lock()
            .expect("state lock")
            .question_caps
            .get(&key)
            .cloned()
    }

    fn set_question_cap(&self, board: &str, number: u64, role: &str, status: &str, count: u32) {
        let key = format!("{board}:{number}:{role}");
        self.state
            .lock()
            .expect("state lock")
            .question_caps
            .insert(key, (status.to_string(), count));
    }

    fn next_qid(&self, board: &str, number: u64) -> u64 {
        let key = format!("{board}:{number}");
        let mut guard = self.state.lock().expect("state lock");
        let slot = guard.question_seq.entry(key).or_insert(0);
        *slot += 1;
        *slot
    }

    fn addressed_comment(&self, board: &str, number: u64, id: &str) -> bool {
        let key = format!("{board}:{number}:{id}");
        self.state
            .lock()
            .expect("state lock")
            .addressed
            .contains_key(&key)
    }

    fn mark_addressed_comment(&self, board: &str, number: u64, id: &str) {
        let key = format!("{board}:{number}:{id}");
        self.state
            .lock()
            .expect("state lock")
            .addressed
            .insert(key, self.clock.now_ms());
    }

    fn asker_awaits(&self, session: &str) -> bool {
        self.state
            .lock()
            .expect("state lock")
            .questions
            .values()
            .flatten()
            .any(|r| r.asker_session == session && r.awaits_asker())
    }

    fn prune_questions(&self, live: &std::collections::HashSet<String>) {
        let ttl = uwuwu_usecase::runtime_values::questions_ttl_ms();
        let horizon = self
            .clock
            .now_ms()
            .saturating_sub(ttl + 24 * 60 * 60 * 1000);
        let mut guard = self.state.lock().expect("state lock");
        let mut removed = 0usize;
        guard.questions.retain(|key, records| {
            if !live.contains(key) {
                removed += records.len();
                return false;
            }
            // Закрытый вопрос старше TTL + сутки — снимается; открытый
            // живёт до исхода (проход тика его закроет).
            records.retain(|r| r.awaits_asker() || r.asked_ms >= horizon);
            !records.is_empty()
        });
        let prefix_live = |key: &str| {
            key.rsplit_once(':')
                .map(|(row, _)| live.contains(row))
                .unwrap_or(false)
        };
        guard.question_caps.retain(|key, _| prefix_live(key));
        guard.question_seq.retain(|key, _| live.contains(key));
        guard.addressed.retain(|key, _| prefix_live(key));
        if removed > 0 {
            tracing::info!(
                event = "question.gc",
                removed,
                "Записи вопросов строк, ушедших с досок, сняты"
            );
        }
    }

    fn master_binding(&self, role: &str, project: &str) -> Option<(String, String, String)> {
        let key = format!("{role}:{project}");
        self.state
            .lock()
            .expect("state lock")
            .master
            .get(&key)
            .and_then(
                |r| match (r.session.clone(), r.model.clone(), r.checkout.clone()) {
                    (Some(s), Some(m), Some(c)) => Some((s, m, c)),
                    _ => None,
                },
            )
    }

    fn master_role_of_session(
        &self,
        session: &str,
        project: Option<&str>,
    ) -> uwuwu_usecase::MasterRoleLookup {
        use uwuwu_usecase::MasterRoleLookup as Lookup;
        let guard = self.state.lock().expect("state lock");
        let hits: Vec<(String, String)> = guard
            .master
            .iter()
            .filter(|(_, r)| r.session.as_deref() == Some(session))
            .filter_map(|(k, _)| k.split_once(':').map(|(a, b)| (a.into(), b.into())))
            .collect();
        if let Some(p) = project {
            if let Some((role, _)) = hits.iter().find(|(_, pr)| pr == p) {
                return Lookup::Found(role.clone());
            }
        }
        let mut roles: Vec<String> = hits.into_iter().map(|(r, _)| r).collect();
        roles.sort();
        roles.dedup();
        match roles.as_slice() {
            [] => Lookup::NotFound,
            [one] => Lookup::Found(one.clone()),
            _ => Lookup::Ambiguous,
        }
    }

    fn is_dreamer_session(&self, session: &str) -> bool {
        self.state
            .lock()
            .expect("state lock")
            .dreamer_links
            .values()
            .any(|d| d == session)
    }

    fn set_master_binding(
        &self,
        role: &str,
        project: &str,
        session: &str,
        model_raw: &str,
        checkout: &str,
    ) {
        let key = format!("{role}:{project}");
        let mut guard = self.state.lock().expect("state lock");
        let row = guard.master.entry(key).or_default();
        row.session = Some(session.to_string());
        row.model = Some(model_raw.to_string());
        row.checkout = Some(checkout.to_string());
    }

    fn master_compact_ms(&self, role: &str, project: &str) -> u64 {
        let key = format!("{role}:{project}");
        self.state
            .lock()
            .expect("state lock")
            .master
            .get(&key)
            .and_then(|r| r.compact_ms)
            .unwrap_or(0)
    }

    fn set_master_compact_ms(&self, role: &str, project: &str, ms: u64) {
        let key = format!("{role}:{project}");
        self.state
            .lock()
            .expect("state lock")
            .master
            .entry(key)
            .or_default()
            .compact_ms = Some(ms);
    }

    fn prune_master_role(
        &self,
        role: &str,
        live_projects: &std::collections::HashSet<String>,
    ) -> bool {
        let prefix = format!("{role}:");
        let mut guard = self.state.lock().expect("state lock");
        let dead: Vec<String> = guard
            .master
            .keys()
            .filter(|k| k.starts_with(&prefix))
            .filter(|k| {
                k.strip_prefix(&prefix)
                    .is_none_or(|p| !live_projects.contains(p))
            })
            .cloned()
            .collect();
        let pruned = !dead.is_empty();
        for k in dead {
            guard.master.remove(&k);
        }
        pruned
    }

    fn save(&self) -> UsecaseResult<()> {
        self.save_now()
    }
}

/// Метка Done-цикла строки для задачного рана дримера (#1956).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct TaskDreamRow {
    /// Позиция закрытия, покрытая раном (closed_at или время метки).
    #[serde(default)]
    pos: u64,
    /// Носитель рана (ADR-005 1:1): wakeup вместо второго спавна.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dreamer: Option<String>,
    /// Финал шага 10 не сверен (uwuwu#2826); легаси без поля — false.
    #[serde(default)]
    final_pending: bool,
    /// Повторы без финала исчерпанного рана (uwuwu#2826).
    #[serde(default)]
    no_final_retries: u32,
}

/// Секция задачного дримера: seed-миграция + метки строк.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct TaskDreams {
    /// Seed первого запуска: старые Done-строки помечены без спавна.
    #[serde(default)]
    seeded: bool,
    #[serde(default)]
    rows: BTreeMap<String, TaskDreamRow>,
}

impl TaskDreamerStore for StateStore {
    fn seeded(&self) -> bool {
        self.state.lock().expect("state lock").dreamer_tasks.seeded
    }

    fn mark_seeded(&self) {
        self.state.lock().expect("state lock").dreamer_tasks.seeded = true;
    }

    fn task_dream(&self, row: &str) -> Option<TaskDream> {
        self.state
            .lock()
            .expect("state lock")
            .dreamer_tasks
            .rows
            .get(row)
            .map(|r| TaskDream {
                pos: r.pos,
                dreamer: r.dreamer.clone(),
                final_pending: r.final_pending,
                no_final_retries: r.no_final_retries,
            })
    }

    fn mark_task_dream(&self, row: &str, pos: u64) {
        let mut guard = self.state.lock().expect("state lock");
        let entry = guard.dreamer_tasks.rows.entry(row.to_string()).or_default();
        // Новый Done-цикл: финал обязан свериться заново (#2826).
        if entry.pos != pos {
            entry.pos = pos;
            entry.final_pending = true;
            entry.no_final_retries = 0;
        }
    }

    fn resolve_task_final(&self, row: &str) {
        let mut guard = self.state.lock().expect("state lock");
        if let Some(entry) = guard.dreamer_tasks.rows.get_mut(row) {
            entry.final_pending = false;
        }
    }

    fn bump_task_no_final_retry(&self, row: &str) -> u32 {
        let mut guard = self.state.lock().expect("state lock");
        let entry = guard.dreamer_tasks.rows.entry(row.to_string()).or_default();
        entry.no_final_retries = entry.no_final_retries.saturating_add(1);
        entry.no_final_retries
    }

    fn link_task_dreamer(&self, row: &str, dreamer: &str) {
        let mut guard = self.state.lock().expect("state lock");
        let entry = guard.dreamer_tasks.rows.entry(row.to_string()).or_default();
        entry.dreamer = Some(dreamer.to_string());
    }

    fn prune_task_dreams(&self, live_rows: &std::collections::HashSet<String>, now_ms: u64) {
        let mut guard = self.state.lock().expect("state lock");
        guard.dreamer_tasks.rows.retain(|row, mark| {
            live_rows.contains(row) || now_ms.saturating_sub(mark.pos) < TASK_DREAM_RETENTION_MS
        });
    }
}

impl CronStateStore for StateStore {
    fn cron_row(&self, name: &str) -> CronRow {
        self.state
            .lock()
            .expect("state lock")
            .crons
            .get(name)
            .cloned()
            .map(Into::into)
            .unwrap_or_default()
    }

    fn set_cron_row(&self, name: &str, row: CronRow) {
        self.state
            .lock()
            .expect("state lock")
            .crons
            .insert(name.to_string(), CronRowState::from(&row));
    }

    fn save(&self) -> UsecaseResult<()> {
        self.save_now()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::SystemClock;

    /// Часы-константа: тестовые метки задаются относительно «сейчас».
    struct FixedTestClock(u64);
    impl Clock for FixedTestClock {
        fn utc_minute(&self) -> uwuwu_domain::UtcMinute {
            uwuwu_domain::UtcMinute {
                minute_of_day: 0,
                weekday: 1,
            }
        }
        fn now_ms(&self) -> u64 {
            self.0
        }
    }

    fn store(path: PathBuf) -> StateStore {
        StateStore::load(path, Arc::new(SystemClock))
    }

    fn store_at(path: PathBuf, now_ms: u64) -> StateStore {
        StateStore::load(path, Arc::new(FixedTestClock(now_ms)))
    }

    #[test]
    fn round_trip_through_file() {
        let dir = std::env::temp_dir().join(format!("uwuwu-state-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        {
            let s = store(path.clone());
            s.set_last_comment_id_for("Задачи uwuwu", 7, Slot::Dev, "ses_dev", "c1");
            // крон: машинный учёт рана переживает рестарт (секция crons, #1480)
            CronStateStore::set_cron_row(
                &s,
                "qa-night",
                CronRow {
                    last_fire_ms: Some(1_000),
                    anchor_ms: Some(900),
                    deferred_since_ms: None,
                    run: Some(CronRunTrack {
                        session: "ses_run".into(),
                        fired_ms: 1_000,
                    }),
                    fails: 2,
                    last_fail_ms: Some(2_000),
                    last_fail_reason: Some("тишина рана".into()),
                    last_miss_ms: Some(3_000),
                    last_miss_reason: Some("файр пропущен: окно истекло".into()),
                    ..CronRow::default()
                },
            );
            TickStateStore::save(&s).unwrap();
        }
        let s = store(path.clone());
        assert_eq!(
            s.last_comment_id_for("Задачи uwuwu", 7, Slot::Dev, "ses_dev")
                .as_deref(),
            Some("c1")
        );
        let row = s.cron_row("qa-night");
        assert_eq!(
            row.last_fire_ms,
            Some(1_000),
            "учёт рана переживает рестарт"
        );
        assert_eq!(row.anchor_ms, Some(900), "якорь переживает рестарт (#1517)");
        assert_eq!(
            row.run.map(|r| r.session).as_deref(),
            Some("ses_run"),
            "run-трек переживает рестарт"
        );
        assert_eq!(row.fails, 2, "счётчик отказов переживает рестарт");
        assert_eq!(
            row.last_fail_ms,
            Some(2_000),
            "причина отказа: время (#2828)"
        );
        assert_eq!(
            row.last_fail_reason.as_deref(),
            Some("тишина рана"),
            "причина отказа переживает рестарт (#2828)"
        );
        assert_eq!(row.last_miss_ms, Some(3_000), "потеря: время (#2828)");
        assert_eq!(
            row.last_miss_reason.as_deref(),
            Some("файр пропущен: окно истекло"),
            "запись потери переживает рестарт (#2828)"
        );
        assert_eq!(s.cron_row("нет-такого").fails, 0, "нет записи — дефолт");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// #1933: маркер эпизода пары классов — факт носителя, не процесса:
    /// переживает рестарт, иначе повтор тика объяснил бы пару второй раз.
    /// Снятие — отдельный вызов (пара ушла или строка ушла из стадии).
    #[test]
    fn class_conflict_marker_persists_across_restart() {
        let dir = std::env::temp_dir().join(format!("uwuwu-state-class-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        {
            let s = store(path.clone());
            assert!(!TickStateStore::class_conflict_explained(
                &s,
                "Задачи uwuwu",
                7
            ));
            TickStateStore::set_class_conflict_explained(&s, "Задачи uwuwu", 7, true);
            TickStateStore::save(&s).unwrap();
        }
        let s = store(path.clone());
        assert!(
            TickStateStore::class_conflict_explained(&s, "Задачи uwuwu", 7),
            "рестарт не теряет объяснение — второго комментария не будет"
        );
        TickStateStore::set_class_conflict_explained(&s, "Задачи uwuwu", 7, false);
        assert!(!TickStateStore::class_conflict_explained(
            &s,
            "Задачи uwuwu",
            7
        ));
        // другой номер и другая доска маркер не задевают
        assert!(!TickStateStore::class_conflict_explained(
            &s,
            "Задачи demo-project",
            7
        ));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// #2382: маркер эпизода отказа пробы — факт носителя: открытый ключ и
    /// закрытое состояние Some("") переживают рестарт; старый JSON без поля
    /// читается как None (легаси-ветка по ленте).
    #[test]
    fn automerge_probe_episode_persists_across_restart() {
        let dir = std::env::temp_dir().join(format!("uwuwu-state-probe-ep-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        {
            let s = store(path.clone());
            assert_eq!(
                TickStateStore::automerge_probe_episode(&s, "Задачи uwuwu", 7),
                None
            );
            TickStateStore::set_automerge_probe_episode(
                &s,
                "Задачи uwuwu",
                7,
                Some("episode-key".to_string()),
            );
            TickStateStore::save(&s).unwrap();
        }
        let s = store(path.clone());
        assert_eq!(
            TickStateStore::automerge_probe_episode(&s, "Задачи uwuwu", 7),
            Some("episode-key".to_string()),
            "открытый эпизод переживает рестарт"
        );
        assert_eq!(
            TickStateStore::automerge_probe_episode(&s, "Задачи demo-project", 7),
            None,
            "другая доска маркер не задевает"
        );
        TickStateStore::set_automerge_probe_episode(&s, "Задачи uwuwu", 7, Some(String::new()));
        TickStateStore::save(&s).unwrap();
        drop(s);
        let s = store(path.clone());
        assert_eq!(
            TickStateStore::automerge_probe_episode(&s, "Задачи uwuwu", 7),
            Some(String::new()),
            "закрытое состояние эпизода переживает рестарт"
        );
        TickStateStore::set_automerge_probe_episode(&s, "Задачи uwuwu", 7, None);
        assert_eq!(
            TickStateStore::automerge_probe_episode(&s, "Задачи uwuwu", 7),
            None
        );
        drop(s);
        // Старый JSON без нового поля — None, не ошибка загрузки
        let raw = std::fs::read_to_string(&path).unwrap();
        let mut json: serde_json::Value = serde_json::from_str(&raw).unwrap();
        for row in json["rows"].as_object_mut().expect("rows").values_mut() {
            if let Some(obj) = row.as_object_mut() {
                obj.remove("automerge_probe_episode");
            }
        }
        std::fs::write(&path, json.to_string()).unwrap();
        let s = store(path.clone());
        assert_eq!(
            TickStateStore::automerge_probe_episode(&s, "Задачи uwuwu", 7),
            None,
            "отсутствие поля = легаси"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn lost_counter_persists_across_restart_and_resets_on_status_change() {
        // #1288: счётчик потерянных доставок — факт носителя (не процесса),
        // персистентен: переживает рестарт сервера; статус-тегирование —
        // смена статуса строки открывает новый раунд (счётчик с 1)
        let dir = std::env::temp_dir().join(format!("uwuwu-state-lost-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        {
            let s = store(path.clone());
            TickStateStore::mark_lost_session(&s, "Задачи uwuwu", 7, Status::InProgress);
            TickStateStore::mark_lost_session(&s, "Задачи uwuwu", 7, Status::InProgress);
            TickStateStore::save(&s).unwrap();
        }
        let s = store(path.clone());
        assert_eq!(
            TickStateStore::lost_session(&s, "Задачи uwuwu", 7),
            Some((Status::InProgress, 2)),
            "рестарт восстанавливает счётчик потери (факт носителя)"
        );
        // смена статуса строки = новый раунд
        TickStateStore::mark_lost_session(&s, "Задачи uwuwu", 7, Status::Design);
        assert_eq!(
            TickStateStore::lost_session(&s, "Задачи uwuwu", 7),
            Some((Status::Design, 1))
        );
        // сброс: успешная доставка / парковка
        TickStateStore::clear_lost_session(&s, "Задачи uwuwu", 7);
        assert_eq!(TickStateStore::lost_session(&s, "Задачи uwuwu", 7), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn round_reentry_persists_across_restart_without_noise() {
        // #1626 (тестер-пин, интеграция): pending-маркер раунд-промпта —
        // факт носителя: переживает рестарт сервера; снятый маркер не
        // шумит в state.json (skip_serializing_if-конвенция RowState,
        // дельта-фикс ревью).
        let dir = std::env::temp_dir().join(format!("uwuwu-state-reentry-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        {
            let s = store(path.clone());
            s.set_round_reentry_pending("Задачи uwuwu", 9);
            TickStateStore::save(&s).unwrap();
        }
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(
            raw.contains("round_reentry"),
            "взведённый маркер персистентен в носителе"
        );
        let s = store(path.clone());
        assert!(
            s.round_reentry_pending("Задачи uwuwu", 9),
            "рестарт восстанавливает pending-маркер (факт носителя)"
        );
        assert!(
            !s.round_reentry_pending("Задачи uwuwu", 10),
            "чужая строка без маркера"
        );
        s.clear_round_reentry_pending("Задачи uwuwu", 9);
        TickStateStore::save(&s).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(
            !raw.contains("round_reentry"),
            "снятый маркер не шумит в носителе"
        );
        let s = store(path.clone());
        assert!(
            !s.round_reentry_pending("Задачи uwuwu", 9),
            "снятие переживает рестарт"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn tester_fail_state_persists_across_restart_without_noise() {
        // #2526: fail-состояние гейта повторного тестирования —
        // факт носителя: (HEAD, удержания) переживают рестарт;
        // очищенное состояние не шумит в state.json.
        let dir =
            std::env::temp_dir().join(format!("uwuwu-state-tester-gate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        {
            let s = store(path.clone());
            s.set_tester_fail_state("Задачи uwuwu", 11, Some(("abc123".into(), 1)));
            TickStateStore::save(&s).unwrap();
        }
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(
            raw.contains("tester_fail_head"),
            "заданное fail-состояние персистентно в носителе"
        );
        let s = store(path.clone());
        assert_eq!(
            s.tester_fail_state("Задачи uwuwu", 11),
            Some(("abc123".to_string(), 1)),
            "рестарт восстанавливает fail-состояние (факт носителя)"
        );
        assert_eq!(
            s.tester_fail_state("Задачи uwuwu", 12),
            None,
            "чужая строка без fail-состояния"
        );
        s.set_tester_fail_state("Задачи uwuwu", 11, None);
        TickStateStore::save(&s).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(
            !raw.contains("tester_fail_head") && !raw.contains("tester_fail_holds"),
            "очищенное fail-состояние не шумит в носителе"
        );
        let s = store(path.clone());
        assert_eq!(
            s.tester_fail_state("Задачи uwuwu", 11),
            None,
            "очистка переживает рестарт"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn own_comments_persist_across_restart() {
        // #1204: реестр серверных постов переживает рестарт — комменты,
        // опубликованные до перезапуска, остаются «своими»
        let dir = std::env::temp_dir().join(format!("uwuwu-state-own-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let week_ms = 7 * 24 * 60 * 60 * 1000; // legacy-окно миграции dreamer_done, не [api] post_retention_days
        {
            let s = store_at(path.clone(), 10 * week_ms);
            s.mark_own_comment("MAC_own1", 10 * week_ms - 1000, None);
            s.mark_own_comment("MAC_own2", 10 * week_ms - 2000, None);
            TickStateStore::save(&s).unwrap();
        }
        let s = store(path.clone());
        assert!(s.own_comment("MAC_own1", None), "марка переживает рестарт");
        assert!(s.own_comment("MAC_own2", None));
        assert!(!s.own_comment("MAC_user", None), "чужой id не в реестре");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn own_comment_identities_persist_and_legacy_marks_stay_global_2789() {
        // #2789: параллельная карта идентичностей переживает рестарт;
        // метки легаси-файла (без карты) остаются глобальными.
        let dir = std::env::temp_dir().join(format!("uwuwu-state-ownid-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let week_ms = 7 * 24 * 60 * 60 * 1000;
        {
            let s = store_at(path.clone(), 10 * week_ms);
            s.mark_own_comment("MAC_scoped", 10 * week_ms - 1000, Some("ses_caller2789"));
            s.mark_own_comment("MAC_global", 10 * week_ms - 1000, None);
            TickStateStore::save(&s).unwrap();
        }
        let s = store(path.clone());
        assert!(
            s.own_comment("MAC_scoped", Some("ses_caller2789")),
            "идентичность переживает рестарт — своё эхо срезано"
        );
        assert!(
            !s.own_comment("MAC_scoped", Some("ses_holder2789")),
            "чужая сессия посессионную метку не срезает"
        );
        assert!(
            !s.own_comment("MAC_scoped", None),
            "читатель без идентичности сессионную метку не видит"
        );
        assert!(
            s.own_comment("MAC_global", Some("ses_any2789")),
            "глобальная метка срезает любого читателя, как прежде"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn own_comments_read_legacy_file_without_field() {
        // #1204 Low-3: state.json, записанный пре-фиксом (без own_comments),
        // читается — serde-дефолт пустого реестра, рестарт не падает
        let dir = std::env::temp_dir().join(format!("uwuwu-state-legacy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        std::fs::write(
            &path,
            r#"{"rows":{},"dreamer_done":[],"spawns":{},"spawn_loops":{}}"#,
        )
        .unwrap();
        let week_ms = 7 * 24 * 60 * 60 * 1000; // legacy-окно миграции dreamer_done, не [api] post_retention_days
        let s = store_at(path.clone(), 10 * week_ms);
        assert!(
            !s.own_comment("anything", None),
            "легаси-файл — реестр пуст"
        );
        s.mark_own_comment("MAC_new", 10 * week_ms - 500, None);
        TickStateStore::save(&s).unwrap();
        let s = store(path.clone());
        assert!(
            s.own_comment("MAC_new", None),
            "марка доезжает после легаси-чтения"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn dreamer_marks_and_links_persist_across_restart() {
        // #1306: watermark-метки и связки «исходная → дример-сессия»
        // переживают рестарт — revival-дообработка не теряется.
        let dir = std::env::temp_dir().join(format!("uwuwu-state-dream-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        {
            let s = store(path.clone());
            s.mark_dreamer("ses_a", DreamerMark::UpTo(100_500));
            s.mark_dreamer("ses_bot", DreamerMark::Forever);
            s.link_dreamer_session("ses_a", "ses_dream_a");
            s.mark_dreamer_sessions_seeded();
            TickStateStore::save(&s).unwrap();
        }
        let s = store(path.clone());
        assert_eq!(
            s.dreamer_mark("ses_a"),
            Some(DreamerMark::UpTo(100_500)),
            "watermark переживает рестарт"
        );
        assert_eq!(s.dreamer_mark("ses_bot"), Some(DreamerMark::Forever));
        assert_eq!(
            s.dreamer_session("ses_a").as_deref(),
            Some("ses_dream_a"),
            "линк носителя переживает рестарт"
        );
        assert!(s.dreamer_sessions_seeded(), "seed-флаг переживает рестарт");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn pre_seed_state_file_with_legacy_day_field_loads() {
        // #2320 контракт 2: state-файл формата до среза 2 (поле
        // dreamer_day снятого капа, ключа dreamer_sessions_seeded нет)
        // читается без миграции: метки целы, seed-флаг — false (тик
        // посеет на первом полном скане). Мутант deny_unknown_fields
        // на StateFile роняет файл в corrupt-fallback — метка теряется.
        let dir =
            std::env::temp_dir().join(format!("uwuwu-state-dream-legacy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        {
            let s = store(path.clone());
            s.mark_dreamer("ses_a", DreamerMark::UpTo(100_500));
            s.mark_dreamer_sessions_seeded();
            TickStateStore::save(&s).unwrap();
        }
        let raw = std::fs::read_to_string(&path).unwrap();
        let mut json: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let obj = json.as_object_mut().expect("state — объект");
        obj.insert("dreamer_day".into(), serde_json::json!(["2026-12-10", 3]));
        obj.remove("dreamer_sessions_seeded");
        std::fs::write(&path, json.to_string()).unwrap();
        let s = store(path.clone());
        assert_eq!(
            s.dreamer_mark("ses_a"),
            Some(DreamerMark::UpTo(100_500)),
            "метка дореформенного файла переживает чтение"
        );
        assert!(
            !s.dreamer_sessions_seeded(),
            "отсутствующий ключ читается как несеянный"
        );
        drop(s);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn prune_dreamer_retains_fresh_dead_and_drops_stale_and_forever() {
        // #2320: удержание 30 суток по позиции метки; Forever вне
        // живого скана сносится сразу; линк следует за меткой источника.
        use std::collections::HashSet;
        let dir =
            std::env::temp_dir().join(format!("uwuwu-state-dream-prune-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let s = store(path);
        let day_ms = 24 * 60 * 60_000u64;
        let now = 40 * day_ms;
        s.mark_dreamer("ses_live", DreamerMark::UpTo(now - 1000));
        s.mark_dreamer("ses_fresh", DreamerMark::UpTo(now - day_ms));
        s.mark_dreamer(
            "ses_stale",
            DreamerMark::UpTo(now - TASK_DREAM_RETENTION_MS - 1000),
        );
        s.mark_dreamer("ses_bot", DreamerMark::Forever);
        s.link_dreamer_session("ses_fresh", "ses_d_fresh");
        s.link_dreamer_session("ses_stale", "ses_d_stale");
        s.prune_dreamer(&HashSet::from(["ses_live".to_string()]), now);
        assert!(s.dreamer_mark("ses_live").is_some(), "живая метка на месте");
        assert!(
            s.dreamer_mark("ses_fresh").is_some(),
            "свежая мёртвая удержана"
        );
        assert_eq!(
            s.dreamer_session("ses_fresh").as_deref(),
            Some("ses_d_fresh"),
            "линк удержанной метки на месте"
        );
        assert!(
            s.dreamer_mark("ses_stale").is_none(),
            "старая метка снесена"
        );
        assert!(
            s.dreamer_session("ses_stale").is_none(),
            "линк снесён вместе с меткой"
        );
        assert!(
            s.dreamer_mark("ses_bot").is_none(),
            "Forever вне скана снесён"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn task_dream_marks_persist_across_restart() {
        // #1956: метки Done-циклов и линк задачного носителя переживают
        // рестарт — повторного рана на тот же цикл нет, wakeup достижим.
        let dir =
            std::env::temp_dir().join(format!("uwuwu-state-task-dream-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        {
            let s = store(path.clone());
            s.mark_task_dream("B#77", 100_500);
            s.link_task_dreamer("B#77", "ses_dream_77");
            s.mark_seeded();
            TickStateStore::save(&s).unwrap();
        }
        let s = store(path.clone());
        assert!(s.seeded(), "seed-миграция переживает рестарт");
        let mark = s.task_dream("B#77").expect("метка строки");
        assert_eq!(mark.pos, 100_500, "позиция Done-цикла переживает рестарт");
        assert_eq!(
            mark.dreamer.as_deref(),
            Some("ses_dream_77"),
            "линк носителя переживает рестарт"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn legacy_dreamer_done_migrates_to_position_marks() {
        // #1306: legacy вечных маркеров (Vec) мигрирует при загрузке в
        // UpTo(момент загрузки) — post-deploy revival дообрабатывается,
        // старые сессии молчат; поле в новом файле не пишется.
        let dir = std::env::temp_dir().join(format!("uwuwu-state-dream-lg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        std::fs::write(
            &path,
            r#"{"rows":{},"dreamer_done":["ses_old1","ses_old2"],"spawns":{}}"#,
        )
        .unwrap();
        let week_ms = 7 * 24 * 60 * 60 * 1000; // legacy-окно миграции dreamer_done, не [api] post_retention_days
        let s = store_at(path.clone(), 10 * week_ms);
        assert_eq!(
            s.dreamer_mark("ses_old1"),
            Some(DreamerMark::UpTo(10 * week_ms)),
            "legacy-маркер = позиция момента загрузки"
        );
        assert_eq!(
            s.dreamer_mark("ses_old2"),
            Some(DreamerMark::UpTo(10 * week_ms))
        );
        s.mark_dreamer("ses_new", DreamerMark::UpTo(10 * week_ms + 500));
        TickStateStore::save(&s).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(
            !raw.contains("\"dreamer_done\""),
            "legacy-поле в новом файле не пишется"
        );
        assert!(raw.contains("\"dreamer\""), "новая секция меток на месте");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// #2318 S3: старый state.json с секцией `bots` (носитель снесённой
    /// механики) обязан читаться: неизвестное поле игнорируется, живые
    /// секции (rows/spawns) целы, при сохранении секция не возвращается.
    #[test]
    fn state_with_legacy_bots_section_still_loads() {
        let dir =
            std::env::temp_dir().join(format!("uwuwu-state-legacy-bots-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        std::fs::write(
            &path,
            r#"{"rows":{"Задачи uwuwu:7":{"stage":"dev"}},"spawns":{"Задачи uwuwu:7:dev":123},
                "bots":{"bot/Помощник":{"session":"ses_old","offset":7}}}"#,
        )
        .unwrap();
        let s = store_at(path.clone(), 0);
        {
            let guard = s.state.lock().expect("state lock");
            assert!(
                guard.rows.contains_key("Задачи uwuwu:7"),
                "живая секция rows уцелела: {:?}",
                guard.rows.keys().collect::<Vec<_>>()
            );
            assert_eq!(guard.spawns.get("Задачи uwuwu:7:dev"), Some(&123));
        }
        TickStateStore::save(&s).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(
            !raw.contains("\"bots\""),
            "секция bots в новый файл не пишется: {raw}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn legacy_migration_marks_all_cohorts_up_to_boot() {
        // #1306 + #2318: в legacy-векторе лежали и бот-сессии; механика
        // ботов снесена, реестра нет — обе когорты получают UpTo(boot)
        // одинаково (бывший Forever-скип ботов умер вместе с ботами).
        let dir =
            std::env::temp_dir().join(format!("uwuwu-state-dream-lgb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        std::fs::write(
            &path,
            r#"{"rows":{},"dreamer_done":["ses_bot_alive","ses_work"],
                "spawns":{},
                "bots":{"Projects/uwuwu/Боты/Помощник":{"session":"ses_bot_alive","offset":5}}}"#,
        )
        .unwrap();
        let week_ms = 7 * 24 * 60 * 60 * 1000; // legacy-окно миграции dreamer_done, не [api] post_retention_days
        let s = store_at(path.clone(), 10 * week_ms);
        assert_eq!(
            s.dreamer_mark("ses_bot_alive"),
            Some(DreamerMark::UpTo(10 * week_ms)),
            "бывшая бот-сессия — та же UpTo-позиция, реестра ботов нет"
        );
        assert_eq!(
            s.dreamer_mark("ses_work"),
            Some(DreamerMark::UpTo(10 * week_ms)),
            "рабочая сессия — позиция момента загрузки"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn own_comments_gc_prunes_by_age() {
        // #1204: записи старше недели срезаются при сохранении (журнал
        // комментов держит последнюю сотню — старше не нужно)
        let dir = std::env::temp_dir().join(format!("uwuwu-state-gc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let week_ms = 7 * 24 * 60 * 60 * 1000; // legacy-окно миграции dreamer_done, не [api] post_retention_days
        let s = store_at(path.clone(), 10 * week_ms);
        s.mark_own_comment("MAC_fresh", 10 * week_ms - 1000, None);
        s.mark_own_comment("MAC_stale", week_ms - 1000, None);
        TickStateStore::save(&s).unwrap();
        assert!(s.own_comment("MAC_fresh", None), "свежая марка жива");
        assert!(!s.own_comment("MAC_stale", None), "недельная марка срезана");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn seen_cursor_belongs_to_slot_and_session_not_row() {
        // #2016: вердикт, сдвинувший курсор ревьюера, остаётся в хвосте
        // дев-слота; смена сессии слота возвращает ему недочитанное.
        let dir = std::env::temp_dir().join(format!("uwuwu-state-seen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        {
            let s = store(path.clone());
            // Слот без парной записи не наследует курсор другого слота —
            // иначе вердикт снова пропадёт при пустом хвосте.
            assert!(
                s.last_comment_id_for("Задачи uwuwu", 7, Slot::Dev, "ses_dev")
                    .is_none(),
                "курсор нового слота пуст до первой доставки"
            );
            s.set_last_comment_id_for("Задачи uwuwu", 7, Slot::ResultReview, "ses_rev", "verdict");
            s.mark_status_entry("Задачи uwuwu", 7, 1500);
            TickStateStore::save(&s).unwrap();
            assert_eq!(
                s.last_comment_id_for("Задачи uwuwu", 7, Slot::ResultReview, "ses_rev")
                    .as_deref(),
                Some("verdict")
            );
            assert!(
                s.last_comment_id_for("Задачи uwuwu", 7, Slot::Dev, "ses_dev")
                    .is_none(),
                "чужой слот не наследует курсор автора"
            );
            assert!(
                s.last_comment_id_for("Задачи uwuwu", 7, Slot::ResultReview, "ses_rev_new")
                    .is_none(),
                "смена держателя сбрасывает курсор слота"
            );
        }
        let s = store(path.clone());
        assert_eq!(
            s.last_comment_id_for("Задачи uwuwu", 7, Slot::ResultReview, "ses_rev")
                .as_deref(),
            Some("verdict"),
            "парный курсор переживает рестарт"
        );
        assert_eq!(
            s.status_entry_ms("Задачи uwuwu", 7),
            Some(1500),
            "вход в статус — факт носителя"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_file_is_fresh_state() {
        let s = store(PathBuf::from("/nonexistent/uwuwu/x.json"));
        assert!(s.last_comment_id_for("b", 1, Slot::Dev, "ses_x").is_none());
    }

    #[test]
    fn review_rounds_persist_across_restart() {
        // #1311: счётчик подряд request_changes переживает рестарт сервера —
        // иначе любой рестарт обнулял бы стоп-кран ревью-цикла (урок ADR-107)
        let dir = std::env::temp_dir().join(format!("uwuwu-state-rr-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        {
            let s = store(path.clone());
            s.set_review_rounds("Задачи uwuwu", 901, 3);
            s.set_review_rounds("Задачи uwuwu", 902, 0);
            TickStateStore::save(&s).unwrap();
        }
        let s = store(path.clone());
        assert_eq!(
            s.review_rounds("Задачи uwuwu", 901),
            3,
            "счётчик переживает рестарт"
        );
        assert_eq!(
            s.review_rounds("Задачи uwuwu", 902),
            0,
            "явный ноль (сброс) не превращается в отсутствие ключа"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn review_rounds_gc_caps_the_map() {
        // #1311: GC-кап [pipeline] state_cap в save_now — карта счётчиков не растёт вечно
        // (сиблинг-семантика spawn_loops/own_comments); срез — старейший
        // ключ (BTreeMap-порядок)
        let dir = std::env::temp_dir().join(format!("uwuwu-state-rr-gc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let s = store(path.clone());
        for n in 1..=5001u64 {
            s.set_review_rounds("B", n, 7);
        }
        TickStateStore::save(&s).unwrap();
        let s = store(path);
        assert_eq!(s.review_rounds("B", 5001), 7, "свежий ключ жив");
        assert_eq!(s.review_rounds("B", 1), 0, "старейший ключ срезан капом");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn review_verdicts_roundtrip_clear_and_persist() {
        // #1837: отложенный вердикт переживает рестарт (окно «правка → save
        // конца тика» — единственная честная потеря, см. отчёт задачи);
        // None стирает ключ, а не хранит пустоту; ключ значения — на типе
        // домена (ReviewVerdict::key), читается через parse
        let dir = std::env::temp_dir().join(format!("uwuwu-state-rv-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        {
            let s = store(path.clone());
            s.set_review_verdict(
                "Задачи uwuwu",
                901,
                Some(uwuwu_domain::ReviewVerdict::Approve),
            );
            s.set_review_verdict(
                "Задачи uwuwu",
                902,
                Some(uwuwu_domain::ReviewVerdict::RequestChanges),
            );
            s.set_review_verdict("Задачи uwuwu", 902, None);
            TickStateStore::save(&s).unwrap();
        }
        let s = store(path);
        assert_eq!(
            TickStateStore::review_verdict(&s, "Задачи uwuwu", 901),
            Some(uwuwu_domain::ReviewVerdict::Approve),
            "вердикт переживает рестарт"
        );
        assert_eq!(
            TickStateStore::review_verdict(&s, "Задачи uwuwu", 902),
            None,
            "стирание — отсутствие ключа, не пустое значение"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn review_verdicts_gc_caps_the_map() {
        // #1837: тот же GC-кап [pipeline] state_cap, что у карты счётчиков
        let dir = std::env::temp_dir().join(format!("uwuwu-state-rv-gc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let s = store(path.clone());
        for n in 1..=5001u64 {
            s.set_review_verdict("B", n, Some(uwuwu_domain::ReviewVerdict::Approve));
        }
        TickStateStore::save(&s).unwrap();
        let s = store(path);
        assert_eq!(
            TickStateStore::review_verdict(&s, "B", 5001),
            Some(uwuwu_domain::ReviewVerdict::Approve),
            "свежий ключ жив"
        );
        assert_eq!(
            TickStateStore::review_verdict(&s, "B", 1),
            None,
            "старейший ключ срезан капом"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn corrupt_state_preserved_and_starts_empty() {
        // #1517: битый state.json — громкий старт с пустым state, улика
        // рядом со штампом; старые улики сносятся (удержание одной).
        let dir = std::env::temp_dir().join(format!("uwuwu-corrupt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        std::fs::write(&path, "{ не json").unwrap();
        std::fs::write(dir.join("state.json.corrupt-1"), "старая улика").unwrap();
        let s = store_at(path.clone(), 5_000);
        assert_eq!(
            CronStateStore::cron_row(&s, "любой"),
            CronRow::default(),
            "битый файл — старт с пустым state"
        );
        assert!(
            dir.join("state.json.corrupt-5").exists(),
            "улика сохранена со штампом (now_ms/1000)"
        );
        assert!(
            !dir.join("state.json.corrupt-1").exists(),
            "старая улика снесена"
        );
        // после сброса запись работает штатно
        CronStateStore::set_cron_row(&s, "x", CronRow::default());
        TickStateStore::save(&s).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        serde_json::from_str::<serde_json::Value>(&raw).expect("файл снова валиден");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn binary_garbage_state_is_loud_corruption_not_quiet_start() {
        // #1517 (ревью Common): невалидный UTF-8 — реалистичный режим
        // порчи (усечённая запись/сбой тома); чтение в bytes доходит до
        // парсера → громкая коррупция + улика, не тихий пустой старт.
        let dir = std::env::temp_dir().join(format!("uwuwu-binary-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        std::fs::write(&path, [0xFF, 0xFE, 0x00, 0xC3, 0x28, 0x7B]).unwrap();
        let s = store_at(path.clone(), 9_000);
        assert_eq!(CronStateStore::cron_row(&s, "x"), CronRow::default());
        assert!(
            dir.join("state.json.corrupt-9").exists(),
            "бинарный мусор сохранён уликой"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_state_file_starts_quietly() {
        // Нет файла — первый старт, тихо и без улик.
        let dir = std::env::temp_dir().join(format!("uwuwu-missing-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let s = store_at(path.clone(), 1_000);
        assert_eq!(CronStateStore::cron_row(&s, "x"), CronRow::default());
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains("corrupt"))
            .collect();
        assert!(leftovers.is_empty(), "улик нет: {leftovers:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn concurrent_saves_leave_valid_file() {
        // #1517: save из разных тасков (тик-сайдкары × бот-раннеры)
        // сериализован мьютексом — файл после гонки валиден, tmp один.
        let dir = std::env::temp_dir().join(format!("uwuwu-race-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let s = Arc::new(store(path.clone()));
        let handles: Vec<_> = (0..8)
            .map(|n| {
                let s = s.clone();
                std::thread::spawn(move || {
                    for i in 0..20 {
                        CronStateStore::set_cron_row(
                            &*s,
                            &format!("cron-{n}"),
                            CronRow {
                                last_fire_ms: Some((n * 100 + i) as u64),
                                ..CronRow::default()
                            },
                        );
                        CronStateStore::save(&*s).unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let raw = std::fs::read_to_string(&path).unwrap();
        serde_json::from_str::<serde_json::Value>(&raw).expect("state.json валиден после гонки");
        assert_eq!(
            CronStateStore::cron_row(&*s, "cron-7").last_fire_ms,
            Some(719)
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn master_role_reverse_lookup_project_first_then_unique() {
        // #2605: обратный резолв сессии в роль для штампа автора.
        use uwuwu_usecase::MasterRoleLookup as Lookup;
        let dir = std::env::temp_dir().join(format!("uwuwu-state-rev-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = store(dir.join("state.json"));
        s.set_master_binding("analyst", "aaa", "ses_both", "m", "/c");
        s.set_master_binding("analyst-reviewer", "bbb", "ses_both", "m", "/c");
        s.set_master_binding("analyst", "ccc", "ses_solo", "m", "/c");
        assert_eq!(
            s.master_role_of_session("ses_both", Some("aaa")),
            Lookup::Found("analyst".into()),
            "проект строки в приоритете"
        );
        assert_eq!(
            s.master_role_of_session("ses_both", None),
            Lookup::Ambiguous,
            "две роли без проекта — неоднозначность"
        );
        assert_eq!(
            s.master_role_of_session("ses_solo", None),
            Lookup::Found("analyst".into())
        );
        assert_eq!(
            s.master_role_of_session("ses_nobody", None),
            Lookup::NotFound
        );
        s.link_dreamer_session("ses_src", "ses_dream");
        assert!(s.is_dreamer_session("ses_dream"));
        assert!(!s.is_dreamer_session("ses_src"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn master_binding_persists_across_restart_and_prunes_orphans() {
        // #1634 (тестер-пин, интеграция): привязка роль:проект и метка
        // компакта — факты носителя (не процесса): переживают рестарт;
        // prune сносит только сирот своей роли.
        let dir = std::env::temp_dir().join(format!("uwuwu-state-master-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        {
            let s = store(path.clone());
            s.set_master_binding(
                "analyst-reviewer",
                "uwuwu",
                "ses_live",
                "zai-coding-plan/glm-5.4#high",
                "/tmp/checkout",
            );
            s.set_master_compact_ms("analyst-reviewer", "uwuwu", 123_456);
            s.set_master_binding("analyst-reviewer", "gone", "ses_gone", "m", "/c");
            s.set_master_binding("analyst", "gone", "ses_a", "m", "/c");
            TickStateStore::save(&s).unwrap();
        }
        let s = store(path.clone());
        assert_eq!(
            s.master_binding("analyst-reviewer", "uwuwu"),
            Some((
                "ses_live".to_string(),
                "zai-coding-plan/glm-5.4#high".to_string(),
                "/tmp/checkout".into()
            )),
            "рестарт восстанавливает тройку привязки"
        );
        assert_eq!(
            s.master_compact_ms("analyst-reviewer", "uwuwu"),
            123_456,
            "метка компакта переживает рестарт"
        );
        assert_eq!(
            s.master_compact_ms("analyst-reviewer", "нет-такой"),
            0,
            "нет записи — метка ноль"
        );
        let mut live = std::collections::HashSet::new();
        live.insert("uwuwu".to_string());
        assert!(
            s.prune_master_role("analyst-reviewer", &live),
            "сирота есть — prune докладывает"
        );
        assert!(
            !s.prune_master_role("analyst-reviewer", &live),
            "второй проход чист — prune молчит"
        );
        TickStateStore::save(&s).unwrap();
        let s = store(path.clone());
        assert_eq!(
            s.master_binding("analyst-reviewer", "gone"),
            None,
            "сирота своей роли снесена"
        );
        assert!(
            s.master_binding("analyst-reviewer", "uwuwu").is_some(),
            "живой проект цел"
        );
        assert!(
            s.master_binding("analyst", "gone").is_some(),
            "чужая роль не тронута"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn master_binding_reads_legacy_file_without_section() {
        // #1634: state.json, записанный до мастер-привязок (без master),
        // читается — serde-дефолт пустой карты, рестарт не падает.
        let dir = std::env::temp_dir().join(format!("uwuwu-state-mlegacy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        std::fs::write(&path, r#"{"rows":{}}"#).unwrap();
        let s = store(path.clone());
        assert_eq!(
            s.master_binding("analyst-reviewer", "uwuwu"),
            None,
            "легаси-файл — привязок нет"
        );
        assert_eq!(s.master_compact_ms("analyst-reviewer", "uwuwu"), 0);
        s.set_master_binding("analyst-reviewer", "uwuwu", "ses_1", "m", "/c");
        TickStateStore::save(&s).unwrap();
        let s = store(path.clone());
        assert!(
            s.master_binding("analyst-reviewer", "uwuwu").is_some(),
            "привязка доезжает после легаси-чтения"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    fn question_record(qid: &str, asked_ms: u64, open: bool) -> QuestionRecord {
        let state = if open {
            uwuwu_usecase::QuestionStateWire::Queued {
                target: "ses_t".into(),
            }
        } else {
            uwuwu_usecase::QuestionStateWire::Answered {
                comment_id: "c_a".into(),
                by: "role".into(),
                at: asked_ms,
            }
        };
        QuestionRecord {
            qid: qid.into(),
            role: "tester".into(),
            comment_id: "c_q".into(),
            asked_ms,
            round_status: "Testing".into(),
            asker_session: "ses_asker".into(),
            asker_executor: "default".into(),
            complexity: "regular".into(),
            priority: "medium".into(),
            state,
            target_was_holder: false,
            // Закрытый вопрос с доставленной обратной ногой — кандидат GC.
            answer_notified: !open,
            answer_undelivered: false,
        }
    }

    #[test]
    fn mutate_question_keeps_the_state_when_the_transition_is_refused() {
        let dir = std::env::temp_dir().join(format!("uwuwu-mutate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = store_at(dir.join("state.json"), 1_000);
        s.append_question("B", 7, question_record("q-1", 100, true));

        // Роль ответила в окне промпта доставки: ответ применяется.
        let answered = s.mutate_question(
            "B",
            7,
            "q-1",
            Box::new(|rec| {
                let next = rec
                    .state()
                    .answer("c_a", uwuwu_domain::AnswerBy::Role, 150)?;
                rec.set_state(next);
                Ok(())
            }),
        );
        assert!(matches!(answered, Ok(Some(_))), "ответ применён");

        // Доставка приходит следом: состояние уже не открыто — отказ,
        // запись остаётся ответом (ядро правки Common-2).
        let refused = s.mutate_question(
            "B",
            7,
            "q-1",
            Box::new(|rec| {
                if !rec.is_open() {
                    return Err(uwuwu_domain::TransitionError::Closed);
                }
                let next = rec
                    .state()
                    .deliver(5)
                    .map_err(|_| uwuwu_domain::TransitionError::NotQueued)?;
                rec.set_state(next);
                Ok(())
            }),
        );
        assert_eq!(refused, Err(uwuwu_domain::TransitionError::Closed));
        assert!(
            matches!(
                s.questions("B", 7)[0].state,
                uwuwu_usecase::QuestionStateWire::Answered { .. }
            ),
            "отказ перехода запись не трогает"
        );

        let missing = s.mutate_question("B", 7, "q-9", Box::new(|_| Ok(())));
        assert_eq!(missing, Ok(None), "нет записи — честный None");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn asker_awaits_sees_an_open_question_on_any_row() {
        let dir = std::env::temp_dir().join(format!("uwuwu-awaits-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = store_at(dir.join("state.json"), 1_000);
        // Сценарий инцидента: вопрос роли ЧУЖОЙ строки — ожидание его
        // собственной строки, пинг подавлен (#2007, Common-1). Ключ —
        // сессия спрашивающего, поэтому ожидание видят все его строки.
        s.append_question("B", 8, question_record("q-1", 100, true));
        s.append_question("B", 9, question_record("q-2", 100, true));
        assert!(s.asker_awaits("ses_asker"));
        assert!(!s.asker_awaits("ses_other"));
        // Закрытие одной строки ожидание другой не снимает.
        close_question(&s, "B", 8, "q-1");
        assert!(s.asker_awaits("ses_asker"), "открыт вопрос другой строки");
        // Оба вопроса закрыты — ожидание снято.
        close_question(&s, "B", 9, "q-2");
        assert!(!s.asker_awaits("ses_asker"), "все вопросы закрыты");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Закрыть вопрос через мутатор store — тот же путь, что у `task_answer`
    /// (прямая правка `state.lock()` обходила бы контракт перехода).
    fn close_question(s: &StateStore, board: &str, number: u64, qid: &str) {
        let closed = s.mutate_question(
            board,
            number,
            qid,
            Box::new(|rec| {
                let next = rec
                    .state()
                    .answer("c_a", uwuwu_domain::AnswerBy::Role, 150)?;
                rec.set_state(next);
                rec.answer_notified = true;
                Ok(())
            }),
        );
        assert!(matches!(closed, Ok(Some(_))), "вопрос {qid} закрыт");
    }

    #[test]
    fn take_and_release_question_cap_move_the_pair_counter_atomically() {
        let dir = std::env::temp_dir().join(format!("uwuwu-cap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = store_at(dir.join("state.json"), 1_000);
        assert_eq!(s.take_question_cap("B", 7, "tester", "Testing", 3), Some(2));
        assert_eq!(s.take_question_cap("B", 7, "tester", "Testing", 3), Some(1));
        assert_eq!(s.take_question_cap("B", 7, "tester", "Testing", 3), Some(0));
        assert_eq!(
            s.take_question_cap("B", 7, "tester", "Testing", 3),
            None,
            "кап пары исчерпан"
        );
        // Неудачный пост возвращает слот, следующий вопрос проходит.
        s.release_question_cap("B", 7, "tester", "Testing");
        assert_eq!(s.take_question_cap("B", 7, "tester", "Testing", 3), Some(0));
        // Смена раунда начинает счёт заново; чужой раунд не сбрасывается.
        assert_eq!(s.take_question_cap("B", 7, "tester", "Review", 3), Some(2));
        assert_eq!(
            s.question_cap("B", 7, "tester"),
            Some(("Review".to_string(), 1))
        );
        s.release_question_cap("B", 7, "tester", "Testing");
        assert_eq!(
            s.question_cap("B", 7, "tester"),
            Some(("Review".to_string(), 1)),
            "возврат чужого раунда счёт не трогает"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn prune_questions_keeps_open_ones_and_drops_rows_off_the_board() {
        let dir = std::env::temp_dir().join(format!("uwuwu-prune-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        // «Сейчас» далеко за горизонтом закрытых записей (TTL + сутки).
        let s = store_at(path, 10 * 24 * 60 * 60 * 1000);
        s.append_question("B", 7, question_record("q-1", 0, true));
        s.append_question("B", 7, question_record("q-2", 0, false));
        s.append_question("B", 9, question_record("q-3", 0, true));
        s.set_question_cap("B", 7, "tester", "Testing", 2);
        s.set_question_cap("B", 9, "tester", "Testing", 1);
        s.next_qid("B", 7);
        s.next_qid("B", 9);
        s.mark_addressed_comment("B", 7, "c_q");
        s.mark_addressed_comment("B", 9, "c_q");

        let live: std::collections::HashSet<String> = ["B:7".to_string()].into_iter().collect();
        s.prune_questions(&live);

        let kept = s.questions("B", 7);
        assert_eq!(kept.len(), 1, "открытый вопрос строки с доски жив");
        assert_eq!(kept[0].qid, "q-1");
        assert!(s.questions("B", 9).is_empty(), "строка ушла с доски");
        assert!(
            s.question_cap("B", 9, "tester").is_none(),
            "кап ушедшей строки снят"
        );
        assert!(
            s.question_cap("B", 7, "tester").is_some(),
            "кап живой строки цел"
        );
        assert_eq!(s.next_qid("B", 9), 1, "нумерация ушедшей строки сброшена");
        assert!(!s.addressed_comment("B", 9, "c_q"), "индекс ушедшей снят");
        assert!(
            s.addressed_comment("B", 7, "c_q"),
            "индекс живой строки цел"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
