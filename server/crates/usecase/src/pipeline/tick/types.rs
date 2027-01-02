use serde::Serialize;
use uwuwu_domain::SpawnPolicy;

/// Кулдаун спавна слота строки — [pipeline] spawn_cooldown_ms (uwuwu#1798).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Observe,
    Live,
}

/// Доска в плане тика: всё, что нужно оркестрации об окружении проекта.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardPlan {
    pub project: String,
    pub board: String,
    /// Репо проекта (PR-пробы/мерж).
    pub repo: String,
    /// Мастер-чекаут проекта на исполнителе (cwd bootstrap-сессии).
    pub checkout: String,
    /// Корень env задач на исполнителе (~/agents-env).
    pub env_root: String,
    /// Применимость watcher красного master (uwuwu#2492): явный
    /// пер-проектный флаг конфига. Доска без него пропускается
    /// проходом до любой пробы — вендор по строке репо не угадывается.
    pub master_ci_applies: bool,
    /// Мастер-пара fast-задач (uwuwu#3258): проект поименован в `[fast_pair]`
    /// projects. Default off — fast-строки идут построчным контуром.
    pub fast_pair: bool,
}

impl BoardPlan {
    /// Env root of a row. The spawn guard accepts sessions in this root
    /// and in its repo/ worktree during the rollout.
    pub fn env_dir(&self, number: u64) -> String {
        format!("{}/{}", self.env_root, number)
    }

    /// Worktree of a row: the starting directory of a stage session, so
    /// the project's AGENTS.md and pinned toolchain load at session start.
    pub fn env_repo_dir(&self, number: u64) -> String {
        format!("{}/repo", self.env_dir(number))
    }
}

/// План тика: режим + политика + доски.
#[derive(Debug, Clone)]
pub struct TickPlan {
    pub mode: Mode,
    pub policy: SpawnPolicy,
    pub boards: Vec<BoardPlan>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TickOutcome {
    pub actions_failed: usize,
    /// Транспортные отказы исполнителя (#1980): уходят в громкость потерь
    /// работы. GitHub-мутации и логические отказы ответа сюда не попадают.
    /// Счёт ведётся в точке `log_action_failed`, отдельно от `actions_failed`.
    pub transport_losses: usize,
    /// Номера строк транспортных отказов — один коммент на строку на эпизод
    /// публикует tick_loop; дедуп по номеру хранится там же.
    pub transport_loss_rows: Vec<u64>,
    pub rows_total: usize,
    pub spawns_allowed: usize,
    pub spawns_done: usize,
    pub held_cup: usize,
    pub deferred_peak: usize,
    pub observed: usize,
    pub wakeups: usize,
    /// Будильников/респавнов, отложенных политикой (пик/CUP — #1200).
    pub wakeups_deferred: usize,
    /// Принятых форжем мержей автомержа: строка остаётся в Review (#1232).
    /// Ok шлюза = «мерж или нативное расписание Gitea» (#1848): пока
    /// required-чеки висят, каждый тик ретраит 409 already-scheduled и
    /// инкрементирует — это счётчик принятий, не фактов мержа; факт
    /// добирает probe (Merged). Имя несёт семантику: не «merged».
    pub automerge_accepted: usize,
    /// Семантических bounce автомержа (red CI / конфликт / PR не найден /
    /// closed / merge fail / отказ дозаполнения ячейки): исход «мерж не
    /// состоялся, причина на строке» — наблюдаемость исходов (#1519).
    /// Инкремент — единая точка в actions::bounce; pending/no-op не
    /// считаются. Транспортный Err пробы/мержа сюда не попадает: он
    /// пробрасывается из тика (\`tick.failed\`) и счётчиков не несёт.
    pub automerge_bounced: usize,
    /// Строк, переведённых в Needs attention спавн-петлёй.
    pub attention_flagged: usize,
    /// Строк, запаркованных гардом классовой пары `Direct` + укороченная
    /// глубина (#1933/#2163): пара объяснена владельцу комментом,
    /// укороченный контур не стартует. Read-лаг подтверждения тоже
    /// считается.
    /// Автопингов сталл-детекта (ход завершён, статус не переведён).
    pub stall_pings: usize,
    /// Мягких пингов (idle-сессия, прямой промпт — санкция владельца 16.11).
    pub soft_pings: usize,
    /// Мягких пингов, отложенных гейтом запуска: CUP-кап (#1313) или
    /// пик-окно целевого провайдера (#2206). Причина различима в логе
    /// событиями `stall.soft_ping_held_cup` / `stall.soft_ping_held_peak`;
    /// слот не выдан, mark не пишется — ретрай следующим тиком.
    pub soft_pings_deferred: usize,
    /// Строк, переведённых в Needs attention сталл-детектом.
    pub stall_flagged: usize,
    /// Мёртвых/транзиентно отказавших ходов, возвращённых в стадию
    /// комментарием вместо парковки (#2793, граница MAX_TURN_RETURNS).
    pub turn_returned: usize,
    /// Тишин, классифицированных незавершённой компакцией (#1857):
    /// сталл-механика (пинги/парковка) не применялась, сигнал —
    /// отдельным контуром (`stall.compaction_running` в журнале).
    pub compaction_running: usize,
    /// Строк, снятых с раунда капом ревью-раундов (#1311).
    pub review_flagged: usize,
    /// Удержаний и парковок гейта повторного тестирования (#2526):
    /// вход в Testing на неизменном HEAD после fail не спавнится —
    /// первое удержание возвращает строку в In Progress, второе
    /// паркует в Needs attention.
    pub tester_gate_flagged: usize,
    /// Строк, запаркованных порогом потерянных доставок (#1288).
    pub session_lost_flagged: usize,
    /// Отложенные политикой (пик/CUP) respawn'ы потерянных сессий (#1288):
    /// отдельно от будильников (\`wakeups_deferred\`).
    pub lost_deferred: usize,
    /// Busy-сессии исполнителя по union-скану на старте тика (или
    /// статусный фолбэк-подсчёт при недоступности скана) — наблюдаемость
    /// единого капа (#1231).
    pub sessions_busy: usize,
    /// Спавнов, удержанных гардом «одна живая сессия на строку» (#1163).
    pub held_live: usize,
    /// Спавнов, удержанных слепотой: список исполнителя проекта недоступен,
    /// спавн без зрения невозможен (#1263).
    pub held_blind: usize,
    /// Plain-спавнов, удержанных префлайтом MCP (#2519, UC-1): сессия не
    /// создана, ход не стартовал; ретрай следующим тиком без
    /// actions_failed. Respawn-путь счётчика не несёт (событие +
    /// откат луп-гварда в respawn_dead_stage).
    pub held_mcp_preflight: usize,
    /// Гашений low/empty-активов при отдаче слота кандидату (#1259).
    pub preempts: usize,
    /// Прерванных идущих ходов целевого провайдера в пик-окне (#2206):
    /// abort без delete и без снятия ячейки — ход stopped, сессия жива.
    pub peak_aborts: usize,
    /// Строк, пропущенных тиком при отказе enrichment (#1163): решение
    /// по невидимым ячейкам — источник дублей, ждём следующий тик.
    pub enrich_skipped: usize,
    /// Строк на лимитной паузе (#1477): гейт классифицировал тишину как
    /// исчерпание окна подписки — пинги/эскалация не выполняются, сигнал
    /// массовости — tick_loop (main.rs).
    pub limit_paused: usize,
    /// Строк с живым фоновым джобом (#1823): гейт подавил сталл-проход —
    /// running-джоб моложе горизонта (вид не фильтруется: любой
    /// running-вид = жизнь), пинги/эскалация не выполняются. Сигнал
    /// массовости не нужен: подавление — норма контура, не деградация.
    pub live_job_suppressed: usize,
    /// Строк, пропущенных по памяти последнего живого джоба (uwuwu#3009
    /// срез 3): текущая проба пуста, но подавляющая проба недавнего тика
    /// (та же сессия) держит тишину короче порога от её момента.
    pub live_job_recent: usize,
    /// Строк с недостоверной пробой активности исполнителя (Err): отказ
    /// сталл-прохода строки — без эскалации и записи каунтеров (#1281).
    pub probe_failed: usize,
    /// Имена executor'ов с транспортным отказом union-скана (#1312):
    /// громкость (порог/анти-повтор) и ТГ-сигнал — tick_loop (main.rs);
    /// тик несёт факт поимённо, дубль-детекции нет.
    pub executors_failed: Vec<String>,
    /// Доски плана, чей снапшот не прочитан (транспортный отказ после
    /// ретрая #1330): строки пропущены до следующего тика (#1503).
    /// Полный отказ (не прочитана ни одна) — Err наверх (tick.failed),
    /// сюда не попадает.
    pub boards_failed: Vec<String>,
    /// Вопросы агентов (#2007): доставленные в сессию роли.
    pub questions_delivered: usize,
    /// Вопросы, отложенные гейтами (CUP/пик/занятая цель/неизвестная
    /// liveness) — повтор следующим тиком без потерь.
    pub questions_deferred: usize,
    /// Вопросы, отложенные правилом порядка: цель ждёт стадийную доставку.
    pub questions_order_deferred: usize,
    /// Вопросы с исходом «ответа нет» (TTL, мёртвая цель).
    pub questions_unanswered: usize,
    /// Ответы/исходы, доставленные спрашивающему.
    pub answers_delivered: usize,
    /// Ответы, отложенные CUP/занятой сессией спрашивающего.
    pub answers_deferred: usize,
    /// Ответы, отложенные порядком: строка спрашивающего ждёт стадийную
    /// доставку входа.
    pub answers_order_deferred: usize,
    /// Дрейф статуса при открытом вопросе (сигнал, не вердикт).
    pub questions_status_moved: usize,
    /// Входы доставленного вопроса (сложность/приоритет) изменились за
    /// время ожидания — модель и пик считались по живым.
    pub questions_inputs_stale: usize,
    /// Подавленных сталл-пингов: у держателя открыт вопрос (#2007).
    pub stall_question_pending: usize,
    /// Задач «master красный», заведённых watcher (uwuwu#2492).
    pub master_red_flagged: usize,
}
