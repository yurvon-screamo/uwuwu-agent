//! Фейки портов тика и модельные хелперы.

use crate::error::{UsecaseError, UsecaseResult};
use crate::ports::{
    AgentSessionGateway, Clock, CommentRef, DreamerMark, Liveness, MasterRoleLookup, PrGateway,
    PrProbe, PrState, QuotaProbe, SessionSpec, TaskBoardRepo, TaskDream, TaskDreamerStore,
    TickStateStore,
};
use async_trait::async_trait;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use uwuwu_domain::{Agent, Slot, Status, Task, TaskFields, UtcMinute};

/// Читаемая метка модели для журналов фейка и пинов (#1923 ревью Low-4):
/// `provider/id#variant`, вариант по умолчанию — "default", не Debug Option.
pub(super) fn model_label(model: &uwuwu_domain::SpawnModel) -> String {
    format!(
        "{}/{}#{}",
        model.model.provider(),
        model.model.id(),
        model.variant.as_deref().unwrap_or("default")
    )
}

pub(super) struct FakeBoard {
    /// Mutex — тест-хореографии волн (#1412) добавляют строки между тиками
    /// (кандидаты приходят волнами, как ночные волны конвейера).
    pub(super) rows: std::sync::Mutex<Vec<Task>>,
    pub(super) log: Mutex<Vec<String>>,

    /// Журнал комментов задач (будильник-сценарии: latest_comments).
    pub(super) comments: Vec<CommentRef>,

    /// Отказ enrichment (issue_fields) — skip-строка тика (#1163).
    pub(super) fields_fails: bool,

    /// Отказ set_session (записи ячейки) — сирота-зачистка (#1163).
    pub(super) set_session_fails: bool,

    /// Отказ set_pr (дозаполнения canonical PR-ячейки) — bounce без
    /// мержа (#1519).
    pub(super) set_pr_fails: AtomicBool,

    /// Отказ clear_session (снятия ячейки) — краш-окно гашения (#1412).
    pub(super) clear_session_fails: AtomicBool,

    /// Отказ set_status (эскалационный ретрай: счётчик стоит на капе —
    /// #1311, ревью L2).
    pub(super) status_fails: AtomicBool,
    /// Отказ чтения хвоста комментов (проба отказа raw_tail границы дева).
    pub(super) comments_fails: AtomicBool,

    /// Отказ post_comment (#1933): гард пары не доставил объяснение —
    /// строка не снимается с тика и обслуживается обычным путём.
    pub(super) comment_fails: AtomicBool,
}

#[async_trait]
impl TaskBoardRepo for FakeBoard {
    async fn read_board(&self, _board: &str) -> UsecaseResult<Vec<Task>> {
        Ok(self.rows.lock().unwrap().clone())
    }
    async fn set_status(
        &self,
        _b: &str,
        n: u64,
        s: Status,
    ) -> UsecaseResult<crate::ports::StatusDelivery> {
        if self.status_fails.load(Ordering::Relaxed) {
            return Err(UsecaseError::Session("set_status недоступен (мок)".into()));
        }
        self.log.lock().unwrap().push(format!("status#{n}={s:?}"));
        Ok(crate::ports::StatusDelivery::Confirmed {
            actual: crate::naming::status_name(s).to_string(),
        })
    }
    async fn row_status(&self, _b: &str, n: u64) -> UsecaseResult<Option<Status>> {
        Ok(self
            .rows
            .lock()
            .unwrap()
            .iter()
            .find(|t| t.number() == n)
            .map(|t| t.status()))
    }
    async fn row_exists(&self, _b: &str, n: u64) -> UsecaseResult<bool> {
        Ok(self.rows.lock().unwrap().iter().any(|t| t.number() == n))
    }
    async fn set_session(&self, _b: &str, n: u64, _slot: Slot, s: &str) -> UsecaseResult<()> {
        if self.set_session_fails {
            return Err(UsecaseError::Session("set_session недоступен (мок)".into()));
        }
        self.log.lock().unwrap().push(format!("session#{n}={s}"));
        Ok(())
    }
    async fn set_branch(
        &self,
        _b: &str,
        n: u64,
        branch: &uwuwu_domain::BranchName,
    ) -> UsecaseResult<()> {
        self.log
            .lock()
            .unwrap()
            .push(format!("branch#{n}={}", branch.as_str()));
        Ok(())
    }
    async fn set_pr(&self, _b: &str, n: u64, pr_url: &uwuwu_domain::PrUrl) -> UsecaseResult<()> {
        if self.set_pr_fails.load(Ordering::Relaxed) {
            return Err(UsecaseError::Session("set_pr недоступен (мок)".into()));
        }
        self.log
            .lock()
            .unwrap()
            .push(format!("pr#{n}={}", pr_url.as_str()));
        Ok(())
    }
    async fn set_board_cells(
        &self,
        _b: &str,
        _n: u64,
        _p: Option<&str>,
        _a: Option<bool>,
        _d: Option<bool>,
        _f: Option<&str>,
        _c: Option<&str>,
    ) -> UsecaseResult<()> {
        Ok(())
    }

    async fn clear_session(&self, _b: &str, n: u64, slot: Slot) -> UsecaseResult<()> {
        if self.clear_session_fails.load(Ordering::Relaxed) {
            return Err(UsecaseError::Session(
                "clear_session недоступен (мок)".into(),
            ));
        }
        self.log
            .lock()
            .unwrap()
            .push(format!("clear#{n}={:?}", slot));
        Ok(())
    }
    async fn issue_fields(&self, n: u64) -> UsecaseResult<uwuwu_domain::TaskFields> {
        // Отказ enrichment (#1163): строка тиком пропускается
        if self.fields_fails {
            return Err(UsecaseError::Session("fields недоступны (мок)".into()));
        }

        // enrichment-фейк: поля несут строки (как настоящий hub из REST)
        Ok(self
            .rows
            .lock()
            .unwrap()
            .iter()
            .find(|t| t.number() == n)
            .map(|t| {
                let mut f = TaskFields::default();
                for slot in [
                    Slot::Dev,
                    Slot::Design,
                    Slot::PlanReview,
                    Slot::ResultReview,
                    Slot::Test,
                    Slot::TestReview,
                ] {
                    if let Some(s) = t.session_of(slot) {
                        f.set_session(slot, uwuwu_domain::SessionRef::parse(s).unwrap());
                    }
                }
                let mut f = f.clone();

                // VCS тоже переносим (как настоящий hub: Branch/PR-поля issue)
                if let Some(b) = t.branch().cloned() {
                    f.set_branch(b);
                }
                if let Some(p) = t.pr().cloned() {
                    // зеркально мапперу носителя (#1155): ветка есть —
                    // кодовый PullRequest, нет — безветочный артефакт
                    if f.branch().is_some() {
                        let _ = f.open_pr(p);
                    } else {
                        f.set_artifact(p);
                    }
                }

                // direct тоже переносим (#1616): apply_fields перезаписывает
                // флаг безусловно — фейк без него молча сбрасывал бы
                // set_direct снапшота на каждом enrichment
                f.set_direct(t.direct());

                // сложность (#1689): REST-носитель каноничен, как и у direct —
                // без неё apply_fields сбрасывал бы сдвиг на каждом тике
                f.set_complexity(t.complexity());

                // глубина (#2163, было fact_track #1933): тот же канонический
                // путь, что у direct — фейк без переноса сбрасывал бы
                // значение пары на каждом тике
                f.set_depth(t.depth());

                // приоритет (#2225): без переноса answer-лега читает Empty
                // вместо живого High — high-bypass в пике не срабатывал
                f.set_priority(t.priority());
                f
            })
            .unwrap_or_default())
    }
    async fn post_comment(&self, n: u64, body: &str) -> UsecaseResult<crate::ports::PostedComment> {
        if self.comment_fails.load(Ordering::Relaxed) {
            return Err(UsecaseError::Session(
                "post_comment недоступен (мок)".into(),
            ));
        }
        let mut log = self.log.lock().unwrap();
        let id = format!("posted-{}", log.len() + 1);
        log.push(format!("comment#{n}={body}"));
        Ok(crate::ports::PostedComment {
            node_id: id,
            ..Default::default()
        })
    }
    async fn close_issue(&self, n: u64) -> UsecaseResult<()> {
        self.log.lock().unwrap().push(format!("close#{n}"));
        Ok(())
    }
    async fn latest_comments(&self, _n: u64) -> UsecaseResult<Vec<CommentRef>> {
        if self.comments_fails.load(Ordering::Relaxed) {
            return Err(UsecaseError::Session(
                "latest_comments недоступен (мок)".into(),
            ));
        }
        Ok(self.comments.clone())
    }
    async fn read_issue(&self, _b: &str, n: u64) -> UsecaseResult<crate::ports::IssueView> {
        let task = self
            .rows
            .lock()
            .unwrap()
            .iter()
            .find(|t| t.number() == n)
            .cloned()
            .unwrap_or_else(|| Task::new(n, String::new(), Status::Empty));
        Ok(crate::ports::IssueView {
            task,
            body: String::new(),
            statement: String::new(),
            result: String::new(),
            comments: vec![],
            comments_total: None,
        })
    }
    async fn create_issue(
        &self,
        _b: &str,
        _p: &str,
        title: &str,
        _body: &str,
        _kind: Option<&str>,
    ) -> UsecaseResult<u64> {
        let n = self.rows.lock().unwrap().len() as u64 + 100;
        self.log.lock().unwrap().push(format!("create:{title}"));
        Ok(n)
    }
    async fn set_issue_type(&self, _n: u64, _kind: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn rename_issue(&self, _n: u64, _t: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn patch_cells(&self, n: u64, _m: crate::ports::FmMutator) -> UsecaseResult<()> {
        self.log.lock().unwrap().push(format!("cells#{n}"));
        Ok(())
    }
    async fn close_issue_ext(&self, n: u64, _np: bool) -> UsecaseResult<()> {
        self.log.lock().unwrap().push(format!("close_ext#{n}"));
        Ok(())
    }
    async fn archive_row(&self, _b: &str, _n: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn issues_with_title(&self, _title: &str) -> UsecaseResult<Vec<u64>> {
        Ok(Vec::new())
    }
    async fn replace_body(&self, n: u64, _b: &str) -> UsecaseResult<()> {
        self.log.lock().unwrap().push(format!("body#{n}"));
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct FakeSessions {
    pub(super) prompts: Mutex<Vec<String>>,
    pub(super) spawned: Mutex<Vec<String>>,

    /// ms последней активности любой сессии (сталл-детект/wake-тесты);
    /// None — активность недоступна (fail-open own-теста #1204).
    pub(super) activity_ms: Option<u64>,

    /// компакция двигает активность сессии мимо свежего вердикта —
    /// геометрия реального исполнителя (ход саммари), #1993
    pub(super) compacted_activity_ms: AtomicU64,

    /// Id мёртвых сессий (liveness-сценарии кик-разморозки/респавна).
    pub(super) dead_sessions: Mutex<Vec<String>>,

    /// Недоступность list_sessions (fallback-сценарий CUP-подсчёта).
    pub(super) list_fails: bool,

    /// Последнее сообщение сессии — финальный ответ агента (idle).
    pub(super) idle_reply: bool,

    /// спеки созданных сессий (агент/директория — для ассертов)
    pub(super) specs: Mutex<Vec<SessionSpec>>,

    /// Живые сессии исполнителя — слепки для second source (#1163):
    /// синтетические роли аналитики и матрица гарда (директория/финал/след).
    pub(super) live: Mutex<Vec<LiveSighting>>,

    /// Сессии с ходом в полёте (busy по union-скану, #1231).
    pub(super) busy_ids: Mutex<Vec<String>>,

    /// Синтетические записи union-скана (регрессы busy-учёта: сессии 2+
    /// хода, непайплайн-агенты) — попадают в список как есть.
    pub(super) extra: Mutex<Vec<crate::ports::SessionInfo>>,

    /// Отказ префлайта MCP на не-bootstrap create (#2519): create
    /// возвращает McpPreflight до записи спека/спавна (сессия не
    /// создавалась — симуляция декоратора ветки A).
    pub(super) create_preflight_fails: AtomicBool,

    /// Отказ prompt (сирота спавна #1163).
    pub(super) prompt_fails: bool,

    /// Остаток 429-отказов prompt (#2739): каждый prompt при счётчике
    /// >0 декрементит его и возвращает HTTP 429.
    pub(super) prompt_rate_limited_times: AtomicU64,

    /// Сессии, доставка в которые отклоняется 404 (dead-session #1288).
    pub(super) prompt_lost: Mutex<Vec<String>>,

    /// 404 на доставку в ЛЮБУЮ сессию (T2: свежие сессии респавна тоже).
    pub(super) prompt_lost_all: bool,

    /// Журнал удалений сессий (ассерты сирота-зачистки).
    pub(super) deleted: Mutex<Vec<String>>,

    /// Сессии с недостоверной пробой активности (Err) — срез честности
    /// пробы #1281: изоляция построчная, вердикт тишины не выдаётся.
    pub(super) activity_fails_sessions: Mutex<Vec<String>>,

    /// Гейт недоступен целиком (окно заглушки/рестарт) — liveness Unknown
    /// на все сессии (#1281 срез 4: эскалация по недостоверной пробе).
    pub(super) liveness_unknown: bool,

    /// Unknown точечно по сессиям (#1661): соседняя привязка остаётся живой.
    pub(super) unknown_sessions: Mutex<Vec<String>>,

    /// Журнал абортов сессий (преемпшен #1259).
    pub(super) aborted: Mutex<Vec<String>>,

    /// Актуализации модели живой сессии (#1923): "session|provider/id#variant".
    pub(super) switched_models: Mutex<Vec<String>>,

    /// Единый журнал порядка wakeup-операций (#1923): switch-model до prompt.
    pub(super) wake_events: Mutex<Vec<String>>,

    /// Отказ смены модели (ревью Low-3): тик не шлёт промпт и не пишет seen.
    pub(super) switch_model_fails: AtomicBool,
    /// Отказ пина агента слота на границе дева (#1993).
    pub(super) agent_pin_fails: AtomicBool,

    /// Модель уже совпадала (ревью раунд 2 Low-2): адаптер вернул Ok(false).
    pub(super) switch_model_unchanged: bool,

    /// Журнал пинов агента слота (#1300): `{session}|{agent}`.
    pub(super) switched: Mutex<Vec<String>>,

    /// Отказ abort_session (гашение не удалось — кандидат остаётся held).
    pub(super) abort_fails: AtomicBool,

    /// Бюджетная проба spawn_allowed (false — преемпшен не начинается).
    pub(super) spawn_probe: AtomicBool,

    /// Занятость окна контекста по сессиям (#1634): session -> pct.
    pub(super) usage: Mutex<std::collections::BTreeMap<String, f64>>,

    /// Сессии с отказом пробы занятости (#1661): Err вместо pct.
    pub(super) usage_fails_sessions: Mutex<Vec<String>>,

    /// Отказ нативной адмиссии compact_session (#1661): метка уже стоит,
    /// POST упал — ретрай гасится коулдауном.
    pub(super) compact_fails: bool,

    /// Замер «метка ДО POST» (#1661): в момент compact_session читаем
    /// коулдаун из состояния — иначе перенос метки после POST не виден.
    pub(super) compact_mark_probe: Option<(Arc<dyn TickStateStore>, &'static str, &'static str)>,
    pub(super) compact_mark_at_post: Mutex<Vec<u64>>,

    /// Журнал нативных компактов (#1626 re-entry + #1634 compact_pass).
    pub(super) compacted: Mutex<Vec<String>>,

    /// Маркер незавершённой компакции (#1857): ms создания running-
    /// compaction-сообщения журнала — проба сталл-гейта компакции.
    /// None — маркера нет (старая механика без изменений). Mutex —
    /// двухфазные сцены «маркер появился/исчез» (прецедент FakeQuota).
    pub(super) compaction_ms: Mutex<Option<u64>>,

    /// Отказ пробы маркера компакции (Err — срез честности #1281:
    /// вердикт тишины недостоверен, сталл-проход откладывается).
    /// AtomicBool — флип в двухфазных сценах (прецедент abort_fails).
    pub(super) compaction_fails: AtomicBool,

    /// Счётчик вызовов пробы маркера (#1857, ревью Common-1): контракт
    /// «проба живёт только на сталл-решении» — гейт за порогами тишины
    /// и интервалом раунда; лишний вызов = HTTP-зов на каждую строку
    /// каждый тик (прецедент FakeQuota.calls).
    pub(super) compaction_calls: std::sync::atomic::AtomicUsize,

    /// Возраст старейшего running-джоба сессии, мс (#1823): None —
    /// джобов нет; Some(age) — живой фон. jobs_err_sessions — точечный
    /// Err пробы (деградация к прежней механике).
    pub(super) background_busy_age: Option<u64>,
    pub(super) jobs_err_sessions: Mutex<Vec<String>>,

    /// Счётчик вызовов пробы живых джобов (#1823, ревью Common-1):
    /// контракт «проба живёт только на сталл-решении» — гейт за порогами
    /// тишины и интервалом раунда; лишний вызов = HTTP-зов на каждую
    /// строку каждый тик (прецедент compaction_calls #1857).
    pub(super) jobs_calls: std::sync::atomic::AtomicUsize,

    /// Возраст джоба конкретной сессии (#2150): точечная проба для пина
    /// «первый кандидат удержан — взять второго». Общий `background_busy_age`
    /// остаётся для сталл-пинов.
    pub(super) background_busy_by_session: Mutex<std::collections::HashMap<String, u64>>,

    /// Переопределение хвоста assistant-сообщения (#2150): реальная форма
    /// `finish="tool-calls"` при ходе с тулой; None — старый `idle_reply`.
    pub(super) assistant_reply: Mutex<Option<crate::ports::AssistantReply>>,

    /// Проба терминального хода (#2793): значение `last_turn_probe`;
    /// None — терминальной ошибки нет (парковка как прежде).
    pub(super) turn_probe: Mutex<Option<crate::ports::TurnProbe>>,
    /// Отказ пробы хода (Err — `ProbeFailed` эскалации, #2793).
    pub(super) turn_probe_fails: AtomicBool,
    /// Счётчик вызовов пробы хода (#2793): контракт «проба живёт только
    /// на эскалации» — до исчерпания пингов вызовов быть не должно
    /// (прецедент compaction_calls #1857).
    pub(super) turn_probe_calls: std::sync::atomic::AtomicUsize,
}

/// Слепок живой сессии в фейке: (id, agent, directory, outcome, updated).
/// total_tokens — кандидатность дримера (токены > 0 = реальная работа).
#[derive(Clone)]
pub(super) struct LiveSighting {
    pub(super) id: String,
    pub(super) agent: String,
    pub(super) directory: String,
    pub(super) outcome: String,
    pub(super) updated_ms: u64,
    pub(super) total_tokens: u64,
}

impl FakeSessions {
    pub(super) fn new() -> Self {
        Self {
            prompts: Mutex::default(),
            spawned: Mutex::default(),
            specs: Mutex::default(),
            live: Mutex::default(),
            activity_ms: Some(1000),
            compacted_activity_ms: AtomicU64::new(0),
            dead_sessions: Mutex::default(),
            list_fails: false,
            idle_reply: false,
            busy_ids: Mutex::default(),
            extra: Mutex::default(),
            create_preflight_fails: AtomicBool::new(false),
            prompt_fails: false,
            prompt_rate_limited_times: std::sync::atomic::AtomicU64::new(0),
            prompt_lost: Mutex::default(),
            prompt_lost_all: false,
            deleted: Mutex::default(),
            activity_fails_sessions: Mutex::default(),
            liveness_unknown: false,
            unknown_sessions: Mutex::default(),
            aborted: Mutex::default(),
            switched: Mutex::default(),
            abort_fails: AtomicBool::new(false),
            switched_models: Mutex::default(),
            wake_events: Mutex::default(),
            switch_model_fails: AtomicBool::new(false),
            agent_pin_fails: AtomicBool::new(false),
            switch_model_unchanged: false,
            spawn_probe: AtomicBool::new(true),
            usage: Mutex::default(),
            usage_fails_sessions: Mutex::default(),
            compact_fails: false,
            compact_mark_probe: None,
            compact_mark_at_post: Mutex::default(),

            compacted: Mutex::default(),
            compaction_ms: Mutex::default(),
            compaction_fails: AtomicBool::new(false),
            compaction_calls: std::sync::atomic::AtomicUsize::new(0),
            background_busy_age: None,
            jobs_err_sessions: Mutex::default(),
            jobs_calls: std::sync::atomic::AtomicUsize::new(0),
            background_busy_by_session: Mutex::default(),
            assistant_reply: Mutex::default(),
            turn_probe: Mutex::default(),
            turn_probe_fails: AtomicBool::new(false),
            turn_probe_calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }
    pub(super) fn with_live(agent: &str) -> Self {
        Self {
            live: Mutex::new(vec![LiveSighting {
                id: format!("ses_live_{agent}"),
                agent: agent.into(),
                directory: String::new(),
                outcome: String::new(),
                updated_ms: 0,
                total_tokens: 0,
            }]),
            ..Self::new()
        }
    }

    /// Живая сессия в env-директории строки — сценарий сироты/клейма (#1163).
    pub(super) fn with_env_session(
        id: &str,
        directory: &str,
        agent: &str,
        outcome: &str,
        updated_ms: u64,
    ) -> Self {
        Self {
            live: Mutex::new(vec![LiveSighting {
                id: id.into(),
                agent: agent.into(),
                directory: directory.into(),
                outcome: outcome.into(),
                updated_ms,
                total_tokens: 0,
            }]),
            ..Self::new()
        }
    }

    /// Завершённая сессия с финалом и токенами — дример-кандидат.
    pub(super) fn with_finished(agent: &str, outcome: &str) -> Self {
        Self {
            live: Mutex::new(vec![LiveSighting {
                id: format!("ses_live_{agent}"),
                agent: agent.into(),
                directory: String::new(),
                outcome: outcome.into(),
                updated_ms: 0,
                total_tokens: 1000,
            }]),
            ..Self::new()
        }
    }
}

#[async_trait]
impl AgentSessionGateway for FakeSessions {
    async fn create_session(&self, spec: &SessionSpec) -> UsecaseResult<String> {
        if self.create_preflight_fails.load(Ordering::SeqCst) && !spec.bootstrap {
            return Err(UsecaseError::McpPreflight(
                "uwuwu MCP needs_auth (мок префлайта #2519)".into(),
            ));
        }
        self.specs.lock().unwrap().push(spec.clone());
        let id = format!("ses_{}", self.spawned.lock().unwrap().len() + 1);
        self.spawned.lock().unwrap().push(id.clone());
        Ok(id)
    }
    async fn prompt(&self, session: &str, text: &str) -> UsecaseResult<()> {
        self.wake_events
            .lock()
            .unwrap()
            .push(format!("prompt|{session}"));
        let lost = self
            .prompt_lost
            .lock()
            .unwrap()
            .iter()
            .any(|s| s == session);
        if lost || self.prompt_lost_all {
            return Err(UsecaseError::SessionNotFound(format!(
                "prompt {session}: HTTP 404 Not Found (мок #1288)"
            )));
        }
        if self.prompt_rate_limited_times.load(Ordering::SeqCst) > 0 {
            self.prompt_rate_limited_times
                .fetch_sub(1, Ordering::SeqCst);
            return Err(UsecaseError::Session(format!(
                "prompt {session}: HTTP 429 Too Many Requests (мок #2739)"
            )));
        }
        if self.prompt_fails {
            return Err(UsecaseError::Session("prompt недоступен (мок)".into()));
        }
        self.prompts
            .lock()
            .unwrap()
            .push(format!("{session}|{text}"));
        Ok(())
    }
    async fn compact_session(&self, session: &str) -> UsecaseResult<()> {
        if let Some((state, role, project)) = &self.compact_mark_probe {
            self.compact_mark_at_post
                .lock()
                .unwrap()
                .push(state.master_compact_ms(role, project));
        }
        if self.compact_fails {
            return Err(crate::error::UsecaseError::Session(
                "compact_session недоступен (мок #1661)".into(),
            ));
        }
        self.compacted.lock().unwrap().push(session.to_string());
        self.compacted_activity_ms.fetch_max(5000, Ordering::SeqCst);
        Ok(())
    }
    async fn background_busy(&self, s: &str) -> UsecaseResult<Option<u64>> {
        self.jobs_calls.fetch_add(1, Ordering::SeqCst);
        if self
            .jobs_err_sessions
            .lock()
            .unwrap()
            .iter()
            .any(|x| x == s)
        {
            return Err(UsecaseError::Session(
                "background_busy недоступен (мок #1823)".into(),
            ));
        }
        Ok(self
            .background_busy_by_session
            .lock()
            .unwrap()
            .get(s)
            .copied()
            .or(self.background_busy_age))
    }
    async fn run_command(&self, _s: &str, _n: &str, _a: &str, _b: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn liveness(&self, s: &str) -> Liveness {
        if self.liveness_unknown || self.unknown_sessions.lock().unwrap().iter().any(|x| x == s) {
            return Liveness::Unknown;
        }
        if self.dead_sessions.lock().unwrap().iter().any(|d| d == s) {
            Liveness::Dead
        } else {
            Liveness::Alive
        }
    }
    async fn delete_session(&self, s: &str) -> UsecaseResult<()> {
        self.deleted.lock().unwrap().push(s.into());
        Ok(())
    }
    async fn abort_session(&self, s: &str) -> UsecaseResult<()> {
        if self.abort_fails.load(Ordering::SeqCst) {
            return Err(UsecaseError::Session("abort недоступен (мок)".into()));
        }
        self.aborted.lock().unwrap().push(s.into());
        Ok(())
    }
    async fn switch_agent(&self, s: &str, agent: Agent) -> UsecaseResult<()> {
        if self.agent_pin_fails.load(Ordering::SeqCst) {
            return Err(UsecaseError::Session(
                "switch_agent недоступен (мок #1993)".into(),
            ));
        }
        self.switched
            .lock()
            .unwrap()
            .push(format!("{s}|{}", crate::agent_name(agent)));
        Ok(())
    }
    async fn switch_model(&self, s: &str, model: uwuwu_domain::SpawnModel) -> UsecaseResult<bool> {
        if self.switch_model_fails.load(Ordering::SeqCst) {
            return Err(UsecaseError::Session(
                "switch_model недоступен (мок)".into(),
            ));
        }
        let target = model_label(&model);
        self.switched_models
            .lock()
            .unwrap()
            .push(format!("{s}|{target}"));
        self.wake_events
            .lock()
            .unwrap()
            .push(format!("switch-model|{s}|{target}"));
        Ok(!self.switch_model_unchanged)
    }
    fn spawn_allowed(&self) -> bool {
        self.spawn_probe.load(Ordering::SeqCst)
    }
    async fn last_activity_ms(&self, s: &str) -> UsecaseResult<Option<u64>> {
        if self
            .activity_fails_sessions
            .lock()
            .unwrap()
            .iter()
            .any(|x| x == s)
        {
            return Err(UsecaseError::Session(
                "activity probe недоступен (мок #1281)".into(),
            ));
        }
        let compacted = self.compacted_activity_ms.load(Ordering::SeqCst);
        Ok(match self.activity_ms {
            Some(ms) if compacted > ms => Some(compacted),
            other => other,
        })
    }
    async fn compaction_running_ms(&self, _s: &str) -> UsecaseResult<Option<u64>> {
        self.compaction_calls.fetch_add(1, Ordering::SeqCst);
        if self.compaction_fails.load(Ordering::SeqCst) {
            return Err(UsecaseError::Session(
                "compaction probe недоступен (мок #1857)".into(),
            ));
        }
        Ok(*self.compaction_ms.lock().unwrap())
    }
    async fn last_assistant_reply(
        &self,
        _s: &str,
    ) -> UsecaseResult<Option<crate::ports::AssistantReply>> {
        Ok(self.assistant_reply.lock().unwrap().clone().or_else(|| {
            self.idle_reply.then(|| crate::ports::AssistantReply {
                created_ms: self.activity_ms.unwrap_or_default(),
                text: String::new(),
                finished: true,
                is_latest: true,
                finish: Some("stop".into()),
                model: None,
                error: None,
            })
        }))
    }
    async fn last_turn_probe(&self, _s: &str) -> UsecaseResult<Option<crate::ports::TurnProbe>> {
        self.turn_probe_calls.fetch_add(1, Ordering::SeqCst);
        if self.turn_probe_fails.load(Ordering::SeqCst) {
            return Err(UsecaseError::Session(
                "turn probe недоступен (мок #2793)".into(),
            ));
        }
        Ok(self.turn_probe.lock().unwrap().clone())
    }
    async fn context_usage_pct(
        &self,
        session: &str,
        _model: &uwuwu_domain::ModelRef,
    ) -> UsecaseResult<Option<f64>> {
        if self
            .usage_fails_sessions
            .lock()
            .unwrap()
            .iter()
            .any(|s| s == session)
        {
            return Err(crate::error::UsecaseError::Session(
                "usage probe недоступен (мок #1661)".into(),
            ));
        }
        Ok(self.usage.lock().unwrap().get(session).copied())
    }
    async fn list_sessions(&self) -> UsecaseResult<Vec<crate::ports::SessionInfo>> {
        if self.list_fails {
            return Err(crate::error::UsecaseError::Session(
                "list недоступен (мок)".into(),
            ));
        }

        // spawned = созданные тиком сессии (idle между ходами — кап не
        // держат, #1244), мёртвые вне списка: list и GET согласованы,
        // сессия, которую serve 404-ит, в list не попадает (контракт
        // second source #1163); live = синтетические роли для alive-гвардов
        // тестов аналитики (#1135) и матрица гарда спавна (#1163);
        // extra = записи union-скана (#1231).
        let dead = self.dead_sessions.lock().unwrap().clone();
        let busy = self.busy_ids.lock().unwrap().clone();
        let mut out: Vec<crate::ports::SessionInfo> = self
            .spawned
            .lock()
            .unwrap()
            .iter()
            .filter(|id| !dead.contains(*id))
            .map(|id| crate::ports::SessionInfo {
                id: id.clone(),
                parent_id: None,
                title: String::new(),
                agent: String::new(),
                directory: String::new(),
                updated_ms: 0,
                outcome: String::new(),
                total_tokens: 0,
                busy: busy.contains(id),
            })
            .collect();
        for s in self.live.lock().unwrap().iter() {
            let id = s.id.clone();
            out.push(crate::ports::SessionInfo {
                busy: busy.contains(&id),
                id,
                parent_id: None,
                title: String::new(),
                agent: s.agent.clone(),
                directory: s.directory.clone(),
                updated_ms: s.updated_ms,
                outcome: s.outcome.clone(),
                total_tokens: s.total_tokens,
            });
        }
        out.extend(self.extra.lock().unwrap().iter().cloned());
        Ok(out)
    }
    async fn export_session(&self, _s: &str) -> UsecaseResult<String> {
        Ok(String::new())
    }
}

pub(super) struct FakePrs {
    pub(super) state: PrState,
    pub(super) merges: Mutex<Vec<String>>,

    /// Отказ merge-API — bounce «merge failed» (#1519, пин счётчика).
    pub(super) merge_fails: AtomicBool,

    /// URL-аргументы probe — фикс «артефакт доезжает до gateway» (#1155)
    pub(super) probes: Mutex<Vec<Option<String>>>,

    /// URL, который вердикт называет своей целью (#1519): None по умолчанию
    /// — зелёный Open без цели честно bounce-ит «no PR URL»; тесты
    /// веточной пробы ставят его после сборки фикстуры.
    pub(super) url: Mutex<Option<String>>,

    /// HEAD ветки для гейта повторного тестирования (#2526): тесты
    /// гейта правят между тиками («новый коммит» = новый sha).
    pub(super) head_sha: Mutex<Option<String>>,

    /// Режим Err пробы (#2526): гейт обязан трактовать Err как
    /// неизвестный HEAD (fail-open), а не как отсутствие дельты.
    pub(super) probe_fails: AtomicBool,
}

#[async_trait]
impl PrGateway for FakePrs {
    async fn probe(&self, _r: &str, u: Option<&str>, _b: Option<&str>) -> UsecaseResult<PrProbe> {
        self.probes.lock().unwrap().push(u.map(str::to_string));
        if self.probe_fails.load(Ordering::Relaxed) {
            return Err(UsecaseError::PrTransient(
                "probe недоступна (мок гейта #2526)".into(),
            ));
        }
        Ok(PrProbe {
            state: self.state.clone(),
            url: self.url.lock().unwrap().clone(),
            head_sha: self.head_sha.lock().unwrap().clone(),
        })
    }
    async fn merge(&self, _r: &str, pr: &str) -> UsecaseResult<()> {
        if self.merge_fails.load(Ordering::Relaxed) {
            return Err(UsecaseError::Pr("merge API недоступен (мок)".into()));
        }
        self.merges.lock().unwrap().push(pr.into());
        Ok(())
    }
}

/// Фейк зонда watcher красного master (uwuwu#2492): счётчики вызовов
/// обоих методов — контракт экономии (head на тик, полный зонд только
/// при смене sha / истечении окна перепроба Pending).
pub(super) struct FakeMasterCi {
    pub(super) head: Mutex<Option<crate::ports::MasterCiHead>>,
    pub(super) verdict: Mutex<Option<crate::ports::MasterCiVerdict>>,
    pub(super) head_calls: std::sync::atomic::AtomicUsize,
    pub(super) probe_calls: std::sync::atomic::AtomicUsize,
}

impl FakeMasterCi {
    pub(super) fn new(
        head: crate::ports::MasterCiHead,
        verdict: crate::ports::MasterCiVerdict,
    ) -> Self {
        Self {
            head: Mutex::new(Some(head)),
            verdict: Mutex::new(Some(verdict)),
            head_calls: std::sync::atomic::AtomicUsize::new(0),
            probe_calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

#[async_trait]
impl crate::ports::MasterCiProbe for FakeMasterCi {
    async fn head_sha(
        &self,
        _repo: &str,
        _branch: &str,
    ) -> UsecaseResult<crate::ports::MasterCiHead> {
        self.head_calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.head.lock().unwrap().clone().unwrap())
    }
    async fn master_ci(
        &self,
        _repo: &str,
        _branch: &str,
        _sha: &str,
    ) -> UsecaseResult<crate::ports::MasterCiVerdict> {
        self.probe_calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.verdict.lock().unwrap().clone().unwrap())
    }
}

/// Фейк writer для watcher (uwuwu#2492): журнал созданных спеков,
/// настраиваемый отказ create (дубль тайтла / прочий).
#[derive(Default)]
pub(super) struct FakeWriter {
    pub(super) created: Mutex<Vec<crate::tasks::write::NewTask>>,
    pub(super) create_error: Mutex<Option<String>>,
    pub(super) next_number: std::sync::atomic::AtomicU64,
    pub(super) attempts: std::sync::atomic::AtomicUsize,
}

impl FakeWriter {
    pub(super) fn new() -> Self {
        Self {
            created: Mutex::default(),
            create_error: Mutex::default(),
            next_number: std::sync::atomic::AtomicU64::new(4242),
            attempts: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

#[async_trait]
impl crate::tasks::write::TaskWriter for FakeWriter {
    async fn create(
        &self,
        _project: &str,
        spec: crate::tasks::write::NewTask,
    ) -> UsecaseResult<crate::tasks::write::CreateReceipt> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        if let Some(e) = self.create_error.lock().unwrap().clone() {
            return Err(UsecaseError::Board(e));
        }
        self.created.lock().unwrap().push(spec);
        Ok(crate::tasks::write::CreateReceipt {
            number: self.next_number.load(Ordering::SeqCst),
            status: Status::Analys,
            url: None,
        })
    }
    async fn edit(
        &self,
        _p: &str,
        _n: u64,
        _patch: crate::tasks::write::TaskPatch,
    ) -> UsecaseResult<crate::tasks::write::EditReceipt> {
        Err(UsecaseError::Board("edit недоступен (мок watcher)".into()))
    }
    async fn claim(&self, _n: u64, _s: &str, _slot: Option<Slot>) -> UsecaseResult<()> {
        Err(UsecaseError::Board("claim недоступен (мок watcher)".into()))
    }
    async fn comment(
        &self,
        _n: u64,
        _b: &str,
        _r: Option<&str>,
    ) -> UsecaseResult<crate::ports::PostedComment> {
        Err(UsecaseError::Board(
            "comment недоступен (мок watcher)".into(),
        ))
    }
    async fn close(&self, _n: u64, _np: bool) -> UsecaseResult<()> {
        Err(UsecaseError::Board("close недоступен (мок watcher)".into()))
    }
    async fn set_body(
        &self,
        _p: &str,
        _n: u64,
        _w: crate::tasks::write::BodyWrite<'_>,
    ) -> UsecaseResult<crate::tasks::write::BodyWriteReceipt> {
        Err(UsecaseError::Board(
            "set_body недоступен (мок watcher)".into(),
        ))
    }
    async fn set_body_section(
        &self,
        _p: &str,
        _n: u64,
        _w: crate::tasks::write::SectionWrite<'_>,
    ) -> UsecaseResult<crate::tasks::write::SectionEditReport> {
        Err(UsecaseError::Board(
            "set_body_section недоступен (мок watcher)".into(),
        ))
    }
}

pub(crate) struct FixedClock;
impl Clock for FixedClock {
    fn utc_minute(&self) -> UtcMinute {
        UtcMinute {
            minute_of_day: 100,
            weekday: 3,
        }
    }
    fn now_ms(&self) -> u64 {
        2000
    }
}

#[derive(Default)]
pub(super) struct MemStateInner {
    /// (number, слот, сессия, id) — seen-курсор держателя (#2016).
    pub(super) seen: Vec<(u64, Slot, String, String)>,
    /// (number, ms входа в статус) — начало раунда сталла (#2016).
    pub(super) status_entries: Vec<(u64, u64)>,
    pub(super) statuses: Vec<(u64, Status)>,

    /// Метки дример-обработки (dreamer-сценарии тиков).
    pub(super) dreamer_marks: BTreeMap<String, DreamerMark>,

    /// Связки «исходная → дример-сессия» (wakeup-сценарии, #1306).
    pub(super) dreamer_links: BTreeMap<String, String>,

    /// Финал шага 10 посессионного рана (#2826): (проверено, повторов).
    pub(super) dreamer_finals: BTreeMap<String, (bool, u32)>,

    /// Seed посессионного пути (#2320): по умолчанию не сеянный —
    /// хелперы dreamer_uc/task_uc ставят флаг явно.
    pub(super) dreamer_sessions_seeded: bool,
    /// Счётчик save() стора — пин durability меток дримера (#2320).
    pub(super) saves: u64,

    /// Задачный дример (#1956): seed-миграция и метки Done-циклов строк.
    pub(super) dreamer_task_seeded: bool,
    pub(super) dreamer_tasks: BTreeMap<String, TaskDream>,

    /// (number, slot) → (status, repeats)
    pub(super) loops: Vec<(u64, Slot, Status, u32)>,

    /// (number, rounds) — цикл-гвард ревью-контура (#1311)
    pub(super) review_rounds: Vec<(u64, u32)>,

    /// (number, verdict) — отложенный вердикт статусной записи (#1837)
    pub(super) review_verdicts: Vec<(u64, Option<uwuwu_domain::ReviewVerdict>)>,

    /// (number, head, holds) — fail-состояние гейта тестера (#2526)
    pub(super) tester_fail: Vec<(u64, String, u32)>,

    /// (number, status, rounds) — цикл-гвард аналитики (#1135)
    pub(super) analys_loops: Vec<(u64, Status, u32)>,

    /// (number, status, repeats) — цикл-гвард ревью-контура
    pub(super) analys_review_loops: Vec<(u64, Status, u32)>,

    /// (number, ts) — кулдауны волн аналитика/ревьювера
    /// (board, number, ts) — ключи борд-скоупные, как в реальном store
    /// ({board}:{number}:analys); number-only маскировал мультиборд-оверселл
    pub(super) analys_ms: Vec<(String, u64, u64)>,
    pub(super) analys_review_ms: Vec<(String, u64, u64)>,
    pub(super) resets: Vec<(u64, Status)>,

    /// сталл-детект: (number, статус раунда, ms пинга)
    pub(super) stalls: Vec<(u64, Status, u64)>,

    /// потерянные доставки: (number, статус раунда) — счёт по журналу (#1288)
    pub(super) lost: Vec<(u64, Status)>,

    /// объяснение классовой пары доставлено (#1933): number-журнал
    pub(super) class_explained: Vec<u64>,

    /// Маркер эпизода отказа автомерж-пробы (#2382): «board:number» → ключ.
    pub(super) probe_episodes: BTreeMap<String, String>,

    /// Маркеры watcher красного master (uwuwu#2492): «board:repo» → маркер.
    pub(super) master_ci_marks: BTreeMap<String, crate::ports::MasterCiMark>,

    /// mark_spawn-журнал: (number, slot, ms) — кулдаун-сценарии (#1163)
    pub(super) spawn_ms: Vec<(u64, Slot, u64)>,

    /// Pending раунд-промпт мастер-сессии (#1626): number-журнал
    pub(super) round_reentry: Vec<u64>,

    /// компакция дева на границе: (number, attempts, admitted)
    pub(super) dev_boundary: Vec<(u64, u32, bool)>,

    /// возврат дева из паузы (#2271 срез D): (number, attempts)
    pub(super) dev_resume: Vec<(u64, u32)>,

    /// реестр серверных постов (own-тест self-эха #1204)
    pub(super) own: BTreeMap<String, u64>,
    /// идентичности посессионных меток (#2789): id → идентичность автора
    pub(super) own_identities: BTreeMap<String, String>,

    /// мастер-привязки (#1634): (role, project, session, model_raw, checkout)
    pub(super) master: Vec<(String, String, String, String, String)>,

    /// метки компакта мастер-привязок: (role, project, ms)
    pub(super) master_compact: Vec<(String, String, u64)>,

    /// Вопросы агентов (#2007): (board, number, запись).
    pub(super) questions: Vec<(String, u64, crate::tasks::questions::QuestionRecord)>,
    /// Счётчики капа пары: «board:number:role» → (статус, вопросов).
    pub(super) question_caps: BTreeMap<String, (String, u32)>,
    /// Нумерация вопросов строки: «board:number» → номер.
    pub(super) question_seq: BTreeMap<String, u64>,
    /// Адресованные комменты: «board:number:id».
    pub(super) addressed: BTreeMap<String, u64>,
}
pub(crate) struct MemState(pub(super) Mutex<MemStateInner>);

impl MemState {
    /// Пустое состояние: no-op-реестры для тестов вне тика (write/т.п.).
    pub(crate) fn empty() -> Self {
        Self(Mutex::default())
    }
    /// Число save() стора — пин «save сразу после метки» (#2320).
    pub(super) fn save_count(&self) -> u64 {
        self.0.lock().unwrap().saves
    }
    /// Снять seed-флаг посессионного пути (seed-тесты строят несеянный state).
    pub(super) fn clear_sessions_seeded(&self) {
        self.0.lock().unwrap().dreamer_sessions_seeded = false;
    }
    /// Последняя парная запись курсора — для сцен, проверяющих сдвиг seen.
    /// Боевой стор хранит тот же факт в `StateFile.seen`.
    pub(super) fn last_seen_id(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap()
            .seen
            .last()
            .map(|(_, _, _, id)| id.clone())
    }
}
impl TickStateStore for MemState {
    fn last_comment_id_for(&self, _b: &str, n: u64, slot: Slot, session: &str) -> Option<String> {
        // Как и в StateStore: только парная запись. Row-wide курсор
        // не подменяет держателя — сцены обязаны задавать слот и сессию.
        let g = self.0.lock().unwrap();
        if g.seen.iter().any(|(num, s, _, _)| *num == n && *s == slot) {
            return g
                .seen
                .iter()
                .rev()
                .find(|(num, s, se, _)| *num == n && *s == slot && se == session)
                .map(|(_, _, _, id)| id.clone());
        }
        None
    }
    fn set_last_comment_id_for(&self, _b: &str, n: u64, slot: Slot, session: &str, id: &str) {
        self.0
            .lock()
            .unwrap()
            .seen
            .push((n, slot, session.into(), id.into()));
    }
    fn mark_status_entry(&self, _b: &str, n: u64, at_ms: u64) {
        self.0.lock().unwrap().status_entries.push((n, at_ms));
    }
    fn status_entry_ms(&self, _b: &str, n: u64) -> Option<u64> {
        self.0
            .lock()
            .unwrap()
            .status_entries
            .iter()
            .rev()
            .find(|(num, _)| *num == n)
            .map(|(_, ms)| *ms)
    }
    fn last_seen_status(&self, _b: &str, n: u64) -> Option<Status> {
        self.0
            .lock()
            .unwrap()
            .statuses
            .iter()
            .rev()
            .find(|(num, _)| *num == n)
            .map(|(_, st)| *st)
    }
    fn set_last_seen_status(&self, _b: &str, n: u64, status: Status) {
        self.0.lock().unwrap().statuses.push((n, status));
    }
    fn dreamer_mark(&self, s: &str) -> Option<DreamerMark> {
        self.0.lock().unwrap().dreamer_marks.get(s).copied()
    }
    fn mark_dreamer(&self, s: &str, mark: DreamerMark) {
        self.0.lock().unwrap().dreamer_marks.insert(s.into(), mark);
    }
    fn dreamer_session(&self, s: &str) -> Option<String> {
        self.0.lock().unwrap().dreamer_links.get(s).cloned()
    }
    fn link_dreamer_session(&self, s: &str, d: &str) {
        self.0
            .lock()
            .unwrap()
            .dreamer_links
            .insert(s.into(), d.into());
    }
    fn dreamer_final(&self, s: &str) -> (bool, u32) {
        self.0
            .lock()
            .unwrap()
            .dreamer_finals
            .get(s)
            .copied()
            .unwrap_or((true, 0))
    }
    fn set_dreamer_final(&self, s: &str, checked: bool, retries: u32) {
        self.0
            .lock()
            .unwrap()
            .dreamer_finals
            .insert(s.into(), (checked, retries));
    }
    fn prune_dreamer(&self, live: &std::collections::HashSet<String>, now_ms: u64) {
        let mut g = self.0.lock().unwrap();
        g.dreamer_marks.retain(|id, mark| {
            live.contains(id)
                || match mark {
                    DreamerMark::Forever => false,
                    DreamerMark::UpTo(pos) => {
                        now_ms.saturating_sub(*pos)
                            < crate::pipeline::dreamer::TASK_DREAM_RETENTION_MS
                    }
                }
        });
        let kept_marks: std::collections::HashSet<String> =
            g.dreamer_marks.keys().cloned().collect();
        g.dreamer_links
            .retain(|source, _| live.contains(source) || kept_marks.contains(source));
        g.dreamer_finals
            .retain(|source, _| live.contains(source) || kept_marks.contains(source));
    }
    fn dreamer_sessions_seeded(&self) -> bool {
        self.0.lock().unwrap().dreamer_sessions_seeded
    }
    fn mark_dreamer_sessions_seeded(&self) {
        self.0.lock().unwrap().dreamer_sessions_seeded = true;
    }
    fn last_spawn_ms(&self, _b: &str, n: u64, s: Slot) -> Option<u64> {
        self.0
            .lock()
            .unwrap()
            .spawn_ms
            .iter()
            .rev()
            .find(|(num, slot, _)| *num == n && *slot == s)
            .map(|(_, _, ts)| *ts)
    }
    fn mark_spawn(&self, _b: &str, n: u64, s: Slot, at: u64) {
        self.0.lock().unwrap().spawn_ms.push((n, s, at));
    }
    fn clear_spawn_ms(&self, _b: &str, n: u64, s: Slot) {
        self.0
            .lock()
            .unwrap()
            .spawn_ms
            .retain(|(num, slot, _)| !(*num == n && *slot == s));
    }
    fn round_reentry_pending(&self, _b: &str, n: u64) -> bool {
        self.0.lock().unwrap().round_reentry.contains(&n)
    }
    fn set_round_reentry_pending(&self, _b: &str, n: u64) {
        let mut g = self.0.lock().unwrap();
        if !g.round_reentry.contains(&n) {
            g.round_reentry.push(n);
        }
    }
    fn clear_round_reentry_pending(&self, _b: &str, n: u64) {
        self.0.lock().unwrap().round_reentry.retain(|num| *num != n);
    }
    fn dev_boundary(&self, _b: &str, n: u64) -> Option<(u32, bool)> {
        self.0
            .lock()
            .unwrap()
            .dev_boundary
            .iter()
            .find(|(number, _, _)| *number == n)
            .map(|(_, attempts, admitted)| (*attempts, *admitted))
    }
    fn set_dev_boundary(&self, _b: &str, n: u64, value: Option<(u32, bool)>) {
        let mut g = self.0.lock().unwrap();
        g.dev_boundary.retain(|(number, _, _)| *number != n);
        if let Some((attempts, admitted)) = value {
            g.dev_boundary.push((n, attempts, admitted));
        }
    }
    fn dev_resume(&self, _b: &str, n: u64) -> Option<u32> {
        self.0
            .lock()
            .unwrap()
            .dev_resume
            .iter()
            .find(|(number, _)| *number == n)
            .map(|(_, attempts)| *attempts)
    }
    fn set_dev_resume(&self, _b: &str, n: u64, value: Option<u32>) {
        let mut g = self.0.lock().unwrap();
        g.dev_resume.retain(|(number, _)| *number != n);
        if let Some(attempts) = value {
            g.dev_resume.push((n, attempts));
        }
    }
    fn last_analys_ms(&self, b: &str, n: u64) -> Option<u64> {
        self.0
            .lock()
            .unwrap()
            .analys_ms
            .iter()
            .rev()
            .find(|(board, num, _)| board == b && *num == n)
            .map(|(_, _, ts)| *ts)
    }
    fn mark_analys_spawn(&self, b: &str, n: u64, at: u64) {
        self.0.lock().unwrap().analys_ms.push((b.into(), n, at));
    }
    fn last_analys_review_ms(&self, b: &str, n: u64) -> Option<u64> {
        self.0
            .lock()
            .unwrap()
            .analys_review_ms
            .iter()
            .rev()
            .find(|(board, num, _)| board == b && *num == n)
            .map(|(_, _, ts)| *ts)
    }
    fn mark_analys_review_spawn(&self, b: &str, n: u64, at: u64) {
        self.0
            .lock()
            .unwrap()
            .analys_review_ms
            .push((b.into(), n, at));
    }
    fn analys_loop(&self, _b: &str, n: u64) -> Option<(Status, u32)> {
        self.0
            .lock()
            .unwrap()
            .analys_loops
            .iter()
            .rev()
            .find(|(num, _, _)| *num == n)
            .map(|(_, st, r)| (*st, *r))
    }
    fn set_analys_loop(&self, _b: &str, n: u64, status: Status, rounds: u32) {
        let mut g = self.0.lock().unwrap();
        if let Some(e) = g.analys_loops.iter_mut().find(|(num, _, _)| *num == n) {
            *e = (n, status, rounds);
        } else {
            g.analys_loops.push((n, status, rounds));
        }
    }
    fn clear_analys_loop(&self, _b: &str, n: u64) {
        self.0
            .lock()
            .unwrap()
            .analys_loops
            .retain(|(num, _, _)| *num != n);
    }
    fn stall_ping(&self, _b: &str, n: u64) -> Option<(Status, u64, u32)> {
        let g = self.0.lock().unwrap();
        let last = g.stalls.iter().rev().find(|(num, ..)| *num == n)?;
        let count = g
            .stalls
            .iter()
            .filter(|(num, st, _)| *num == n && *st == last.1)
            .count() as u32;
        Some((last.1, last.2, count))
    }
    fn mark_stall_ping(&self, _b: &str, n: u64, status: Status, at_ms: u64) {
        self.0.lock().unwrap().stalls.push((n, status, at_ms));
    }
    fn clear_stall(&self, _b: &str, n: u64) {
        self.0.lock().unwrap().stalls.retain(|(num, ..)| *num != n);
    }
    fn lost_session(&self, _b: &str, n: u64) -> Option<(Status, u32)> {
        let g = self.0.lock().unwrap();
        let last = g.lost.iter().rev().find(|(num, _)| *num == n)?;
        let count = g
            .lost
            .iter()
            .filter(|(num, st)| *num == n && st == &last.1)
            .count() as u32;
        Some((last.1, count))
    }
    fn mark_lost_session(&self, _b: &str, n: u64, status: Status) {
        self.0.lock().unwrap().lost.push((n, status));
    }
    fn clear_lost_session(&self, _b: &str, n: u64) {
        self.0.lock().unwrap().lost.retain(|(num, _)| *num != n);
    }
    fn class_conflict_explained(&self, _b: &str, n: u64) -> bool {
        self.0.lock().unwrap().class_explained.contains(&n)
    }
    fn set_class_conflict_explained(&self, _b: &str, n: u64, explained: bool) {
        let mut g = self.0.lock().unwrap();
        g.class_explained.retain(|num| *num != n);
        if explained {
            g.class_explained.push(n);
        }
    }
    fn tester_fail_state(&self, _b: &str, n: u64) -> Option<(String, u32)> {
        self.0
            .lock()
            .unwrap()
            .tester_fail
            .iter()
            .rev()
            .find(|(num, _, _)| *num == n)
            .map(|(_, head, holds)| (head.clone(), *holds))
    }
    fn set_tester_fail_state(&self, _b: &str, n: u64, value: Option<(String, u32)>) {
        let mut g = self.0.lock().unwrap();
        g.tester_fail.retain(|(num, _, _)| *num != n);
        if let Some((head, holds)) = value {
            g.tester_fail.push((n, head, holds));
        }
    }
    fn master_ci_mark(&self, b: &str, repo: &str) -> Option<crate::ports::MasterCiMark> {
        self.0
            .lock()
            .unwrap()
            .master_ci_marks
            .get(&format!("{b}:{repo}"))
            .cloned()
    }
    fn set_master_ci_mark(&self, b: &str, repo: &str, mark: Option<crate::ports::MasterCiMark>) {
        let key = format!("{b}:{repo}");
        let mut g = self.0.lock().unwrap();
        match mark {
            Some(m) => {
                g.master_ci_marks.insert(key, m);
            }
            None => {
                g.master_ci_marks.remove(&key);
            }
        }
    }
    fn automerge_probe_episode(&self, b: &str, n: u64) -> Option<String> {
        self.0
            .lock()
            .unwrap()
            .probe_episodes
            .get(&format!("{b}:{n}"))
            .cloned()
    }
    fn set_automerge_probe_episode(&self, b: &str, n: u64, value: Option<String>) {
        let key = format!("{b}:{n}");
        let mut g = self.0.lock().unwrap();
        match value {
            Some(v) => {
                g.probe_episodes.insert(key, v);
            }
            None => {
                g.probe_episodes.remove(&key);
            }
        }
    }
    fn analys_review_loop(&self, _b: &str, n: u64) -> Option<(Status, u32)> {
        self.0
            .lock()
            .unwrap()
            .analys_review_loops
            .iter()
            .rev()
            .find(|(num, _, _)| *num == n)
            .map(|(_, st, r)| (*st, *r))
    }
    fn set_analys_review_loop(&self, _b: &str, n: u64, status: Status, repeats: u32) {
        let mut g = self.0.lock().unwrap();
        if let Some(e) = g
            .analys_review_loops
            .iter_mut()
            .find(|(num, _, _)| *num == n)
        {
            *e = (n, status, repeats);
        } else {
            g.analys_review_loops.push((n, status, repeats));
        }
    }
    fn clear_analys_review_loop(&self, _b: &str, n: u64) {
        self.0
            .lock()
            .unwrap()
            .analys_review_loops
            .retain(|(num, _, _)| *num != n);
    }
    fn prune_analys_guards(&self, live: &std::collections::HashSet<String>) {
        let mut g = self.0.lock().unwrap();
        g.analys_loops
            .retain(|(num, _, _)| live.contains(&format!("B:{num}")));
        g.analys_review_loops
            .retain(|(num, _, _)| live.contains(&format!("B:{num}")));
    }
    fn spawn_loop(&self, _b: &str, n: u64, s: Slot) -> Option<(Status, u32)> {
        self.0
            .lock()
            .unwrap()
            .loops
            .iter()
            .rev()
            .find(|(num, slot, _, _)| *num == n && *slot == s)
            .map(|(_, _, st, r)| (*st, *r))
    }
    fn set_spawn_loop(&self, _b: &str, n: u64, s: Slot, status: Status, r: u32) {
        let mut g = self.0.lock().unwrap();
        if let Some(e) = g
            .loops
            .iter_mut()
            .find(|(num, slot, _, _)| *num == n && *slot == s)
        {
            *e = (n, s, status, r);
        } else {
            g.loops.push((n, s, status, r));
        }
    }
    fn clear_spawn_loop(&self, _b: &str, n: u64, s: Slot) {
        self.0
            .lock()
            .unwrap()
            .loops
            .retain(|(num, slot, _, _)| !(*num == n && *slot == s));
    }
    fn reset_stale_spawn_loops(&self, _b: &str, n: u64, current: Status) {
        let mut g = self.0.lock().unwrap();
        g.resets.push((n, current));
        g.loops
            .retain(|(num, _, st, _)| !(*num == n && *st != current));
    }
    fn review_rounds(&self, _b: &str, n: u64) -> u32 {
        self.0
            .lock()
            .unwrap()
            .review_rounds
            .iter()
            .rev()
            .find(|(num, _)| *num == n)
            .map(|(_, r)| *r)
            .unwrap_or(0)
    }
    fn set_review_rounds(&self, _b: &str, n: u64, rounds: u32) {
        let mut g = self.0.lock().unwrap();
        if let Some(e) = g.review_rounds.iter_mut().find(|(num, _)| *num == n) {
            e.1 = rounds;
        } else {
            g.review_rounds.push((n, rounds));
        }
    }
    fn review_verdict(&self, _b: &str, n: u64) -> Option<uwuwu_domain::ReviewVerdict> {
        self.0
            .lock()
            .unwrap()
            .review_verdicts
            .iter()
            .rev()
            .find(|(num, _)| *num == n)
            .and_then(|(_, v)| *v)
    }
    fn set_review_verdict(&self, _b: &str, n: u64, verdict: Option<uwuwu_domain::ReviewVerdict>) {
        let mut g = self.0.lock().unwrap();
        if let Some(e) = g.review_verdicts.iter_mut().find(|(num, _)| *num == n) {
            e.1 = verdict;
        } else {
            g.review_verdicts.push((n, verdict));
        }
    }
    fn own_comment(&self, id: &str, reader: Option<&str>) -> bool {
        let g = self.0.lock().unwrap();
        g.own.contains_key(id)
            && match g.own_identities.get(id) {
                None => true,
                Some(owner) => reader == Some(owner.as_str()),
            }
    }
    fn mark_own_comment(&self, id: &str, posted_ms: u64, identity: Option<&str>) {
        let mut g = self.0.lock().unwrap();
        g.own.insert(id.to_string(), posted_ms);
        match identity {
            Some(identity) => {
                g.own_identities
                    .insert(id.to_string(), identity.to_string());
            }
            None => {
                g.own_identities.remove(id);
            }
        }
    }
    fn questions(&self, board: &str, number: u64) -> Vec<crate::tasks::questions::QuestionRecord> {
        self.0
            .lock()
            .unwrap()
            .questions
            .iter()
            .filter(|(b, n, _)| b == board && *n == number)
            .map(|(_, _, r)| r.clone())
            .collect()
    }
    fn open_questions(&self) -> Vec<(String, u64, crate::tasks::questions::QuestionRecord)> {
        self.0
            .lock()
            .unwrap()
            .questions
            .iter()
            .filter(|(_, _, r)| r.is_open() || (!r.answer_notified && !r.answer_undelivered))
            .cloned()
            .collect()
    }
    fn append_question(
        &self,
        board: &str,
        number: u64,
        record: crate::tasks::questions::QuestionRecord,
    ) {
        self.0
            .lock()
            .unwrap()
            .questions
            .push((board.to_string(), number, record));
    }
    fn update_question(
        &self,
        board: &str,
        number: u64,
        record: crate::tasks::questions::QuestionRecord,
    ) {
        let mut g = self.0.lock().unwrap();
        if let Some(slot) = g
            .questions
            .iter_mut()
            .find(|(b, n, r)| b == board && *n == number && r.qid == record.qid)
        {
            slot.2 = record;
        }
    }
    fn mutate_question(
        &self,
        board: &str,
        number: u64,
        qid: &str,
        f: crate::ports::QuestionMutator,
    ) -> Result<Option<crate::tasks::questions::QuestionRecord>, uwuwu_domain::TransitionError>
    {
        let mut g = self.0.lock().unwrap();
        let Some(slot) = g
            .questions
            .iter_mut()
            .find(|(b, n, r)| b == board && *n == number && r.qid == qid)
        else {
            return Ok(None);
        };
        f(&mut slot.2)?;
        Ok(Some(slot.2.clone()))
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
        let mut g = self.0.lock().unwrap();
        let used = g
            .question_caps
            .get(&key)
            .filter(|(stored, _)| stored == round)
            .map(|(_, count)| *count)
            .unwrap_or(0);
        if used >= cap {
            return None;
        }
        g.question_caps.insert(key, (round.to_string(), used + 1));
        Some(cap - used - 1)
    }

    fn release_question_cap(&self, board: &str, number: u64, role: &str, round: &str) {
        let key = format!("{board}:{number}:{role}");
        let mut g = self.0.lock().unwrap();
        if let Some((stored, count)) = g.question_caps.get_mut(&key) {
            if stored == round {
                *count = count.saturating_sub(1);
            }
        }
    }

    fn question_cap(&self, board: &str, number: u64, role: &str) -> Option<(String, u32)> {
        self.0
            .lock()
            .unwrap()
            .question_caps
            .get(&format!("{board}:{number}:{role}"))
            .cloned()
    }
    fn set_question_cap(&self, board: &str, number: u64, role: &str, status: &str, count: u32) {
        self.0.lock().unwrap().question_caps.insert(
            format!("{board}:{number}:{role}"),
            (status.to_string(), count),
        );
    }
    fn next_qid(&self, board: &str, number: u64) -> u64 {
        let mut g = self.0.lock().unwrap();
        let slot = g
            .question_seq
            .entry(format!("{board}:{number}"))
            .or_insert(0);
        *slot += 1;
        *slot
    }
    fn addressed_comment(&self, board: &str, number: u64, id: &str) -> bool {
        self.0
            .lock()
            .unwrap()
            .addressed
            .contains_key(&format!("{board}:{number}:{id}"))
    }
    fn mark_addressed_comment(&self, board: &str, number: u64, id: &str) {
        self.0
            .lock()
            .unwrap()
            .addressed
            .insert(format!("{board}:{number}:{id}"), 1);
    }
    fn asker_awaits(&self, session: &str) -> bool {
        self.0
            .lock()
            .unwrap()
            .questions
            .iter()
            .any(|(_, _, r)| r.asker_session == session && r.awaits_asker())
    }

    fn master_binding(&self, role: &str, project: &str) -> Option<(String, String, String)> {
        self.0
            .lock()
            .unwrap()
            .master
            .iter()
            .rev()
            .find(|(r, p, _, _, _)| r == role && p == project)
            .map(|(_, _, s, m, c)| (s.clone(), m.clone(), c.clone()))
    }
    fn set_master_binding(
        &self,
        role: &str,
        project: &str,
        session: &str,
        model_raw: &str,
        checkout: &str,
    ) {
        let mut g = self.0.lock().unwrap();
        if let Some(e) = g
            .master
            .iter_mut()
            .find(|(r, p, _, _, _)| r == role && p == project)
        {
            *e = (
                role.into(),
                project.into(),
                session.into(),
                model_raw.into(),
                checkout.into(),
            );
        } else {
            g.master.push((
                role.into(),
                project.into(),
                session.into(),
                model_raw.into(),
                checkout.into(),
            ));
        }
    }
    fn master_role_of_session(&self, session: &str, project: Option<&str>) -> MasterRoleLookup {
        let g = self.0.lock().unwrap();
        let hits: Vec<&(String, String, String, String, String)> = g
            .master
            .iter()
            .filter(|(_, _, s, _, _)| s == session)
            .collect();
        if let Some(p) = project {
            if let Some(h) = hits.iter().find(|(_, pr, _, _, _)| pr == p) {
                return MasterRoleLookup::Found(h.0.clone());
            }
        }
        let mut roles: Vec<&str> = hits.iter().map(|h| h.0.as_str()).collect();
        roles.sort();
        roles.dedup();
        match roles.as_slice() {
            [] => MasterRoleLookup::NotFound,
            [one] => MasterRoleLookup::Found(one.to_string()),
            _ => MasterRoleLookup::Ambiguous,
        }
    }
    fn is_dreamer_session(&self, session: &str) -> bool {
        self.0
            .lock()
            .unwrap()
            .dreamer_links
            .values()
            .any(|d| d == session)
    }
    fn master_compact_ms(&self, role: &str, project: &str) -> u64 {
        self.0
            .lock()
            .unwrap()
            .master_compact
            .iter()
            .rev()
            .find(|(r, p, _)| r == role && p == project)
            .map(|(_, _, ms)| *ms)
            .unwrap_or(0)
    }
    fn set_master_compact_ms(&self, role: &str, project: &str, ms: u64) {
        let mut g = self.0.lock().unwrap();
        if let Some(e) = g
            .master_compact
            .iter_mut()
            .find(|(r, p, _)| r == role && p == project)
        {
            e.2 = ms;
        } else {
            g.master_compact.push((role.into(), project.into(), ms));
        }
    }
    fn prune_master_role(
        &self,
        role: &str,
        live_projects: &std::collections::HashSet<String>,
    ) -> bool {
        let mut g = self.0.lock().unwrap();
        let before = g.master.len();
        g.master
            .retain(|(r, p, _, _, _)| r != role || live_projects.contains(p));
        g.master_compact
            .retain(|(r, p, _)| r != role || live_projects.contains(p));
        g.master.len() != before
    }
    fn save(&self) -> UsecaseResult<()> {
        self.0.lock().unwrap().saves += 1;
        Ok(())
    }
}

impl TaskDreamerStore for MemState {
    fn seeded(&self) -> bool {
        self.0.lock().unwrap().dreamer_task_seeded
    }
    fn mark_seeded(&self) {
        self.0.lock().unwrap().dreamer_task_seeded = true;
    }
    fn task_dream(&self, row: &str) -> Option<TaskDream> {
        self.0.lock().unwrap().dreamer_tasks.get(row).cloned()
    }
    fn mark_task_dream(&self, row: &str, pos: u64) {
        let mut g = self.0.lock().unwrap();
        let entry = g.dreamer_tasks.entry(row.into()).or_default();
        if entry.pos != pos {
            entry.pos = pos;
            entry.final_pending = true;
            entry.no_final_retries = 0;
        }
    }
    fn resolve_task_final(&self, row: &str) {
        if let Some(entry) = self.0.lock().unwrap().dreamer_tasks.get_mut(row) {
            entry.final_pending = false;
        }
    }
    fn bump_task_no_final_retry(&self, row: &str) -> u32 {
        let mut g = self.0.lock().unwrap();
        let entry = g.dreamer_tasks.entry(row.into()).or_default();
        entry.no_final_retries = entry.no_final_retries.saturating_add(1);
        entry.no_final_retries
    }
    fn link_task_dreamer(&self, row: &str, dreamer: &str) {
        self.0
            .lock()
            .unwrap()
            .dreamer_tasks
            .entry(row.into())
            .or_default()
            .dreamer = Some(dreamer.into());
    }
    fn prune_task_dreams(&self, live_rows: &std::collections::HashSet<String>, now_ms: u64) {
        self.0.lock().unwrap().dreamer_tasks.retain(|row, mark| {
            live_rows.contains(row)
                || now_ms.saturating_sub(mark.pos)
                    < crate::pipeline::dreamer::TASK_DREAM_RETENTION_MS
        });
    }
}

/// Фейк пробы квоты (#1477): состояние переключается тестом — Exhausted /
/// Ok / Err (сцена спада окна = самовозобновление); счётчик вызовов
/// пинит «проба — только на сталл-решении».
pub(super) struct FakeQuota {
    pub(super) state: std::sync::Mutex<FakeQuotaState>,
    pub(super) calls: std::sync::atomic::AtomicUsize,
    /// Провайдер привязки пробы (#2271 срез F): пусто — проба не привязана
    /// (старые сцены), непусто — гейт сверяет с моделью этапа.
    pub(super) provider: &'static str,
}

#[derive(Clone, Copy)]
pub(super) enum FakeQuotaState {
    Exhausted,
    Ok,
    Err,
}

impl FakeQuota {
    pub(super) fn new(state: FakeQuotaState) -> Self {
        Self {
            state: std::sync::Mutex::new(state),
            calls: std::sync::atomic::AtomicUsize::new(0),
            provider: "",
        }
    }

    pub(super) fn with_provider(state: FakeQuotaState, provider: &'static str) -> Self {
        Self {
            provider,
            ..Self::new(state)
        }
    }
}

#[async_trait::async_trait]
impl QuotaProbe for FakeQuota {
    fn provider(&self) -> &str {
        self.provider
    }

    async fn probe(&self) -> UsecaseResult<crate::ports::QuotaSnapshot> {
        self.calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        match *self.state.lock().unwrap() {
            FakeQuotaState::Exhausted => Ok(crate::ports::QuotaSnapshot {
                exhausted: true,
                window_pct: Some(100),
                reset_at_ms: None,
            }),
            FakeQuotaState::Ok => Ok(crate::ports::QuotaSnapshot {
                exhausted: false,
                window_pct: Some(53),
                reset_at_ms: None,
            }),
            FakeQuotaState::Err => Err(UsecaseError::Session("quota probe (мок)".into())),
        }
    }
}

/// Часы внутри пик-окна (06:00–10:00 UTC, будни) — UC-05 тесты.
pub(super) struct PeakClock;

impl Clock for PeakClock {
    fn utc_minute(&self) -> UtcMinute {
        UtcMinute {
            minute_of_day: 400,
            weekday: 3,
        }
    }
    fn now_ms(&self) -> u64 {
        2000
    }
}
