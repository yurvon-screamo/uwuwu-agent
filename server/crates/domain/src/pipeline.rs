//! Конвейер: доменная служба над задачами — решение тика, гейты
//! спавн-политики (CUP/пик), круги ревью. Состояние живёт в задачах
//! и персистентном state тика (счётчики петель и ревью-раундов);
//! правила — здесь. Чистые функции.

use crate::task::{Priority, Slot, Status, Task};

/// Минуты суток UTC + день недели (1..=7, понедельник = 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UtcMinute {
    pub minute_of_day: u32,
    pub weekday: u32,
}

/// Пик-окно GLM: будни [start, end) минут UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PeakWindow {
    pub enabled: bool,
    pub start_min: u32,
    pub end_min: u32,
}

impl PeakWindow {
    pub fn holds(self, now: UtcMinute) -> bool {
        self.enabled
            && now.weekday <= 5
            && now.minute_of_day >= self.start_min
            && now.minute_of_day < self.end_min
    }
}

/// Спавн-политика конвейера: кап активных LLM-задач + пик-окно.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpawnPolicy {
    pub cup: usize,
    pub peak: PeakWindow,
}

/// Решение тика по одной задаче. Диагностические строки — не здесь:
/// слой исполнения (сервер) логирует своими словами по доменной семантике.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Спавн агента стадии (сессии нет).
    Spawn { slot: Slot },
    /// Автомерж: проба PR → мерж (строка остаётся в Review) / bounce (#1232).
    Automerge,
    /// Строка-наблюдение: чего она ждёт по канону.
    Observe { awaits: Awaits },
}

/// Семантика ожидания строки (канон «кто держит мяч»): без слов,
/// словами это скажет слой логирования.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Awaits {
    /// Стадия ведётся живой сессией (мяч у агента стадии).
    StageSession,
    /// Мяч у владельца: приёмка Review, Needs attention, черновик Draft и
    /// проработанный Todo (выбор Design / fast-track).
    Owner,
    /// Вход в конвейер: Analys ждёт аналитика, Review Analys — ревьювера
    /// аналитики.
    Entry,
    /// Крон-мастер либо парковка (Wait).
    Schedule,
    /// Терминальный статус (Done/Deleted).
    Terminal,
    /// Без статуса: легаси-черновик, конвейер не трогает.
    Untracked,
}

/// Чего ждёт строка вне спавна/автомержа.
pub fn awaits(status: Status) -> Awaits {
    match status {
        Status::Design
        | Status::ReviewPlan
        | Status::InProgress
        | Status::ReviewResult
        | Status::Testing
        | Status::ReviewTesting => Awaits::StageSession,
        Status::UserReview | Status::NeedsAttention => Awaits::Owner,
        Status::Draft => Awaits::Owner,
        Status::Todo => Awaits::Owner,
        Status::Analys | Status::ReviewAnalys => Awaits::Entry,
        Status::Wait => Awaits::Schedule,
        Status::Done | Status::Deleted => Awaits::Terminal,
        Status::Empty => Awaits::Untracked,
    }
}

/// Вердикт гейта спавн-политики.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    Allowed,
    /// Очередь CUP: активных ≥ капа.
    HeldCup {
        active: usize,
        cap: usize,
    },
    /// Пик-окно: не-high заморожен до конца окна.
    DeferredPeak,
}

/// Решение по задаче: какой актёр стадии нужен тикум.
/// direct-строка (#1357) гасит только спавн-ветку: фабрика по ней никого
/// не спавнит (работа идёт в сессии поручения); automerge-ветка живёт
/// без изменений — ручной Automerge on мержит direct-строку как обычную.
pub fn decide(task: &Task) -> Action {
    if let Some(slot) = task.stage_needs_spawn().filter(|_| !task.direct()) {
        return Action::Spawn { slot };
    }
    if task.automerge_ready() {
        return Action::Automerge;
    }
    Action::Observe {
        awaits: awaits(task.status()),
    }
}

/// Гейт спавна: пик-окно держит не-high, CUP держит сверх капа.
/// `high_bypass` — право high-приоритета проходить окно; для ревьюер-
/// стадий оно снято (#2206): даже high ждёт конца пика.
pub fn gate(
    task: &Task,
    action: &Action,
    policy: SpawnPolicy,
    active: usize,
    now: UtcMinute,
) -> Gate {
    gate_with_high_bypass(task, action, policy, active, now, true)
}

/// Тот же гейт с явным правом high-обходa. Чистая функция: решение о
/// праве принимает слой, который знает слот и модель этапа.
pub fn gate_with_high_bypass(
    task: &Task,
    action: &Action,
    policy: SpawnPolicy,
    active: usize,
    now: UtcMinute,
    high_bypass: bool,
) -> Gate {
    let Action::Spawn { .. } = action else {
        return Gate::Allowed;
    };
    if policy.peak.holds(now) && (!high_bypass || task.priority() != Priority::High) {
        return Gate::DeferredPeak;
    }
    if active >= policy.cup {
        return Gate::HeldCup {
            active,
            cap: policy.cup,
        };
    }
    Gate::Allowed
}

/// Правило жертвы преемпшена CUP (#1259): понижение приоритета активной
/// строки отдаёт слот кандидату строже нижнего ранга. Жертва — только
/// низкоприоритетный актив (Low/Empty): high/medium не гасятся никогда,
/// сайдкары/кроны/боты/ручные сессии вне множества жертв (они не строки
/// доски — отбор жертв живёт в тике поверх этого правила).
pub fn can_preempt(waiter: Priority, victim: Priority) -> bool {
    matches!(victim, Priority::Low | Priority::Empty) && waiter.rank() < victim.rank()
}

/// Порядок кандидатов тика (#1586 — владелец 24.11.2026: «Приоритет на
/// задачи которые уже были ранее взяты в работу?»): продолжение начатой
/// строки раньше нового кандидата. Продолжение — строка стадии, чья
/// работа уже начата: сессия на слоте стадии (живая — wakeup/мягкий
/// пинг, мёртвая — respawn) или статус глубже входной Design-стадии.
/// Новый кандидат — Design без сессии (первый спавн); не-stage строки —
/// не кандидаты (слот не потребляют). Вход — снапшот строки после
/// enrichment, до round_transition.
pub fn is_continuation(task: &Task) -> bool {
    let Some(slot) = task.stage_slot() else {
        return false;
    };
    task.session_of(slot).is_some() || task.status() != Status::Design
}

/// Шаг цикл-гварда ревью-контура на статус-переходе строки.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewRoundStep {
    /// Констатация N-го подряд request_changes; escalate — кап достигнут,
    /// раунд N+1 не назначается.
    Count { escalate: bool },
    /// Строка вышла из цикла (approve, Needs attention, доработка плана):
    /// счётчик с нуля.
    Reset,
    /// Переход не про счётчик ревью-раундов.
    None,
}

/// Структурированный вердикт ревьювера на статусном переходе (#1837):
/// канал перехода читает структуру, не тексты (узкая ревизия ADR-106).
/// Отсутствие вердикта (нет значения
/// в `Option<ReviewVerdict>`) — ход не ревьювера (владелец, фабрика,
/// дев): счёт как раньше.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewVerdict {
    Approve,
    RequestChanges,
}

impl ReviewVerdict {
    /// Ключ значения тула `task_edit.verdict`.
    pub fn key(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::RequestChanges => "request_changes",
        }
    }

    /// Парсинг значения тула; неизвестный ключ — отсутствие вердикта.
    pub fn parse(key: &str) -> Option<Self> {
        let keys = [
            (Self::Approve, "approve"),
            (Self::RequestChanges, "request_changes"),
        ];
        keys.iter().find(|(_, k)| *k == key).map(|(v, _)| *v)
    }
}

/// Классификация статус-перехода для цикл-гварда ревью-контура (#1311).
/// Считаются переходы «ревьювер вернул строку в работу»: ReviewResult →
/// InProgress, ReviewPlan → Design и ReviewTesting → Testing (#1413) —
/// по статусам; вердикт приходит структурой канала перехода, тексты не
/// интерпретируются (ADR-106, узкая ревизия #1837).
/// Approve на счётной паре разрывает серию «подряд request_changes» —
/// сброс; без вердикта или с request_changes — счёт как раньше. Выход
/// из пары цикла в любой другой статус (approve, Needs attention,
/// терминальные, возврат на доработку плана) — сброс; ре-вход в
/// ревью-статус — не событие.
pub fn review_round_step(
    prev: Option<Status>,
    current: Status,
    rounds: u32,
    verdict: Option<ReviewVerdict>,
    cap: u32,
) -> ReviewRoundStep {
    use Status::{Design, InProgress, ReviewPlan, ReviewResult, ReviewTesting, Testing};
    let Some(prev) = prev else {
        return ReviewRoundStep::None;
    };
    let count = |next: u32| ReviewRoundStep::Count {
        escalate: next >= cap,
    };
    match (prev, current) {
        (ReviewResult, InProgress) | (ReviewPlan, Design) | (ReviewTesting, Testing) => {
            if verdict == Some(ReviewVerdict::Approve) {
                ReviewRoundStep::Reset
            } else {
                count(rounds + 1)
            }
        }
        (ReviewResult, cur) if cur != ReviewResult && cur != InProgress => ReviewRoundStep::Reset,
        (InProgress, cur) if cur != ReviewResult && cur != InProgress => ReviewRoundStep::Reset,
        (ReviewPlan, cur) if cur != ReviewPlan && cur != Design => ReviewRoundStep::Reset,
        (Design, cur) if cur != ReviewPlan && cur != Design => ReviewRoundStep::Reset,
        (ReviewTesting, cur) if cur != ReviewTesting && cur != Testing => ReviewRoundStep::Reset,
        // движение внутри пар (ре-вход в ревью) и прочие статусы
        _ => ReviewRoundStep::None,
    }
}

/// Attention-механика (директива владельца 15.11): спавн слота при
/// неизменном статусе строки — повтор; третий повтор = петля, строка
/// эскалируется владельцу (Needs attention), конвейер её бросает.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnLoop {
    status: Status,
    repeats: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopOutcome {
    /// Спавн допустим.
    Continue,
    /// Петля: Needs attention + коммент, спавн запрещён.
    Escalate,
}

impl SpawnLoop {
    pub fn new(status: Status) -> Self {
        Self { status, repeats: 0 }
    }

    /// Зарегистрировать очередной спавн слота; смена статуса строки
    /// (прогресс конвейера) обнуляет счётчик.
    pub fn register_spawn(&mut self, current: Status) -> LoopOutcome {
        if current != self.status {
            self.status = current;
            self.repeats = 0;
        }
        self.repeats += 1;
        // Порог 4 (владелец 16.11): сложные задачи легитимно ходят кругами —
        // >4 повторов без прогресса статуса = петля
        if self.repeats > 4 {
            LoopOutcome::Escalate
        } else {
            LoopOutcome::Continue
        }
    }

    /// Текущий счётчик повторов.
    pub fn repeats(&self) -> u32 {
        self.repeats
    }

    /// Статус, при котором считали.
    pub fn status(&self) -> Status {
        self.status
    }
}

#[cfg(test)]
mod tests {

    const CAP: u32 = 7;
    use super::*;

    fn task(status: Status) -> Task {
        Task::new(7, "t".into(), status)
    }

    /// #1586: матрица классификатора «продолжение начатой». Новое —
    /// Design с пустым слотом; всё остальное со слотом стадии —
    /// продолжение; не-stage строки — не кандидаты (тир нематериален,
    /// компаратор тотален).
    #[test]
    fn is_continuation_matrix() {
        use Slot::{Design, Dev, PlanReview, ResultReview, Test, TestReview};
        // новый кандидат: Design без сессии
        assert!(!is_continuation(&task(Status::Design)));
        // Design с сессией (живой или мёртвой) — стадия начата
        let mut started = task(Status::Design);
        let mut f = crate::TaskFields::default();
        f.set_session(Design, crate::SessionRef::parse("ses_d").unwrap());
        started.apply_fields(f);
        assert!(is_continuation(&started));
        // глубокие стадии: продолжение с сессией и без
        for (status, slot) in [
            (Status::ReviewPlan, PlanReview),
            (Status::InProgress, Dev),
            (Status::ReviewResult, ResultReview),
            (Status::Testing, Test),
            (Status::ReviewTesting, TestReview),
        ] {
            assert!(
                is_continuation(&task(status)),
                "{status:?} без сессии — статус глубже входной стадии"
            );
            let mut t = task(status);
            let mut f = crate::TaskFields::default();
            f.set_session(slot, crate::SessionRef::parse("ses_x").unwrap());
            t.apply_fields(f);
            assert!(is_continuation(&t), "{status:?} с сессией");
        }
        // не-stage строки — не кандидаты
        for status in [
            Status::UserReview,
            Status::NeedsAttention,
            Status::Todo,
            Status::Analys,
        ] {
            assert!(!is_continuation(&task(status)), "{status:?} вне стадий");
        }
    }

    #[test]
    fn can_preempt_matrix() {
        // Жертвы — только Low/Empty; жертву гасит строго высший кандидат
        use Priority::{Empty, High, Low, Medium};
        assert!(can_preempt(High, Low));
        assert!(can_preempt(Medium, Low));
        assert!(can_preempt(High, Empty));
        assert!(can_preempt(Medium, Empty));
        assert!(can_preempt(Low, Empty));
        // гарды: high/medium не гасятся никогда
        assert!(!can_preempt(High, High));
        assert!(!can_preempt(High, Medium));
        // равный и низший кандидат слот не отбирает
        assert!(!can_preempt(Medium, Medium));
        assert!(!can_preempt(Low, Low));
        assert!(!can_preempt(Empty, Low));
    }

    #[test]
    fn spawn_loop_escalates_after_four_repeats() {
        // Порог владельца 16.11: >4 повторов без прогресса = петля;
        // сложные задачи легитимно ходят кругами до 4 включительно
        let mut g = SpawnLoop::new(Status::InProgress);
        for _ in 0..4 {
            assert_eq!(g.register_spawn(Status::InProgress), LoopOutcome::Continue);
        }
        assert_eq!(g.register_spawn(Status::InProgress), LoopOutcome::Escalate);
        // прогресс статуса обнуляет счётчик: смена статуса регистрируется
        // как первый повтор в новом статусе
        let mut g2 = SpawnLoop::new(Status::InProgress);
        g2.register_spawn(Status::InProgress);
        g2.register_spawn(Status::InProgress);
        assert_eq!(
            g2.register_spawn(Status::ReviewResult),
            LoopOutcome::Continue
        );
        assert_eq!(
            g2.repeats(),
            1,
            "смена статуса = первый повтор нового раунда"
        );
    }

    #[test]
    fn spawn_loop_progress_resets() {
        let mut guard = SpawnLoop::new(Status::ReviewResult);
        guard.register_spawn(Status::ReviewResult);
        guard.register_spawn(Status::ReviewResult);
        // статус поехал (прогресс конвейера) — счётчик с нуля;
        // порог 4: эскалация на пятом повторе нового раунда
        assert_eq!(guard.register_spawn(Status::Testing), LoopOutcome::Continue);
        assert_eq!(guard.repeats(), 1);
        assert_eq!(guard.register_spawn(Status::Testing), LoopOutcome::Continue);
        assert_eq!(guard.register_spawn(Status::Testing), LoopOutcome::Continue);
        assert_eq!(guard.register_spawn(Status::Testing), LoopOutcome::Continue);
        assert_eq!(guard.register_spawn(Status::Testing), LoopOutcome::Escalate);
    }

    #[test]
    fn spawn_loop_tracks_status_and_repeats() {
        let mut guard = SpawnLoop::new(Status::ReviewResult);
        guard.register_spawn(Status::ReviewResult);
        assert_eq!(guard.repeats(), 1);
        assert_eq!(guard.status(), Status::ReviewResult);
        guard.register_spawn(Status::ReviewResult);
        assert_eq!(guard.repeats(), 2);
    }

    #[test]
    fn review_rounds_count_and_escalate_at_cap() {
        // первый-шестой request_changes — счёт без эскалации; 7-й — кап
        let step = |prev, cur, rounds| review_round_step(prev, cur, rounds, None, CAP);
        assert_eq!(
            step(Some(Status::ReviewResult), Status::InProgress, 0),
            ReviewRoundStep::Count { escalate: false }
        );
        assert_eq!(
            step(Some(Status::ReviewResult), Status::InProgress, 2),
            ReviewRoundStep::Count { escalate: false }
        );
        assert_eq!(
            step(Some(Status::ReviewResult), Status::InProgress, 5),
            ReviewRoundStep::Count { escalate: false },
            "6-й подряд request_changes — ещё раунд, строка в контуре"
        );
        assert_eq!(
            step(Some(Status::ReviewResult), Status::InProgress, 6),
            ReviewRoundStep::Count { escalate: true },
            "7-й подряд request_changes — эскалация вместо 8-го раунда"
        );
        // план-контур: тот же счёт и тот же кап
        assert_eq!(
            step(Some(Status::ReviewPlan), Status::Design, 6),
            ReviewRoundStep::Count { escalate: true }
        );
        assert_eq!(
            step(Some(Status::ReviewPlan), Status::Design, 0),
            ReviewRoundStep::Count { escalate: false }
        );
    }

    #[test]
    fn low_only_approve_transition_breaks_the_streak() {
        // #1837: Low-only approve — зелёный вердикт; кап калиброван на
        // «подряд request_changes» — approve серию разрывает, парковки нет
        let rc = Some(ReviewVerdict::RequestChanges);
        let approve = Some(ReviewVerdict::Approve);
        assert_eq!(
            review_round_step(Some(Status::ReviewResult), Status::InProgress, 0, rc, CAP),
            ReviewRoundStep::Count { escalate: false }
        );
        assert_eq!(
            review_round_step(Some(Status::ReviewResult), Status::InProgress, 1, rc, CAP),
            ReviewRoundStep::Count { escalate: false }
        );
        assert_eq!(
            review_round_step(Some(Status::ReviewResult), Status::InProgress, 2, rc, CAP),
            ReviewRoundStep::Count { escalate: false }
        );
        assert_eq!(
            review_round_step(
                Some(Status::ReviewResult),
                Status::InProgress,
                6,
                approve,
                CAP
            ),
            ReviewRoundStep::Reset,
            "Low-only approve на 7-м переходе — сброс серии, не эскалация"
        );
        assert_eq!(
            review_round_step(
                Some(Status::ReviewTesting),
                Status::Testing,
                6,
                approve,
                CAP
            ),
            ReviewRoundStep::Reset,
            "та же пара цикла у тест-ревьювера (approve-with-notes → Testing) — сброс серии"
        );
    }

    #[test]
    fn explicit_request_changes_and_verdictless_count_alike() {
        // явный request_changes и ход без вердикта (владелец/фабрика)
        // считаются одинаково — калибровка капа не меняется
        for verdict in [None, Some(ReviewVerdict::RequestChanges)] {
            assert_eq!(
                review_round_step(
                    Some(Status::ReviewResult),
                    Status::InProgress,
                    6,
                    verdict,
                    CAP
                ),
                ReviewRoundStep::Count { escalate: true },
                "verdict {verdict:?}: 7-й переход счётной пары — кап"
            );
            assert_eq!(
                review_round_step(
                    Some(Status::ReviewTesting),
                    Status::Testing,
                    6,
                    verdict,
                    CAP
                ),
                ReviewRoundStep::Count { escalate: true },
                "verdict {verdict:?}: тест-контур — тот же кап"
            );
        }
    }

    #[test]
    fn review_verdict_parses_tool_values_only() {
        assert_eq!(
            ReviewVerdict::parse("approve"),
            Some(ReviewVerdict::Approve)
        );
        assert_eq!(
            ReviewVerdict::parse("request_changes"),
            Some(ReviewVerdict::RequestChanges)
        );
        assert_eq!(ReviewVerdict::parse("Approve"), None);
        assert_eq!(ReviewVerdict::parse(""), None);
        assert_eq!(ReviewVerdict::parse("hold"), None);
    }

    #[test]
    fn review_rounds_test_cycle_counts_resets_and_escalates() {
        // #1413: пара тест-ревью цикла — тот же счёт, тот же кап
        let step = |prev, cur, rounds| review_round_step(prev, cur, rounds, None, CAP);
        assert_eq!(
            step(Some(Status::ReviewTesting), Status::Testing, 0),
            ReviewRoundStep::Count { escalate: false }
        );
        assert_eq!(
            step(Some(Status::ReviewTesting), Status::Testing, 6),
            ReviewRoundStep::Count { escalate: true },
            "кап ревью-семейства общий: 7-й возврат тест-ревьювера — эскалация"
        );
        // approve: чисто → Review — цикл сошёлся
        assert_eq!(
            step(Some(Status::ReviewTesting), Status::UserReview, 2),
            ReviewRoundStep::Reset
        );
        // вопрос владельцу — выход из цикла
        assert_eq!(
            step(Some(Status::ReviewTesting), Status::NeedsAttention, 1),
            ReviewRoundStep::Reset
        );
        // ре-вход в ревью-статус (мимо вердикта) — не событие
        assert_eq!(
            step(Some(Status::Testing), Status::ReviewTesting, 1),
            ReviewRoundStep::None
        );
        // переходы старых пар из тест-статуса не трогаются
        assert_eq!(
            step(Some(Status::Testing), Status::InProgress, 3),
            ReviewRoundStep::None
        );
    }

    #[test]
    fn review_rounds_reentry_and_foreign_transitions_are_none() {
        let step = |prev, cur, rounds| review_round_step(prev, cur, rounds, None, CAP);
        // ре-вход в ревью (дев закончил) — не событие счётчика
        assert_eq!(
            step(Some(Status::InProgress), Status::ReviewResult, 1),
            ReviewRoundStep::None
        );
        assert_eq!(
            step(Some(Status::Design), Status::ReviewPlan, 0),
            ReviewRoundStep::None
        );
        // переходы вне пар циклов (тест-контур, вход, терминалы)
        assert_eq!(
            step(Some(Status::Testing), Status::InProgress, 3),
            ReviewRoundStep::None
        );
        assert_eq!(step(None, Status::ReviewResult, 3), ReviewRoundStep::None);
        assert_eq!(
            step(Some(Status::UserReview), Status::Done, 1),
            ReviewRoundStep::None
        );
    }

    #[test]
    fn review_rounds_reset_on_approve_and_owner_takeover() {
        let step = |prev, cur, rounds| review_round_step(prev, cur, rounds, None, CAP);
        // approve результата: ревьювер передал в тестирование — цикл сошёлся
        assert_eq!(
            step(Some(Status::ReviewResult), Status::Testing, 2),
            ReviewRoundStep::Reset
        );
        // approve плана: ревьювер запустил дева — цикл сошёлся
        assert_eq!(
            step(Some(Status::ReviewPlan), Status::InProgress, 1),
            ReviewRoundStep::Reset
        );
        // владелец вмешался (в т.ч. после эскалации)
        assert_eq!(
            step(Some(Status::InProgress), Status::NeedsAttention, 3),
            ReviewRoundStep::Reset
        );
        assert_eq!(
            step(Some(Status::ReviewResult), Status::NeedsAttention, 1),
            ReviewRoundStep::Reset
        );
        // возврат на доработку плана из ревью результата — выход из цикла
        assert_eq!(
            step(Some(Status::InProgress), Status::Design, 2),
            ReviewRoundStep::Reset
        );
        // терминалы
        assert_eq!(
            step(Some(Status::InProgress), Status::Done, 2),
            ReviewRoundStep::Reset
        );
    }

    #[test]
    fn decide_spawns_stage_without_session() {
        for status in [
            Status::Design,
            Status::ReviewPlan,
            Status::InProgress,
            Status::ReviewResult,
            Status::Testing,
        ] {
            let Action::Spawn { .. } = decide(&task(status)) else {
                panic!("{status:?}: ждали спавн")
            };
        }
    }

    #[test]
    fn decide_respects_claimed_session() {
        let mut t = task(Status::InProgress);
        t.claim(Slot::Dev, crate::task::SessionRef::parse("ses_1").unwrap())
            .unwrap();
        assert!(matches!(decide(&t), Action::Observe { .. }));
    }

    #[test]
    fn decide_direct_suppresses_spawn_only() {
        // #1357: direct гасит только спавн-ветку — фабрика никого
        // не спавнит по direct-строке; automerge-ветка жива
        for status in [
            Status::Design,
            Status::ReviewPlan,
            Status::InProgress,
            Status::ReviewResult,
            Status::Testing,
        ] {
            let mut t = task(status);
            t.set_direct(true);
            assert!(
                matches!(decide(&t), Action::Observe { .. }),
                "direct {status:?}: спавна нет"
            );
        }
        // мандат-кейс: direct в Review с automerge и PR — мерж как обычно
        let mut t = task(Status::UserReview);
        t.set_direct(true);
        t.set_automerge(true);
        t.apply_fields(crate::task::TaskFields::new(
            std::collections::BTreeMap::new(),
            crate::task::Vcs::PullRequest {
                branch: crate::task::BranchName::parse("work/task-7").unwrap(),
                url: crate::task::PrUrl::parse("https://github.com/o/r/pull/7").unwrap(),
            },
            crate::task::Priority::Empty,
            false,
        ));
        assert_eq!(
            decide(&t),
            Action::Automerge,
            "автомерж direct-строки не гасится флагом"
        );
    }

    #[test]
    fn decide_sees_direct_after_enrichment_overwrites_scan_blindness() {
        // #1616: скан доски без линкованной колонки Direct несёт
        // direct=false (set_direct не звался) — спавн-кандидат; enrichment
        // (REST-носитель) перезаписывает флаг безусловно, и decide
        // не спавнит обогащённую direct-строку
        let mut t = task(Status::InProgress);
        assert!(
            matches!(decide(&t), Action::Spawn { .. }),
            "скановая слепота: строка выглядит спавн-кандидатом"
        );
        let mut fields = crate::task::TaskFields::default();
        fields.set_direct(true);
        t.apply_fields(fields);
        assert!(t.direct(), "apply_fields донёс флаг безусловно");
        assert!(
            matches!(decide(&t), Action::Observe { .. }),
            "после enrichment direct-строка не спавнится"
        );
    }

    #[test]
    fn decide_automerge_only_with_flag() {
        let mut t = task(Status::UserReview);
        let branch = crate::task::BranchName::parse("work/x").unwrap();
        t.apply_fields(crate::task::TaskFields::new(
            std::collections::BTreeMap::new(),
            crate::task::Vcs::Branch(branch),
            crate::task::Priority::Empty,
            false,
        ));
        assert!(matches!(decide(&t), Action::Observe { .. }));
        t.set_automerge(true);
        assert_eq!(decide(&t), Action::Automerge);
    }

    #[test]
    fn decide_automerge_needs_mergeable_carrier() {
        // docs-only (нет PR и ветки) мержить нечего: строка ждёт владельца,
        // тик не прощупывает (#1232); безветочный артефакт-URL (#1155) —
        // тот же класс «нечего мержить», не гейт мержа
        let mut t = task(Status::UserReview);
        t.set_automerge(true);
        assert!(matches!(decide(&t), Action::Observe { .. }));
        t.apply_fields(crate::task::TaskFields::new(
            std::collections::BTreeMap::new(),
            crate::task::Vcs::Artifact {
                url: crate::task::PrUrl::parse("https://github.com/a/b/blob/main/docs/x.md")
                    .unwrap(),
            },
            crate::task::Priority::Empty,
            false,
        ));
        assert!(
            matches!(decide(&t), Action::Observe { .. }),
            "Artifact — не мерж-гейт"
        );
        let branch = crate::task::BranchName::parse("work/x").unwrap();
        t.apply_fields(crate::task::TaskFields::new(
            std::collections::BTreeMap::new(),
            crate::task::Vcs::Branch(branch),
            crate::task::Priority::Empty,
            false,
        ));
        assert_eq!(decide(&t), Action::Automerge);
    }

    #[test]
    fn decide_automerge_rejects_non_pull_url() {
        // docs-only с фабричной веткой: PR-ячейка несёт артефакт-URL —
        // гейт не пускает строку в automerge-пробу, тик не бончит (#1286):
        // wiki-URL (инстанс #1159) и issues-URL (инстанс #1279) —
        // не мерж-носители, строка ждёт владельца в Review
        let mut t = task(Status::UserReview);
        t.set_automerge(true);
        let fields = |url: &str| {
            crate::task::TaskFields::new(
                std::collections::BTreeMap::new(),
                crate::task::Vcs::PullRequest {
                    branch: crate::task::BranchName::parse("work/task-7").unwrap(),
                    url: crate::task::PrUrl::parse(url).unwrap(),
                },
                crate::task::Priority::Empty,
                false,
            )
        };
        t.apply_fields(fields("https://github.com/o/r/wiki/a"));
        assert!(
            matches!(decide(&t), Action::Observe { .. }),
            "wiki-URL — артефакт, не мерж-носитель"
        );
        t.apply_fields(fields("https://github.com/o/r/issues/1279"));
        assert!(
            matches!(decide(&t), Action::Observe { .. }),
            "issues-URL — артефакт, не мерж-носитель"
        );
        // настоящий PR-URL — мерж-кандидат; трейлинг-слэш допуск грубой
        // формы не рвёт (пин ревью #1286)
        t.apply_fields(fields("https://github.com/o/r/pull/7"));
        assert_eq!(decide(&t), Action::Automerge);
        t.apply_fields(fields("https://github.com/o/r/pull/7/"));
        assert_eq!(decide(&t), Action::Automerge);
    }

    #[test]
    fn awaits_semantics_of_analysis_stage() {
        // #1135: Draft/Todo — мяч владельца; Analys/Review Analys — вход
        // в конвейер (очередь сайдкара аналитики)
        assert_eq!(awaits(Status::Draft), Awaits::Owner);
        assert_eq!(awaits(Status::Todo), Awaits::Owner);
        assert_eq!(awaits(Status::Analys), Awaits::Entry);
        assert_eq!(awaits(Status::ReviewAnalys), Awaits::Entry);
    }

    #[test]
    fn review_testing_is_stage_session() {
        // #1413: стадия ждёт сессию слота, не мяч владельца
        assert_eq!(awaits(Status::ReviewTesting), Awaits::StageSession);
    }

    #[test]
    fn analysis_statuses_are_not_active_and_have_no_slot() {
        // территория сайдкара: CUP и пик-окно не задеваются, спавн — не тик
        assert!(!Status::Analys.is_active());
        assert!(!Status::ReviewAnalys.is_active());
        assert_eq!(task(Status::Analys).stage_slot(), None);
        assert_eq!(task(Status::ReviewAnalys).stage_slot(), None);
        assert!(matches!(
            decide(&task(Status::Analys)),
            Action::Observe { .. }
        ));
    }

    #[test]
    fn gate_holds_cup_and_peak() {
        let policy = SpawnPolicy {
            cup: 2,
            peak: PeakWindow {
                enabled: true,
                start_min: 360,
                end_min: 600,
            },
        };
        let in_peak = UtcMinute {
            minute_of_day: 540,
            weekday: 3,
        };
        let off_peak = UtcMinute {
            minute_of_day: 100,
            weekday: 3,
        };
        let t = task(Status::InProgress);
        let spawn = decide(&t);

        assert_eq!(gate(&t, &spawn, policy, 0, in_peak), Gate::DeferredPeak);
        assert_eq!(
            gate(&t, &spawn, policy, 2, off_peak),
            Gate::HeldCup { active: 2, cap: 2 }
        );

        let mut high = task(Status::InProgress);
        high.set_priority(Priority::High);
        assert_eq!(
            gate(&high, &decide(&high), policy, 0, in_peak),
            Gate::Allowed
        );
        assert_eq!(
            gate(&t, &Action::Automerge, policy, 2, in_peak),
            Gate::Allowed
        );
    }

    #[test]
    fn peak_weekday_and_bounds() {
        let peak = PeakWindow {
            enabled: true,
            start_min: 360,
            end_min: 600,
        };
        assert!(peak.holds(UtcMinute {
            minute_of_day: 360,
            weekday: 1
        }));
        assert!(peak.holds(UtcMinute {
            minute_of_day: 599,
            weekday: 5
        }));
        assert!(!peak.holds(UtcMinute {
            minute_of_day: 600,
            weekday: 3
        }));
        assert!(!peak.holds(UtcMinute {
            minute_of_day: 540,
            weekday: 6
        }));
        let off = PeakWindow {
            enabled: false,
            start_min: 0,
            end_min: 1440,
        };
        assert!(!off.holds(UtcMinute {
            minute_of_day: 540,
            weekday: 3
        }));
    }
}
