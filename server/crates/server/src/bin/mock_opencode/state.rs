use super::*;

#[derive(Clone)]
pub(super) struct MockSession {
    pub(super) id: String,
    pub(super) agent: String,
    pub(super) title: String,
    /// Родитель сессии из тела создания (#2291/#2320): живой исполнитель
    /// отдаёт дочерним ключ parentID строкой, корневым — без ключа.
    pub(super) parent_id: Option<String>,
    /// Директория сессии (location из create) — гард спавна (#1163).
    pub(super) directory: String,
    /// Модель сессии `provider/id` из create-тела — каталог /model (#1221).
    pub(super) model: String,
    /// Вариант модели из create-тела — GET /session (:model-switched #1923).
    pub(super) model_variant: Option<String>,
    pub(super) updated_ms: u64,
    pub(super) outcome: String,
    pub(super) tokens_in: u64,
    pub(super) tokens_out: u64,
    /// «работа» ещё идёт (agent-режим).
    pub(super) busy: bool,
    /// time.busy/time.idle API (Started/idle): busy ⟺ busy_ms > idle_ms
    /// (нулевое значение = нет события); слот держится, пока свеж updated_ms
    /// (#1231, зомби-гард #409, живость #1547).
    pub(super) busy_ms: u64,
    pub(super) idle_ms: u64,
    pub(super) dead: bool,
    /// Реплай для message_tail: (created_ms, текст) — бот-контур (#1150)
    /// читает хвост как ответ сессии.
    pub(super) reply: Option<(u64, String)>,
    /// Многосообщный ход (#1209): момент промпта с маркером «turn probe».
    /// Хвост строится фазами пробы: стрим → ловушка (шаг finish='tool-calls')
    /// → финал (finish='stop').
    pub(super) turn_ms: Option<u64>,
    /// Shell-сообщения сессии (created_ms, команда, вывод): живой носитель
    /// opencode 2.3.2 — POST /session/:id/shell → 204, в ленте type shell
    /// со stdout; user-сообщений и assistant-поворота нет, токены 0.
    pub(super) shell_messages: Vec<(u64, String, String)>,
    /// Незавершённая компакция (#1857, контроль-ручка e2e): created_ms
    /// running-компакции — свежайшее сообщение хвоста (сталл-гейт
    /// компакции видит маркер). None — компакции нет.
    pub(super) compaction_ms: Option<u64>,
    /// Завершённая компакция (#1993): сообщение type compaction в хвосте
    /// уводит активность сессии вперёд вердикта (геометрия саммари).
    pub(super) compacted_ms: Option<u64>,
}

#[derive(Default)]
pub(super) struct Store {
    pub(super) sessions: Mutex<HashMap<String, MockSession>>,
    /// Сценарные вердикты ревью (MOCK_VERDICTS), расходуются по порядку.
    pub(super) verdicts: Mutex<Vec<String>>,
    /// lost-ручка стенда #1288 (динамическая, POST /api/lost): сессии с
    /// этой directory в классе lost — GET 200 (probe Alive), list
    /// скрывает, prompt/switch_agent → 404. Живой T2-стенд
    /// lost-маршрутизации («сессии нет в списке, доставка отказывает»);
    /// включается ПОСЛЕ успешного спавна — начальный промпт не задет.
    pub(super) lost_directory: Mutex<String>,
    /// MOCK_PROMPT_404_AFTER: после N успешных доставок все следующие
    /// prompt → 404 при живом list — serve-рассинхрон инцидента #16
    /// (десинк-стенд lost-контура).
    pub(super) prompt_404_after: u64,
    pub(super) prompt_ok: AtomicU64,
    /// Адмиссии нативного компакта (#1221): id сессий по порядку —
    /// наблюдаемость e2e-фазы компакта.
    pub(super) compacts: Mutex<Vec<String>>,
    /// Окна фаз turn-хвоста (мс): MOCK_TURN_STREAM_MS / MOCK_TURN_TRAP_MS.
    /// Дефолты — под поллинг раннера 2с (reply_poll_ms); контракт-тест
    /// формы (#1254) растягивает окно стрима — проба детерминированно
    /// попадает в фазу. Форма фаз от окон не зависит (пин #1254).
    pub(super) turn_stream_ms: u64,
    pub(super) turn_trap_ms: u64,
    /// Статус записи `uwuwu` в GET /mcp (#2519): дефолт connected
    /// (env MOCK_MCP_STATUS при старте; пустая строка Store::default —
    /// тот же connected в хендлере). Переключение посреди сценария —
    /// контрольный POST /api/mcp/status (прецедент set_compaction_marker).
    pub(super) mcp_status: Mutex<String>,
    /// Записанные переходы MCP (#2658): (действие, сервер, директория)
    /// в порядке вызовов — наблюдаемость стенд-пинов актуализации
    /// снимка (GET /api/mcp/transitions).
    pub(super) mcp_transitions: Mutex<Vec<(String, String, String)>>,
    /// Терминальный хвост хода (#2793): ручка POST
    /// /api/session/{id}/turn-outcome; отдельная карта — структура
    /// MockSession не растёт, старые тесты формы не затронуты.
    pub(super) terminal_turns: Mutex<HashMap<String, super::terminal::TerminalTurn>>,
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub(super) fn cfg(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

pub(super) fn session_is_lost(store: &Store, directory: &str) -> bool {
    let lost = store.lost_directory.lock().expect("lost").clone();
    !lost.is_empty() && directory == lost
}
