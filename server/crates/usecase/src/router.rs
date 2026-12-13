//! Маршрутизатор сессий «проект → executor» (#1203): per-project гейтвеи,
//! дефолт — [executor]. Union-скан reachable (#1450): сессии живых
//! исполнителей + имена отказных — отказ одного не обнуляет зрение
//! конвейера, его строки держит пер-проектное зрение/слепой hold (#1263).

use crate::error::{UsecaseError, UsecaseResult};
use crate::ports::{AgentSessionGateway, AssistantReply, SessionInfo};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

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

pub struct SessionRouter {
    default: Gateway,
    default_name: String,
    /// Все исполнители (дефолт первым) с именами: union-сканы и warn-логи.
    all: Vec<(String, Gateway)>,
    by_project: HashMap<String, Gateway>,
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
        Self {
            default,
            default_name: default_name.to_string(),
            all,
            by_project,
        }
    }

    /// Один исполнитель на всё: юнит-тесты и одноконфигурационный контур.
    pub fn uniform(gateway: Gateway) -> Self {
        Self::new("default", gateway, Vec::new(), HashMap::new())
    }

    /// Гейтвей исполнителя проекта; неизвестное имя — дефолтный
    /// (конфиг валидируется на старте, фолбэк — на всякий случай).
    pub fn project(&self, name: &str) -> &Gateway {
        self.by_project.get(name).unwrap_or(&self.default)
    }

    /// Имя исполнителя проекта — ключ пер-проектного зрения тика (#1263):
    /// гард спавна строки читает список СВОЕГО исполнителя, отказ чужого
    /// зрение не гасит. Неизвестный проект — дефолтный исполнитель.
    pub fn project_executor_name(&self, project: &str) -> &str {
        let gateway = self.project(project);
        for (name, g) in &self.all {
            if Arc::ptr_eq(g, gateway) {
                return name;
            }
        }
        &self.default_name
    }

    /// Гейтвей исполнителя по его имени в `all` (#2271 срез H): нестрочная
    /// жертва найдена в списке конкретного исполнителя — гасить её обязан
    /// он, а не дефолт проекта.
    pub fn gateway_by_executor(&self, name: &str) -> Option<Gateway> {
        self.all
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, g)| g.clone())
    }

    /// Per-executor list: результат каждого исполнителя поимённо (#1263).
    /// Потребитель с пер-проектным зрением берёт результат своего
    /// исполнителя; агрегаты (CUP) сами решают union/fallback по набору.
    pub async fn list_sessions_per_executor(
        &self,
    ) -> Vec<(String, UsecaseResult<Vec<SessionInfo>>)> {
        let mut out = Vec::with_capacity(self.all.len());
        for (name, gateway) in &self.all {
            out.push((name.clone(), gateway.list_sessions().await));
        }
        out
    }

    /// Дефолтный исполнитель (дример-спавн и прочие внепроектные спавны).
    pub fn default(&self) -> &Gateway {
        &self.default
    }

    /// Гейтвей по имени исполнителя (#2007): обратная нога вопроса идёт
    /// шлюзом спрашивающего, а не проектом адресата. Неизвестное имя —
    /// None (исполнитель убран из конфига).
    pub fn executor(&self, name: &str) -> Option<&Gateway> {
        self.all
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, gateway)| gateway)
    }

    /// Union-скан живых исполнителей (#1450): сессии всех ДОСТУПНЫХ
    /// исполнителей + имена отказных. Решения по агрегату (CUP,
    /// alive-гварды) считают по тому, что видно; строки отказного
    /// исполнителя держит слепой hold (#1263) — спавн к нему невозможен,
    /// а занятые слоты мертвы вместе с ним. Полный отказ — пустой список,
    /// все имена в failed.
    pub async fn list_sessions_reachable(&self) -> (Vec<SessionInfo>, Vec<String>) {
        let per_exec = self.list_sessions_per_executor().await;
        merge_reachable(&per_exec)
    }

    /// Число известных исполнителей — гард «все отказали» у потребителей
    /// reachable-скана (кроны: файр откладывается, когда файрить некому).
    pub fn executors_total(&self) -> usize {
        self.all.len()
    }

    /// Экспорт сессии с веером по исполнителям: дефолт → остальные,
    /// первый успех выигрывает (MCP session_export без привязки к проекту).
    /// Все исполнители ответили неудачей — Err перечисляет причины КАЖДОГО
    /// (диагностика: красный дефолт не маскируется «нет сессии» на остальных).
    ///
    /// Префиксная ветка (#2429): точный экспорт ведёт себя как раньше
    /// пословно; только при полном отказе веера вход `ses_` + не меньше
    /// 8 символов после `ses_` скан-список резолвится в единственный
    /// живой id. Короткий префикс отказывается без скана (антидамп),
    /// неоднозначный — со списком id кандидатов, неполный скан не
    /// выбирает молча.
    pub async fn export_session_any(&self, session: &str) -> UsecaseResult<String> {
        let mut failures: Vec<String> = Vec::new();
        for (name, gateway) in &self.all {
            match gateway.export_session(session).await {
                Ok(text) => return Ok(text),
                Err(e) => failures.push(format!("«{name}»: {e}")),
            }
        }
        let exact_err = UsecaseError::Session(format!(
            "export_session {session} — executors: {}",
            failures.join("; ")
        ));
        let full_id = match self.resolve_unique_prefix(session).await {
            Ok(Some(full_id)) => full_id,
            Ok(None) => return Err(exact_err),
            Err(e) => return Err(e),
        };
        let mut failures: Vec<String> = Vec::new();
        for (name, gateway) in &self.all {
            match gateway.export_session(&full_id).await {
                Ok(text) => return Ok(text),
                Err(e) => failures.push(format!("«{name}»: {e}")),
            }
        }
        Err(UsecaseError::Session(format!(
            "export_session {full_id} — executors: {}",
            failures.join("; ")
        )))
    }

    /// Префиксный резолв после отказа точного веера (#2429): `Ok(Some(id))`
    /// — единственный кандидат полного скана, `Ok(None)` — вызывающий
    /// возвращает прежнюю ошибку точного веера (вход без `ses_`, ноль
    /// кандидатов при полном скане, кандидат равен входу — шаг 5 имеет
    /// приоритет над неполным сканом, шаг 6), `Err` — именованные отказы
    /// префиксной ветки (короткий/неоднозначный/неполный скан).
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

    /// Проба живых джобов сессии с веером по исполнителям (#2150): сессия
    /// живёт на одном из них, остальные отвечают SessionNotFound — первый
    /// Ok выигрывает. Все ответили Err — Err со списком причин: отказ
    /// пробы потребитель решает сам (дример — fail-open), но он не
    /// маскируется под «джобов нет». Та же ручка `background_busy`, что
    /// и в сталл-детекте, — второй механики не появляется.
    pub async fn background_busy_any(&self, session: &str) -> UsecaseResult<Option<u64>> {
        let mut failures: Vec<String> = Vec::new();
        for (name, gateway) in &self.all {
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

    /// Маркер running-компакции с веером по исполнителям (#2271, срез B):
    /// семантика `background_busy_any` — первый Ok выигрывает, все отказы —
    /// Err со списком причин. Прод-клиент читает голову хвоста журнала
    /// (limit=1): компакция не головой — проба её не видит, как и у
    /// сталл-гейта (#1857).
    pub async fn compaction_running_any(&self, session: &str) -> UsecaseResult<Option<u64>> {
        let mut failures: Vec<String> = Vec::new();
        for (name, gateway) in &self.all {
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

    /// Хвост assistant-сообщения с веером по исполнителям (#2150): первый
    /// Ok выигрывает, все отказы — Err со списком причин. Служит признаку
    /// «ход с тулой в полёте», который переживает тишину ленты.
    pub async fn last_assistant_reply_any(
        &self,
        session: &str,
    ) -> UsecaseResult<Option<AssistantReply>> {
        let mut failures: Vec<String> = Vec::new();
        for (name, gateway) in &self.all {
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
