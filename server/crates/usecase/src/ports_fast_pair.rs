//! Батч мастер-пары fast-задач (uwuwu#3258): тип состояния. Вынесен из
//! ports.rs — канон размеров (uwuwu#2333).

/// Батч мастер-пары fast-задач (uwuwu#3258): одна ветка, один PR, строки
/// одной пары. Персистентен в state.json по ключу «проект» — переживает
/// рестарт сервера; привязки сессий пары живут в общей карте мастер-
/// привязок (роль x проект).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FastBatch {
    /// Минимальный номер строк на момент открытия: env `~/agents-env/<anchor>`,
    /// ветка `work/task-<anchor>`.
    pub anchor: u64,
    /// Номера строк батча (включая ушедшие в Review/Needs attention).
    pub tasks: Vec<u64>,
    /// Статусы строк батча на момент последней доставки промпта девелопера
    /// (номер, статус; по возрастанию номера) — счётчик затихания (правило 7).
    pub dev_snapshot: Vec<(u64, String)>,
    /// То же для промпта ревьювера.
    pub review_snapshot: Vec<(u64, String)>,
    /// Подряд идущие «пустые» ходы после доставленного промпта (idle, работа
    /// есть, статусы не изменились); порог 3 — парковка.
    pub dev_idle_rounds: u32,
    pub review_idle_rounds: u32,
    /// Подряд раундов ревью с возвратом правок (кап — review_round_cap).
    pub review_rounds: u32,
    /// ms открытия батча.
    pub opened_ms: u64,
    /// В батче нет строк в работе (In Progress, Result review). Смысл —
    /// условие закрытия батча; плечо automerge строк пары не мержит никогда
    /// (uwuwu#3398: PR батча мержит девелопер пары). Пересчитывается
    /// проходом каждый тик.
    pub merge_ready: bool,
    /// Env батча подготовлен (`task-env <anchor>`).
    pub env_ready: bool,
}
