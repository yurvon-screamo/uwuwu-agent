//! Маршрутизатор сессий «проект → устройство» (#1203, #2475): маршруты
//! живут в реестре устройств, не в конфиге сервера. Статический режим
//! (`new`/`uniform`) — тесты и одноконфигурационный контур;
//! динамический (`dynamic` + `refresh`) — снимок реестра в памяти,
//! пересобираемый поллингом источника маршрутов. Union-скан reachable
//! (#1450): сессии живых исполнителей + имена отказных.

use crate::error::{UsecaseError, UsecaseResult};
use crate::ports::AgentSessionGateway;
use crate::ports::{
    AssistantReply, DeviceRoute, DeviceRouteSource, Liveness, SessionInfo, SessionSpec,
};
use async_trait::async_trait;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, RwLock};
use uwuwu_domain::{Agent, ModelRef, SpawnModel};

/// Число busy-сессий union-скана — занятые слоты единого капа (#1231).
pub fn busy_count(list: &[SessionInfo]) -> usize {
    list.iter().filter(|s| s.busy).count()
}

/// Слияние per-executor результатов в reachable-union (#1450): живые
/// списки в union, отказные — имена в failed с warn по каждому. Одна
/// точка знания контракта слияния — роутер и тик используют один код
/// (ревью #1450: инлайн-мердж в тике дублировал семантику роутера).
pub fn merge_reachable(
    per_exec: &[(String, UsecaseResult<Vec<SessionInfo>>)],
) -> (Vec<SessionInfo>, Vec<String>) {
    let mut out = Vec::new();
    let mut failed = Vec::new();
    for (name, r) in per_exec {
        match r.as_ref() {
            Ok(list) => out.extend(list.iter().cloned()),
            Err(e) => {
                tracing::warn!(
                    event = "sessions.list_reachable_failed",
                    executor = %name,
                    error = %e,
                    error_kind = if e.is_executor_transport() { "transport" } else { "logical" },
                    "list_sessions исполнителя недоступен — деградация по исполнителю"
                );
                failed.push(name.clone());
            }
        }
    }
    (out, failed)
}

/// Гейтвей одного исполнителя (OpencodeClient или бюджетный декоратор).
pub type Gateway = Arc<dyn AgentSessionGateway>;

/// Бюджет транспортных отказов экспорта на исполнителя (#2562): три
/// неудачные попытки суммарно по обоим веерам одного вызова
/// `export_session` — третья неудача исчерпывает бюджет, и исполнитель
/// в префиксном веере повторно не вызывается.
const EXPORT_TRANSPORT_BUDGET: usize = 3;

/// Один веер экспорта (#2562): каждый исполнитель пробуется один раз,
/// транспортный отказ повторяется к нему же в пределах общего бюджета
/// `budget` (счётчик по индексу снимка, кап EXPORT_TRANSPORT_BUDGET
/// суммарно по веерам). Исчерпанный бюджетом исполнитель в повторном
/// веере не вызывается: его финальная ошибка (`finals`) входит в
/// агрегат повторно. Возврат: успешное тело, если есть; причины по
/// исполнителям и флаг «весь веер — not-found класс» (#2496).
async fn export_fan(
    all: &[(String, Gateway)],
    id: &str,
    budget: &mut [usize],
    finals: &mut [Option<UsecaseError>],
) -> (Option<String>, Vec<String>, bool) {
    let mut failures: Vec<String> = Vec::new();
    let mut all_not_found = !all.is_empty();
    for (idx, (name, gateway)) in all.iter().enumerate() {
        if budget[idx] >= EXPORT_TRANSPORT_BUDGET {
            if let Some(e) = &finals[idx] {
                all_not_found &= matches!(e, UsecaseError::SessionNotFound(_));
                failures.push(format!("«{name}»: {e}"));
            }
            continue;
        }
        match export_one(gateway, id, &mut budget[idx], &mut finals[idx]).await {
            Ok(text) => return (Some(text), failures, all_not_found),
            Err(e) => {
                all_not_found &= matches!(e, UsecaseError::SessionNotFound(_));
                failures.push(format!("«{name}»: {e}"));
            }
        }
    }
    (None, failures, all_not_found)
}

/// Отказ скана префикса рядом с агрегатом точного веера (#3019): обе
/// причины в одном тексте. Класс всегда `Session`, не typed not-found:
/// скан не подтверждён, вердикт session_gone по нему не выводится.
pub(crate) fn with_scan_failure(exact: UsecaseError, scan: UsecaseError) -> UsecaseError {
    UsecaseError::Session(format!("{exact}; prefix scan: {scan}"))
}

/// Один исполнитель веера (#2562): транспортный отказ повторяется к
/// нему же, пока счётчик `budget` не исчерпан; финальная ошибка —
/// в `final_err` для агрегата повторного веера.
async fn export_one(
    gateway: &Gateway,
    id: &str,
    budget: &mut usize,
    final_err: &mut Option<UsecaseError>,
) -> UsecaseResult<String> {
    loop {
        match gateway.export_session(id).await {
            Ok(text) => return Ok(text),
            Err(e) => {
                let transport = e.is_executor_transport();
                if transport {
                    *budget += 1;
                }
                *final_err = Some(e.clone());
                if !transport || *budget >= EXPORT_TRANSPORT_BUDGET {
                    return Err(e);
                }
            }
        }
    }
}

/// Громкая заглушка недоступного устройства (#2475, NFT-3): проект с
/// привязкой к выключенному/удалённому устройству спавнится в неё и
/// получает именованную ошибку — молчаливого фолбэка на дефолт нет.
#[derive(Debug)]
pub struct UnavailableGateway {
    reason: String,
}

impl UnavailableGateway {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
    fn fail<T>(&self) -> UsecaseResult<T> {
        Err(UsecaseError::Session(self.reason.clone()))
    }
}

#[async_trait]
impl AgentSessionGateway for UnavailableGateway {
    async fn create_session(&self, _spec: &SessionSpec) -> UsecaseResult<String> {
        self.fail()
    }
    async fn prompt(&self, _session: &str, _text: &str) -> UsecaseResult<()> {
        self.fail()
    }
    async fn run_command(
        &self,
        _session: &str,
        _name: &str,
        _args: &str,
        _budget_ms: u64,
    ) -> UsecaseResult<()> {
        self.fail()
    }
    async fn liveness(&self, _session: &str) -> Liveness {
        Liveness::Dead
    }
    async fn delete_session(&self, _session: &str) -> UsecaseResult<()> {
        self.fail()
    }
    fn spawn_allowed(&self) -> bool {
        false
    }
    async fn last_activity_ms(&self, _session: &str) -> UsecaseResult<Option<u64>> {
        self.fail()
    }
    async fn last_assistant_reply(&self, _session: &str) -> UsecaseResult<Option<AssistantReply>> {
        self.fail()
    }
    async fn list_sessions(&self) -> UsecaseResult<Vec<SessionInfo>> {
        self.fail()
    }
    async fn export_session(&self, _session: &str) -> UsecaseResult<String> {
        self.fail()
    }
    async fn switch_agent(&self, _session: &str, _agent: Agent) -> UsecaseResult<()> {
        self.fail()
    }
    async fn switch_model(&self, _session: &str, _model: SpawnModel) -> UsecaseResult<bool> {
        self.fail()
    }
    async fn background_busy(&self, session: &str) -> UsecaseResult<Option<u64>> {
        let _ = session;
        self.fail()
    }
    async fn context_usage_pct(
        &self,
        _session: &str,
        _model: &ModelRef,
    ) -> UsecaseResult<Option<f64>> {
        self.fail()
    }
}

#[derive(Clone)]
struct Snapshot {
    default_name: String,
    default: Gateway,
    all: Vec<(String, Gateway)>,
    by_project: HashMap<String, Gateway>,
    project_device: HashMap<String, String>,
    urls: HashMap<String, String>,
}

impl Snapshot {
    fn blank(reason: &str) -> Self {
        let stub: Gateway = Arc::new(UnavailableGateway::new(reason.to_string()));
        Self {
            default_name: String::new(),
            default: stub,
            all: Vec::new(),
            by_project: HashMap::new(),
            project_device: HashMap::new(),
            urls: HashMap::new(),
        }
    }
}

/// Фабрика гейтвея устройства по (имя, url) для динамического режима.
pub type GatewayFactory = Arc<dyn Fn(&str, &str) -> Gateway + Send + Sync>;

pub struct SessionRouter {
    snap: RwLock<Snapshot>,
    source: Option<Arc<dyn DeviceRouteSource>>,
    factory: Option<GatewayFactory>,
}

impl SessionRouter {
    /// Дефолтный исполнитель + именованные + маршруты проектов.
    /// `named` — (имя, гейтвей); повторяющиеся имена схлопываются.
    pub fn new(
        default_name: &str,
        default: Gateway,
        named: Vec<(String, Gateway)>,
        by_project: HashMap<String, Gateway>,
    ) -> Self {
        let mut all = vec![(default_name.to_string(), default.clone())];
        for (name, gateway) in named {
            if name != default_name && !all.iter().any(|(n, _)| n == &name) {
                all.push((name, gateway));
            }
        }
        let mut project_device = HashMap::new();
        for (project, gateway) in &by_project {
            for (name, g) in &all {
                if Arc::ptr_eq(g, gateway) {
                    project_device.insert(project.clone(), name.clone());
                }
            }
        }
        Self {
            snap: RwLock::new(Snapshot {
                default_name: default_name.to_string(),
                default,
                all,
                by_project,
                project_device,
                urls: HashMap::new(),
            }),
            source: None,
            factory: None,
        }
    }

    /// Один исполнитель на всё: юнит-тесты и одноконфигурационный контур.
    pub fn uniform(gateway: Gateway) -> Self {
        Self::new("default", gateway, Vec::new(), HashMap::new())
    }

    /// Динамический роутер по реестру устройств (#2475): снимок пуст
    /// до первого `refresh` (заглушка с именованной ошибкой спавна);
    /// свежесть держит вызывающий (фоновый поллинг в сервере).
    pub fn dynamic(source: Arc<dyn DeviceRouteSource>, factory: GatewayFactory) -> Self {
        Self {
            snap: RwLock::new(Snapshot::blank(
                "реестр устройств ещё не загружен — спавн недоступен",
            )),
            source: Some(source),
            factory: Some(factory),
        }
    }

    /// Пересборка снимка из источника маршрутов. Ошибка источника —
    /// Err вызывающему, прежний снимок сохраняется: доступность важнее
    /// свежести, а отказ живого гейтвея ловит union-инцидент.
    pub async fn refresh(&self) -> UsecaseResult<()> {
        let (Some(source), Some(factory)) = (&self.source, &self.factory) else {
            return Ok(());
        };
        let routes = source.device_routes().await?;
        let prev = self.snap.read().expect("router snapshot lock").clone();
        let snap = build_snapshot(&routes, &prev, factory);
        tracing::info!(
            event = "devices.snapshot",
            devices = snap.all.len(),
            default = %snap.default_name,
            bound_projects = snap.project_device.len(),
            "снимок маршрутов реестра устройств пересобран"
        );
        *self.snap.write().expect("router snapshot lock") = snap;
        Ok(())
    }

    pub fn has_dynamic_source(&self) -> bool {
        self.source.is_some()
    }

    fn snapshot(&self) -> Snapshot {
        self.snap.read().expect("router snapshot lock").clone()
    }

    /// Гейтвей исполнителя проекта; неизвестное имя — дефолтный.
    /// Привязанный к недоступному устройству проект получает заглушку
    /// (NFT-3) — фолбэка на дефолт для него нет.
    pub fn project(&self, name: &str) -> Gateway {
        let snap = self.snapshot();
        let gateway = snap
            .by_project
            .get(name)
            .cloned()
            .unwrap_or_else(|| snap.default.clone());
        let device = snap
            .project_device
            .get(name)
            .cloned()
            .unwrap_or_else(|| snap.default_name.clone());
        tracing::debug!(
            event = "devices.route",
            project = %name,
            device = %device,
            reason = if snap.by_project.contains_key(name) { "bound" } else { "default" },
            "выбор устройства спавна"
        );
        gateway
    }

    /// Имя исполнителя проекта — ключ пер-проектного зрения тика (#1263).
    /// Неизвестный проект — дефолтный исполнитель.
    pub fn project_executor_name(&self, project: &str) -> String {
        let snap = self.snapshot();
        snap.project_device
            .get(project)
            .cloned()
            .unwrap_or_else(|| snap.default_name.clone())
    }

    /// Гейтвей исполнителя по его имени в `all`.
    pub fn gateway_by_executor(&self, name: &str) -> Option<Gateway> {
        self.snapshot()
            .all
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, g)| g.clone())
    }

    /// Per-executor list: результат каждого исполнителя поимённо (#1263).
    pub async fn list_sessions_per_executor(
        &self,
    ) -> Vec<(String, UsecaseResult<Vec<SessionInfo>>)> {
        let all = self.snapshot().all;
        let mut out = Vec::with_capacity(all.len());
        for (name, gateway) in &all {
            out.push((name.clone(), gateway.list_sessions().await));
        }
        out
    }

    /// Дефолтный исполнитель (дример-спавн и прочие внепроектные спавны).
    pub fn default(&self) -> Gateway {
        self.snapshot().default
    }

    /// Гейтвей по имени исполнителя (#2007): обратная нога вопроса идёт
    /// шлюзом спрашивающего. Неизвестное имя — None.
    pub fn executor(&self, name: &str) -> Option<Gateway> {
        self.gateway_by_executor(name)
    }

    /// Union-скан живых исполнителей (#1450).
    pub async fn list_sessions_reachable(&self) -> (Vec<SessionInfo>, Vec<String>) {
        let per_exec = self.list_sessions_per_executor().await;
        merge_reachable(&per_exec)
    }

    /// Число известных исполнителей — гард «все отказали» (#1450).
    pub fn executors_total(&self) -> usize {
        self.snapshot().all.len()
    }

    /// Экспорт сессии с веером по исполнителям; префиксная ветка (#2429).
    pub async fn export_session_any(&self, session: &str) -> UsecaseResult<String> {
        self.export_session_any_tracked(session).await.0
    }

    /// Тот же веер плюс имена исполнителей снимка, по которому веер
    /// прошёл (#2496 Low): вердикт session_gone называет именно их, а не
    /// снимок на момент сборки вердикта (фоновый refresh реестра между
    /// веером и lookup мог бы назвать непробованного).
    ///
    /// Typed SessionNotFound (#2496) — только когда ВЕСЬ веер ответил
    /// not-found классом, снимок исполнителей непуст, а префиксный скан
    /// завершён без кандидатов (Ok(None) резолва) либо повторный веер по
    /// разрешённому полному id тоже весь not-found. Смешанный веер
    /// (хоть один транспортный отказ), ноль исполнителей и отказы
    /// резолва (короткий/неоднозначный префикс, неполный скан) — прежний
    /// громкий Session: сессия может жить на недоступном исполнителе.
    ///
    /// Транспортный отказ держателя повторяется к нему же в веере
    /// (#2562, бюджет EXPORT_TRANSPORT_BUDGET на исполнителя суммарно
    /// по обоим веерам); не-транспортные финалы ретрая не получают.
    pub async fn export_session_any_tracked(
        &self,
        session: &str,
    ) -> (UsecaseResult<String>, Vec<String>) {
        let all = self.snapshot().all;
        let names: Vec<String> = all.iter().map(|(name, _)| name.clone()).collect();
        // Общий бюджет транспортных отказов (#2562): счётчик и финальные
        // ошибки по индексу снимка живут через оба веера.
        let mut budget = vec![0usize; all.len()];
        let mut finals: Vec<Option<UsecaseError>> = vec![None; all.len()];
        let (found, failures, all_not_found) =
            export_fan(&all, session, &mut budget, &mut finals).await;
        if let Some(text) = found {
            return (Ok(text), names);
        }
        let aggregate = format!(
            "export_session {session} — executors: {}",
            failures.join("; ")
        );
        let exact_err = if all_not_found {
            UsecaseError::SessionNotFound(aggregate)
        } else {
            UsecaseError::Session(aggregate)
        };
        let full_id = match self.resolve_unique_prefix(session).await {
            Ok(Some(full_id)) => full_id,
            Ok(None) => return (Err(exact_err), names),
            // Скан не подменяет причину точного веера (#3019): повтор
            // инстанса читался «prefix scan incomplete» без причин исполнителей.
            Err(e) => return (Err(with_scan_failure(exact_err, e)), names),
        };
        let (found, failures, all_not_found) =
            export_fan(&all, &full_id, &mut budget, &mut finals).await;
        if let Some(text) = found {
            return (Ok(text), names);
        }
        let aggregate = format!(
            "export_session {full_id} — executors: {}",
            failures.join("; ")
        );
        (
            Err(if all_not_found {
                UsecaseError::SessionNotFound(aggregate)
            } else {
                UsecaseError::Session(aggregate)
            }),
            names,
        )
    }

    /// Префиксный резолв после отказа точного веера (#2429).
    async fn resolve_unique_prefix(&self, session: &str) -> UsecaseResult<Option<String>> {
        let Some(suffix) = session.strip_prefix("ses_") else {
            return Ok(None);
        };
        if suffix.chars().count() < 8 {
            return Err(UsecaseError::Session(format!(
                "export_session {session}: prefix too short — a ses_ prefix needs at least \
                 8 chars after ses_ (or pass the full session id)"
            )));
        }
        let mut candidates: BTreeSet<String> = BTreeSet::new();
        let mut unavailable: Vec<String> = Vec::new();
        for (name, list) in self.list_sessions_per_executor().await {
            match list {
                Ok(sessions) => {
                    candidates.extend(
                        sessions
                            .into_iter()
                            .map(|s| s.id)
                            .filter(|id| id.starts_with(session)),
                    );
                }
                Err(_) => unavailable.push(name),
            }
        }
        if candidates.contains(session) || (candidates.is_empty() && unavailable.is_empty()) {
            return Ok(None);
        }
        let known: Vec<String> = candidates.into_iter().collect();
        if known.len() > 1 {
            return Err(UsecaseError::Session(format!(
                "export_session {session}: ambiguous prefix — candidates: {}",
                known.join(", ")
            )));
        }
        if !unavailable.is_empty() {
            return Err(UsecaseError::Session(format!(
                "export_session {session}: prefix scan incomplete — executors unavailable: {}; \
                 known candidates: {}",
                unavailable.join(", "),
                if known.is_empty() {
                    "(none)".to_string()
                } else {
                    known.join(", ")
                }
            )));
        }
        Ok(known.into_iter().next())
    }

    /// Проба живых джобов сессии с веером по исполнителям (#2150).
    pub async fn background_busy_any(&self, session: &str) -> UsecaseResult<Option<u64>> {
        let mut failures: Vec<String> = Vec::new();
        for (name, gateway) in &self.snapshot().all {
            match gateway.background_busy(session).await {
                Ok(age) => return Ok(age),
                Err(e) => failures.push(format!("«{name}»: {e}")),
            }
        }
        Err(UsecaseError::Session(format!(
            "background_busy {session} — executors: {}",
            failures.join("; ")
        )))
    }

    /// Маркер running-компакции с веером по исполнителям (#2271).
    pub async fn compaction_running_any(&self, session: &str) -> UsecaseResult<Option<u64>> {
        let mut failures: Vec<String> = Vec::new();
        for (name, gateway) in &self.snapshot().all {
            match gateway.compaction_running_ms(session).await {
                Ok(started) => return Ok(started),
                Err(e) => failures.push(format!("«{name}»: {e}")),
            }
        }
        Err(UsecaseError::Session(format!(
            "compaction_running {session} — executors: {}",
            failures.join("; ")
        )))
    }

    /// Позиция контента сессии — ms последнего события хвоста журнала —
    /// с веером по исполнителям (#2961). Первый `Some` выигрывает; `None`
    /// веер не останавливает (чужой исполнитель без сессии не маскирует
    /// владельца); есть хотя бы один отказ и ни одного `Some` — `Err` с
    /// именами: отказавший мог оказаться владельцем, тишина его не скроет.
    pub async fn last_activity_any(&self, session: &str) -> UsecaseResult<Option<u64>> {
        let all = &self.snapshot().all;
        let mut failures: Vec<String> = Vec::new();
        for (name, gateway) in all {
            match gateway.last_activity_ms(session).await {
                Ok(Some(ms)) => return Ok(Some(ms)),
                Ok(None) => {}
                Err(e) => failures.push(format!("«{name}»: {e}")),
            }
        }
        if failures.is_empty() {
            return Ok(None);
        }
        Err(UsecaseError::Session(format!(
            "last_activity {session} — executors: {}",
            failures.join("; ")
        )))
    }

    /// Хвост assistant-сообщения с веером по исполнителям (#2150).
    pub async fn last_assistant_reply_any(
        &self,
        session: &str,
    ) -> UsecaseResult<Option<AssistantReply>> {
        let mut failures: Vec<String> = Vec::new();
        for (name, gateway) in &self.snapshot().all {
            match gateway.last_assistant_reply(session).await {
                Ok(reply) => return Ok(reply),
                Err(e) => failures.push(format!("«{name}»: {e}")),
            }
        }
        Err(UsecaseError::Session(format!(
            "last_assistant_reply {session} — executors: {}",
            failures.join("; ")
        )))
    }
}

/// Сборка снимка из маршрутов реестра (#2475): включённые с адресом —
/// в `all`; url не изменился — прежний гейтвей (бюджетная обёртка и
/// клиент переживают пересборку). Привязанный проект недоступного
/// устройства получает заглушку с именем устройства.
fn build_snapshot(routes: &[DeviceRoute], prev: &Snapshot, factory: &GatewayFactory) -> Snapshot {
    let usable: Vec<&DeviceRoute> = routes
        .iter()
        .filter(|r| r.enabled && !r.url.trim().is_empty())
        .collect();
    if usable.is_empty() {
        let mut snap = Snapshot::blank(
            "в реестре устройств нет включённого исполнителя с адресом — спавн недоступен",
        );
        for route in routes {
            for project in &route.projects {
                snap.by_project.insert(
                    project.clone(),
                    Arc::new(UnavailableGateway::new(format!(
                        "проект «{project}»: привязанное устройство «{}» недоступно \
                         (выключено, без адреса или удалено) — фолбэка на дефолт нет",
                        route.name
                    ))) as Gateway,
                );
                snap.project_device
                    .insert(project.clone(), route.name.clone());
            }
        }
        return snap;
    }
    // Нет usable-дефолта — громкая заглушка вместо тихого первого
    // устройства (#2475 ревью): непривязанные проекты не уезжают
    // молча на случайную ноду. Warn — только на переходе в это
    // состояние, не каждые 15 с поллинга.
    let default_route = usable.iter().find(|r| r.is_default).copied();
    if default_route.is_none() {
        if prev.default_name.is_empty() && !prev.all.is_empty() {
            tracing::debug!(
                event = "devices.no_default",
                "состояние «нет дефолта» продолжается — спавн непривязанных проектов заглушён"
            );
        } else {
            tracing::warn!(
                event = "devices.no_default",
                "в реестре нет включённого устройства по умолчанию с адресом — \
                 спавн непривязанных проектов заглушён до назначения дефолта в UI"
            );
        }
    }
    let mut all: Vec<(String, Gateway)> = Vec::new();
    let mut urls: HashMap<String, String> = HashMap::new();
    let mut gateways: HashMap<String, Gateway> = HashMap::new();
    for route in &usable {
        let gateway = match prev.all.iter().find(|(n, _)| n == &route.name) {
            Some((_, g)) if prev.urls.get(&route.name).is_some_and(|u| u == &route.url) => {
                g.clone()
            }
            _ => factory(&route.name, &route.url),
        };
        urls.insert(route.name.clone(), route.url.clone());
        gateways.insert(route.name.clone(), gateway.clone());
        all.push((route.name.clone(), gateway));
    }
    let (default_name, default_gateway) = match default_route {
        Some(route) => (
            route.name.clone(),
            gateways
                .get(&route.name)
                .expect("дефолт собран выше")
                .clone(),
        ),
        None => (
            String::new(),
            Arc::new(UnavailableGateway::new(
                "в реестре устройств нет включённого устройства по умолчанию с адресом — \
                 спавн непривязанных проектов недоступен; назначьте дефолт в экране «Устройства»",
            )) as Gateway,
        ),
    };
    let mut by_project: HashMap<String, Gateway> = HashMap::new();
    let mut project_device: HashMap<String, String> = HashMap::new();
    for route in routes {
        for project in &route.projects {
            project_device.insert(project.clone(), route.name.clone());
            let gateway = gateways.get(&route.name).cloned().unwrap_or_else(|| {
                Arc::new(UnavailableGateway::new(format!(
                    "проект «{project}»: привязанное устройство «{}» недоступно \
                     (выключено, без адреса или удалено) — фолбэка на дефолт нет",
                    route.name
                ))) as Gateway
            });
            by_project.insert(project.clone(), gateway);
        }
    }
    Snapshot {
        default_name,
        default: default_gateway,
        all,
        by_project,
        project_device,
        urls,
    }
}
