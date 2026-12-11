//! Тик конвейера: чтение досок → домен решает → гейты → исполнение
//! через порты. Оркестрация знает слова (логи/промпты) — домен нет.

use super::actions::{LostAct, WakeAct};
use super::class_guard;
use super::stall_gates::StallAct;
use crate::error::{UsecaseError, UsecaseResult};
use crate::naming;
use crate::ports::{Clock, PrGateway, QuotaProbe, TaskBoardRepo, TickStateStore};
use crate::router::{Gateway, SessionRouter};
use crate::spawn_models::SpawnModels;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use uwuwu_domain::{
    decide, gate_with_high_bypass, spawn_guard, Action, Agent, Awaits, Gate, LoopOutcome, Priority,
    ReviewRoundStep, SessionSighting, Slot, SpawnGuard, SpawnLoop, SpawnPolicy, Status, Task,
};

/// Режим конвейера: observe — только решения в лог; live — исполнение.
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
    pub classes_conflict: usize,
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
    /// Тишин, классифицированных незавершённой компакцией (#1857):
    /// сталл-механика (пинги/парковка) не применялась, сигнал —
    /// отдельным контуром (`stall.compaction_running` в журнале).
    pub compaction_running: usize,
    /// Строк, снятых с раунда капом ревью-раундов (#1311).
    pub review_flagged: usize,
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
}

/// Гейт CUP на доставке мягкого пинга (#1313): пинг — запуск хода,
/// слот выделяется как будильнику/спавну. Бандл «политика + занятость» —
/// один смысловой вход вердикт-прохода сталл-детекта; с #1626 — и
/// доставки раунд-промпта мастер-сессии (actions.rs).
#[derive(Debug, Clone, Copy)]
pub(crate) struct CupGate {
    pub(crate) policy: SpawnPolicy,
    pub(crate) active_now: usize,
}

impl CupGate {
    /// Кап полон — новый ход не выдаётся.
    pub(crate) fn full(&self) -> bool {
        self.active_now >= self.policy.cup
    }
}

// Полоса отказов пробы и порог потерянных доставок читаются из `[pipeline]`
// через runtime_values (uwuwu#1798); прежние константы сняты.

/// Оркестратор тика: порты внедряются извне (композиция в uwuwu-server).
pub struct TickUseCase {
    pub board: Arc<dyn TaskBoardRepo>,
    /// Роутер «проект → executor»: спавны/будильники — гейтвей проекта.
    pub sessions: Arc<SessionRouter>,
    pub prs: Arc<dyn PrGateway>,
    pub clock: Arc<dyn Clock>,
    pub state: Arc<dyn TickStateStore>,
    pub models: Arc<SpawnModels>,
    /// ms старта процесса сервера: эскалация сталла требует пингов,
    /// доставленных в текущем процессе — раунд из-под рестарта
    /// недействителен (инцидент 18.11 #1281: persisted каунтеры volume
    /// переживают пересоздание контейнера, парковка по чужому раунду).
    pub boot_ms: u64,
    /// Проба квоты подписки провайдера (#1477): гейт лимитной тишины —
    /// простой ходов из-за исчерпания окна не эскалируется. None — off
    /// ([quota] нет в конфиге); Err пробы — старая механика немедленно
    /// (проба улучшение, не зависимость).
    pub quota: Option<Arc<dyn QuotaProbe>>,
}

/// Причина hold спавна: зрение недоступно или в env живая сестра.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpawnHold {
    /// Список исполнителя проекта недоступен — спавн без зрения невозможен,
    /// hold до восстановления скана (#1263).
    BlindScan,
    /// Живая сессия той же семьи в env строки (#1163).
    Live,
}

/// Кандидат-жертва преемпшена (#1259): busy low/empty-строка доски, чей
/// слот CUP может быть отдан кандидату строже нижнего ранга. Срез H
/// (#2271, формулировка #2242): в пул также попадают нестрочные
/// дример- и крон-сессии рангом Empty — опознание по union-скану:
/// агент `dreamer` или тайтл «⏰ …» (канон спавна кронов, crons.rs).
/// Боты и ручные сессии владельца в пул не попадают никогда (UC-05).
#[derive(Clone)]
pub(crate) struct PreemptCandidate {
    /// Гейтвей исполнителя жертвы (abort/delete — через него): для
    /// строчных — гейтвей проекта, для нестрочных — исполнителя,
    /// в чьём списке сессии найдена (#2271 срез H).
    pub gw: Gateway,
    /// Нестрочная жертва: ячейки/слота нет, гашение без снятия ячейки.
    pub nonrow: bool,
    /// Доска и слот жертвы: сброс луп-гварда/кулдауна и снятие ячейки
    /// на месте гашения (#1412).
    pub board: String,
    pub slot: Slot,
    pub number: u64,
    pub session: String,
    pub priority: Priority,
    /// ms спавна слота жертвы: детерминизм выбора (свежее — раньше).
    pub spawned_ms: u64,
}

/// Пул жертв тика: собирается в run() из union-скана, расходуется
/// HeldCup-ветками spawn_branch (по одной жертве на отдачу слота).
/// Mutex — не для параллелизма (доски обходятся последовательно):
/// interior mutability для изъятия жертв между досками сквозь await
/// и Send-ность будущего тика.
#[derive(Default)]
pub(crate) struct PreemptPool {
    candidates: Mutex<Vec<PreemptCandidate>>,
}

impl PreemptPool {
    fn push(&self, c: PreemptCandidate) {
        self.candidates.lock().unwrap().push(c);
    }

    /// Взять жертву для кандидата: строго ниже рангом; среди подходящих —
    /// минимальный ранг, при равенстве — свежее заспавненная (контекст
    /// младше — дешевле потерять). Достаёт из пула (повторное гашение
    /// одной жертвы в тике невозможно).
    /// Снять уже погашенную пиком сессию из пула преемпшена (#2206):
    /// одна и та же busy-жертва не гасится дважды за тик — иначе второе
    /// гашение (`delete` + `clear_session`) ломает инвариант пика
    /// «сессия и ячейка живы» и дважды вычитает слот из капа.
    fn drop_session(&self, session: &str) {
        self.candidates
            .lock()
            .unwrap()
            .retain(|c| c.session != session);
    }

    fn take(&self, waiter: &Task) -> Option<PreemptCandidate> {
        let mut cands = self.candidates.lock().unwrap();
        let idx = cands
            .iter()
            .enumerate()
            .filter(|(_, c)| uwuwu_domain::can_preempt(waiter.priority(), c.priority))
            .min_by_key(|(_, c)| {
                (
                    std::cmp::Reverse(c.priority.rank()),
                    std::cmp::Reverse(c.spawned_ms),
                )
            })
            .map(|(i, _)| i)?;
        Some(cands.remove(idx))
    }
}

/// Жертва пик-гашения (#2206): идущий ход строки на целевом провайдере.
/// Отбор — по busy из union-скана; сессия и ячейка остаются живыми,
/// поэтому слот и состояние спавна тут не трогаются.
#[derive(Debug, Clone)]
struct PeakAbortCandidate {
    project: String,
    number: u64,
    slot: Slot,
    session: String,
}

/// Глобальная очередь кандидатов тика (#1586): строки всех досок
/// упорядочиваются до обхода — сначала продолжения, затем новые;
/// внутри тира — приоритет, доска в порядке конфига, порядок строк.
/// Классификация по снапшоту до round_transition — см. домен.
/// Дебаг-гейт одной строки (мок-E2E): `UWUWU_ONLY_TASK=<number>`.
pub(crate) fn collect_candidates<'b>(
    boards: &mut [(&'b BoardPlan, Vec<Task>)],
    only: Option<u64>,
) -> Vec<(usize, usize, &'b BoardPlan, Task)> {
    let mut rows = Vec::new();
    for (bi, (board, tasks)) in boards.iter_mut().enumerate() {
        for (ri, t) in tasks.drain(..).enumerate() {
            if only.is_some_and(|n| t.number() != n) {
                continue;
            }
            rows.push((bi, ri, *board, t));
        }
    }
    rows.sort_by_key(|(bi, ri, _board, t)| {
        (
            !uwuwu_domain::is_continuation(t),
            t.priority().rank(),
            *bi,
            *ri,
        )
    });
    rows
}

/// Контекст строки тика: данные union-скана и enrichment, общие для
/// прохода доски (#1163). Не решение — вход решений.
pub(crate) struct RowContext<'a> {
    /// Слепки сессий исполнителя ЭТОГО проекта (пер-проектное зрение,
    /// #1263); None — скан своего исполнителя недоступен, спавн держится
    /// до восстановления (#1263 — инверсия never-worse: слепой спавн
    /// поверх живой сестры = класс инцидента #1241).
    pub(crate) sightings: Option<&'a [SessionSighting]>,
    /// Строки с отказом enrichment — тиком пропускаются.
    pub(crate) enrich_failed: &'a HashSet<u64>,
    /// Кандидаты-жертвы преемпшена (#1259): busy low/empty-активы.
    pub(crate) preempts: &'a PreemptPool,
}

/// Ход строки тика: свёртка восьми параметров process_row (qlty
/// function-parameters). Неизменный срез и мутируемые счётчики разделены:
/// хелперы работают с тенью строки без лишнего клона задачи.
pub(crate) struct RowView<'a> {
    pub(crate) plan: &'a TickPlan,
    pub(crate) board: &'a BoardPlan,
    pub(crate) task_ref: &'a Task,
    now: uwuwu_domain::UtcMinute,
    now_ms: u64,
    ctx: &'a RowContext<'a>,
}

/// Счётчики хода строки: кап и outcome тика.
struct RowEffects<'a> {
    active_now: &'a mut usize,
    out: &'a mut TickOutcome,
}

/// Слот и состояние луп-гарда, переносимые в запись разрешённого
/// спавна; создаётся только после вердикта гейта.
struct SpawnAttempt {
    slot: Slot,
    guard: SpawnLoop,
}

/// Итог подготовки строки: `Snapshot` — работаем с исходным снапшотом,
/// `Cleared` — с очищенной тенью после round_transition,
/// `Skip` — строка снята с тика (enrichment/кап ревью-раундов).
enum RowPreparation {
    Snapshot,
    Cleared(Task),
    Skip,
}

impl TickUseCase {
    /// Вердикт hold спавна слота (#1163 + #1263): слепой скан — hold без
    /// зрения; живая сессия семьи в env строки — hold до её финала. None —
    /// препятствий нет. Second source (sighting_known) — отдельная проверка
    /// вызывающего, сюда не входит.
    pub(crate) fn spawn_hold(
        &self,
        ctx: &RowContext<'_>,
        board: &BoardPlan,
        task: &Task,
        slot: Slot,
        now_ms: u64,
    ) -> Option<SpawnHold> {
        let Some(list) = ctx.sightings else {
            return Some(SpawnHold::BlindScan);
        };
        if spawn_guard(
            list,
            &board.env_dir(task.number()),
            slot,
            now_ms,
            crate::runtime_values::slot_session_live_ms(),
        ) == SpawnGuard::Hold
        {
            Some(SpawnHold::Live)
        } else {
            None
        }
    }

    /// Карта держателей стадий (#2007): сессия → слот + «вход ещё не
    /// доставлен». Правило порядка обеих ног вопросов: сначала стадийная
    /// доставка (граница дева/раунд-промпт/переход), потом вопрос/ответ.
    /// Маркеры читаются с привязкой к слоту-владельцу, как `stall_pass`:
    /// общий раунд-маркер ставится на входе в стадию и чужим переходом не
    /// гасится — «как есть» он молча съел бы вопрос на чужой строке.
    pub(crate) fn stage_holders(
        &self,
        rows: &[(usize, usize, &BoardPlan, Task)],
    ) -> HashMap<String, super::questions::StageHolder> {
        let mut holders: HashMap<String, super::questions::StageHolder> = HashMap::new();
        for (_, _, bp, task) in rows {
            let Some(slot) = task.stage_slot() else {
                continue;
            };
            let Some(session) = task.session_of(slot) else {
                continue;
            };
            let transition_pending = self
                .state
                .last_seen_status(&bp.board, task.number())
                .is_some_and(|seen| seen != task.status());
            let entry_pending = if slot == Slot::Dev {
                self.state.dev_boundary(&bp.board, task.number()).is_some()
            } else {
                (slot == Slot::Test || slot.is_review())
                    && self.state.round_reentry_pending(&bp.board, task.number())
            };
            holders
                .entry(session.to_string())
                .or_default()
                .add(slot, transition_pending || entry_pending);
        }
        holders
    }

    pub async fn run(&self, plan: &TickPlan) -> UsecaseResult<TickOutcome> {
        let mut out = TickOutcome::default();
        // CUP-кап глобальный по проектам (канон #1133): активные строки
        // считаются по всем доскам до обхода, не per-board
        let mut boards = Vec::with_capacity(plan.boards.len());
        for board in &plan.boards {
            // Изоляция фейла доски (#1503): 502 одной доски не роняет тик —
            // её строки пропускаются до следующего прохода (poll 180 c),
            // транспортный ретрай нижнего уровня уже стоит (#1330).
            // Прецеденты деградации: enrich.failed (#1163), analyst
            // board_failed; полный отказ — гард ниже.
            let tasks = match self.board.read_board(&board.board).await {
                Ok(tasks) => tasks,
                Err(e) => {
                    out.boards_failed.push(board.board.clone());
                    tracing::warn!(
                        event = "board.read_failed",
                        board = %board.board,
                        error = %e,
                        "Снапшот доски не прочитан — строки пропущены до следующего тика"
                    );
                    continue;
                }
            };
            out.rows_total += tasks.len();
            boards.push((board, tasks));
        }
        // Гвард полного отказа (#1503): не прочитана ни одна доска плана —
        // tick.failed как раньше, изоляция не маскирует отказ «успешным»
        // пустым тиком. Ошибка называет весь состав упавших досок.
        if boards.is_empty() && !plan.boards.is_empty() {
            return Err(UsecaseError::Board(format!(
                "все доски плана не прочитаны: {}",
                out.boards_failed.join(", ")
            )));
        }
        // Enrichment: snapshot Projects v2 не несёт глобальных полей issue
        // (сессии/ветка/PR) — строки действующих стадий дотягиваем одним
        // REST-зовом каждая. Без этого тик не видит сессию стадии:
        // wakeup недостижим, needs_spawn вечен → спавн-дубли и недоставленные
        // комменты (инцидент ночи 15-16.11). Отказ enrichment (#1163):
        // строка пропускается тиком — решение по невидимым ячейкам
        // (сессия всегда None) и есть механизм дубль-спавнов.
        let mut enrich_failed: HashSet<u64> = HashSet::new();
        for (bp, tasks) in boards.iter_mut() {
            for t in tasks.iter_mut() {
                // stage-строки (wakeup/needs_spawn) + Review-строки
                // (автомерж: PR/ветка — глобальные поля, без enrichment
                // автомерж слеп — PR #338/#339 висели немержеными)
                if t.stage_slot().is_some() || t.status() == Status::UserReview {
                    match self.board.issue_fields(t.number()).await {
                        Ok(f) => t.apply_fields(f),
                        Err(e) => {
                            tracing::warn!(
                                event = "enrich.failed",
                                number = t.number(),
                                error = %e,
                                "issue_fields enrichment — строка пропущена до следующего тика"
                            );
                            enrich_failed.insert(t.number());
                        }
                    }
                }
            }
            let _ = bp;
        }
        // Гигиена контура вопросов (#2007): записи закрытых вопросов старше
        // TTL, счётчики/индекс адресованных — по уходу строки с досок.
        // Строки читаются до collect_candidates: тот дренирует снапшот.
        // Неполное зрение — prune не ходит: отказ чтения одной доски (#1503)
        // выкинул бы её строки из live, и гигиена снесла бы открытые вопросы,
        // кап и индекс адресованных целой доски. Канон репо: analyst.rs и
        // dreamer.rs («полное зрение — условие prune»).
        if let Some(live) = question_live_rows(&boards, &out.boards_failed) {
            self.state.prune_questions(&live);
        }
        // CUP единый (#1231) с деградацией по исполнителю (#1450):
        // отказ одного исполнителя больше не обнуляет зрение конвейера.
        // Кап = реальный busy union-списка ЖИВЫХ исполнителей; отказной
        // вклад не даёт — его строки держит слепой hold (#1263), спавн
        // к нему невозможен, а занятые слоты мертвы вместе с ним.
        // Бывший strict-фолбэк («любой отказ → статусный счёт всех
        // досок») при одном офлайн-ноуте морозил весь конвейер: 37
        // активных строк при капе 7 = сутки spawns=0 (инцидент 21.11).
        // Гард спавна читает список СВОЕГО исполнителя (sight_by_executor,
        // #1263): живая сирота отказного исполнителя спрятана от дубль-
        // спавна слепотой его проектов, а не глобальным параличом.
        let per_exec = self.sessions.list_sessions_per_executor().await;
        // Контракт слияния — одна точка с роутером (router::merge_reachable,
        // ревью #1450): extend живых + имена отказных с warn по каждому.
        let (scan, executors_failed) = crate::router::merge_reachable(&per_exec);
        out.executors_failed = executors_failed;
        // Пер-проектное зрение: слепки по исполнителям, доска получает свой
        let mut sight_by_executor: HashMap<String, Option<Vec<SessionSighting>>> = HashMap::new();
        for (name, r) in &per_exec {
            let list = r.as_ref().ok().map(|sessions| {
                sessions
                    .iter()
                    .map(|s| SessionSighting {
                        id: s.id.clone(),
                        directory: s.directory.clone(),
                        agent: s.agent.clone(),
                        outcome: s.outcome.clone(),
                        updated_ms: s.updated_ms,
                    })
                    .collect()
            });
            sight_by_executor.insert(name.clone(), list);
        }
        let mut fallback_active = 0usize;
        // Статусный фолбэк — только при ПОЛНОМ отказе всех исполнителей
        // (#1450): пустой union при живых исполнителях — это «слотов нет»,
        // а не «зрения нет».
        let any_ok = per_exec.iter().any(|(_, r)| r.is_ok());
        if !any_ok {
            for (_, tasks) in boards.iter() {
                for t in tasks.iter() {
                    if t.status().is_active() {
                        fallback_active += 1; // сессионные и кандидаты — консервативно
                    }
                }
            }
        }
        // Пул жертв преемпшена (#1259) на #1231-базе: busy берётся из
        // union-скана (SessionInfo.busy), не пер-сессионными пробами.
        // Сессии отказного исполнителя в скан не входят (#1450) — их
        // строки отсеются поиском: гасить без зрения нельзя (#1263);
        // idle-жертвы не попадают (капа не держат); high/medium не
        // гасятся никогда. Не-строки пула — только дример/крон (срез H
        // ниже); боты и ручные сессии вне пула по-прежнему.
        let preempt_pool = PreemptPool::default();
        let mut row_sessions: HashSet<String> = HashSet::new();
        for (bp, tasks) in boards.iter() {
            for t in tasks.iter() {
                if !t.status().is_active() {
                    continue;
                }
                // Срез H (#2271, ревью Low): исключение строчных сессий из
                // нестрочного пула строится по ВСЕМ активным строкам до
                // фильтров жертвы — строчная сессия не должна попасть в
                // нестрочный пул по совпадению маркера (агент/тайтл).
                if let Some(slot) = t.stage_slot() {
                    if let Some(s) = t.session_of(slot) {
                        row_sessions.insert(s.to_string());
                    }
                }
                // #1616 (срез 5): direct-строка — не жертва преемпшена.
                // Гашение (abort+delete сессии + снятие клейма) — фабричный
                // «мув» по direct-строке, контракту #1357 противоречит;
                // сессия в ячейке может быть владельческой (claim)
                if t.direct() {
                    continue;
                }
                let Some(slot) = t.stage_slot() else { continue };
                let Some(session) = t.session_of(slot) else {
                    continue;
                };
                let Some(info) = scan.iter().find(|s| s.id == *session) else {
                    continue; // мёртвая/невидимая — гасить нечего
                };
                if !info.busy {
                    continue; // idle не держит кап
                }
                if !matches!(t.priority(), Priority::Low | Priority::Empty) {
                    continue;
                }
                let spawned_ms = self
                    .state
                    .last_spawn_ms(&bp.board, t.number(), slot)
                    .unwrap_or(0);
                preempt_pool.push(PreemptCandidate {
                    gw: self.sessions.project(&bp.project).clone(),
                    nonrow: false,
                    board: bp.board.clone(),
                    slot,
                    number: t.number(),
                    session: session.to_string(),
                    priority: t.priority(),
                    spawned_ms,
                });
            }
        }
        // Срез H (#2271): нестрочные жертвы — только корневые busy
        // дример- (агент dreamer) и крон-сессии (тайтл «⏰ …») из
        // пер-исполнителных списков; строчные уже в пуле выше и не
        // дублируются. Ранг Empty — ниже любого кандидата с приоритетом.
        for (exec_name, res) in &per_exec {
            let Ok(list) = res else { continue };
            let Some(gw) = self.sessions.gateway_by_executor(exec_name) else {
                continue;
            };
            for info in list {
                if !info.busy || info.parent_id.is_some() || row_sessions.contains(&info.id) {
                    continue;
                }
                let is_dreamer = naming::parse_agent(&info.agent) == Some(Agent::Dreamer);
                let is_cron = info.title.starts_with('⏰');
                if !is_dreamer && !is_cron {
                    continue;
                }
                preempt_pool.push(PreemptCandidate {
                    gw: gw.clone(),
                    nonrow: true,
                    board: String::new(),
                    slot: Slot::Dev,
                    number: 0,
                    session: info.id.clone(),
                    priority: Priority::Empty,
                    spawned_ms: info.updated_ms,
                });
            }
        }
        let global_active: usize = if any_ok {
            scan.iter().filter(|s| s.busy).count()
        } else {
            fallback_active
        };
        out.sessions_busy = global_active;
        // Счётчик капа — один на весь тик, общий для всех досок (#1244):
        // спавн одной доски занимает слот глобального капа, следующая
        // доска видит занятость через ссылку
        let mut active_now = global_active;
        // Глобальная очередь кандидатов (#1586) строится до обхода досок;
        // дебаг-гейт одной строки (мок-E2E) — UWUWU_ONLY_TASK=<number>.
        let only = std::env::var("UWUWU_ONLY_TASK")
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok());
        let now = self.clock.utc_minute();
        let now_ms = self.clock.now_ms();
        // #2206: пик гасит идущие ходы строк на целевом провайдере.
        // Жертва — busy-сессия из union-скана; high и direct не тронуты,
        // нестроковые сессии (кроны, боты, дример) в отбор не попадают.
        // Гашение до обхода строк: освободившийся слот виден вопросам
        // и спавнам этого же тика.
        let peak_victims = if plan.mode == Mode::Live && plan.policy.peak.holds(now) {
            let mut victims = Vec::new();
            // Срез G (#2271): общую сессию двух строк пик гасит один раз —
            // дедуп по сессии здесь, до peak_abort_pass, чтобы active_now
            // и peak_aborts не двигались дважды на одну сессию.
            let mut seen_sessions: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            for (bp, tasks) in boards.iter() {
                for t in tasks.iter() {
                    // Low #2206: дебаг-гейт одной строки изолирует и пик.
                    if only.is_some_and(|n| t.number() != n) {
                        continue;
                    }
                    if !t.status().is_active() || t.direct() {
                        continue;
                    }
                    let Some(slot) = t.stage_slot() else {
                        continue;
                    };
                    // #2206: high обходит пик везде, кроме ревьюер-стадий —
                    // их идущий ход тоже гасится до конца окна.
                    if t.priority() == Priority::High && !slot.is_review() {
                        continue;
                    }
                    let Some(session) = t.session_of(slot) else {
                        continue;
                    };
                    if !scan.iter().any(|s| s.id == *session && s.busy) {
                        continue;
                    }
                    let model = self.models.for_stage(slot, t.complexity());
                    if !crate::spawn_models::peak_applies(&model, self.models.peak_provider()) {
                        continue;
                    }
                    if !seen_sessions.insert(session.to_string()) {
                        continue;
                    }
                    victims.push(PeakAbortCandidate {
                        project: bp.project.clone(),
                        number: t.number(),
                        slot,
                        session: session.to_string(),
                    });
                }
            }
            victims
        } else {
            Vec::new()
        };
        self.peak_abort_pass(&peak_victims, &preempt_pool, &mut active_now, &mut out)
            .await;
        let rows = collect_candidates(&mut boards, only);
        // Вопросы агентов (#2007): проход до обхода строк — слот из общего
        // active_now, правило порядка по карте держателей стадий. Исключение
        // из «проход ячейки не читает»: снапшот служит только порядку,
        // резолв адресата вопроса остался в task_ask.
        let holders = self.stage_holders(&rows);
        self.question_pass(plan, &holders, &mut active_now, &mut out)
            .await;
        for (_, _, board, task) in &rows {
            // Пер-проектное зрение (#1263): контекст доски — список её
            // исполнителя; чужие исполнители зрение проекта не гасят.
            let executor = self.sessions.project_executor_name(&board.project);
            let sightings = sight_by_executor.get(executor).and_then(|v| v.as_deref());
            let ctx = RowContext {
                sightings,
                enrich_failed: &enrich_failed,
                preempts: &preempt_pool,
            };
            let view = RowView {
                plan,
                board,
                task_ref: task,
                now,
                now_ms,
                ctx: &ctx,
            };
            let mut effects = RowEffects {
                active_now: &mut active_now,
                out: &mut out,
            };
            self.process_row(&view, &mut effects).await?;
        }
        if let Err(e) = self.state.save() {
            tracing::error!(event = "state.save_failed", error = %e, "Failed to save tick state");
        }
        // Полоса отказов пробы за тик — одно громкое событие деградации
        // (массовый Err = класс гейт-окна #1160); обработка строк при этом
        // не останавливалась — изоляция построчная (#1281).
        if out.probe_failed >= crate::runtime_values::probe_degrade_min_rows() {
            tracing::error!(
                event = "stall.probe_degraded",
                probe_failed = out.probe_failed,
                "Проба активности исполнителя деградировала: массовый отказ сталл-проб — вердикты тишины недостоверны"
            );
        }
        tracing::info!(
            event = "tick.completed",
            rows = out.rows_total,
            spawns = out.spawns_done,
            held_cup = out.held_cup,
            sessions_busy = out.sessions_busy,
            preempts = out.preempts,
            peak_aborts = out.peak_aborts,
            deferred_peak = out.deferred_peak,
            wakeups = out.wakeups,
            wakeups_deferred = out.wakeups_deferred,
            lost_deferred = out.lost_deferred,
            automerge_accepted = out.automerge_accepted,
            automerge_bounced = out.automerge_bounced,
            held_live = out.held_live,
            stall_pings = out.stall_pings,
            soft_pings = out.soft_pings,
            soft_pings_deferred = out.soft_pings_deferred,
            stall_flagged = out.stall_flagged,
            compaction_running = out.compaction_running,
            limit_paused = out.limit_paused,
            live_job_suppressed = out.live_job_suppressed,
            review_flagged = out.review_flagged,
            classes_conflict = out.classes_conflict,
            session_lost_flagged = out.session_lost_flagged,
            observed = out.observed,
            spawns_allowed = out.spawns_allowed,
            enrich_skipped = out.enrich_skipped,
            probe_failed = out.probe_failed,
            questions_delivered = out.questions_delivered,
            questions_deferred = out.questions_deferred,
            questions_order_deferred = out.questions_order_deferred,
            questions_unanswered = out.questions_unanswered,
            answers_delivered = out.answers_delivered,
            answers_deferred = out.answers_deferred,
            answers_order_deferred = out.answers_order_deferred,
            questions_status_moved = out.questions_status_moved,
            questions_inputs_stale = out.questions_inputs_stale,
            stall_question_pending = out.stall_question_pending,
            mode = ?plan.mode,
            failed = out.actions_failed,
            "Tick completed"
        );
        Ok(out)
    }

    /// Один ход обхода глобальной очереди кандидатов (#1586): строка уже
    /// заняла своё место в порядке; здесь — подготовка, гард-цепочка и
    /// действие тика (спавн/автомерж/наблюдение). Эффекты — в общий
    /// счётчик капа и outcome тика; решение «какая строка следующая»
    /// здесь не принимается.
    async fn process_row(
        &self,
        view: &RowView<'_>,
        effects: &mut RowEffects<'_>,
    ) -> UsecaseResult<()> {
        let prepared = self.prepare_row(view, effects).await;
        let task: &Task = match &prepared {
            RowPreparation::Skip => return Ok(()),
            RowPreparation::Snapshot => view.task_ref,
            RowPreparation::Cleared(cleared) => cleared,
        };
        let action = decide(task);
        match action {
            Action::Spawn { slot } => self.spawn_branch(view, effects, task, &action, slot).await,
            Action::Automerge => self.automerge_branch(view, effects, task).await?,
            Action::Observe { awaits } => self.observe_branch(view, effects, task, awaits).await,
        }
        Ok(())
    }

    /// Подготовка строки: enrichment-гард (#1163), раунд слота и кап
    /// ревью-циклов (#1311). Порядок записей сохранён: reset_stale →
    /// round_transition → last_seen → review_round_pass.
    async fn prepare_row(
        &self,
        view: &RowView<'_>,
        effects: &mut RowEffects<'_>,
    ) -> RowPreparation {
        // Отказ enrichment (#1163): строка пропускается — ячейки не
        // видны, decide по снапшоту даст вечный needs_spawn (механизм
        // дубль-спавнов ночи 15.11). Пропущенный тик ретраится даром.
        if view.ctx.enrich_failed.contains(&view.task_ref.number()) {
            effects.out.enrich_skipped += 1;
            return RowPreparation::Skip;
        }
        // Attention-механика: счётчики слотов, сохранённые при другом
        // статусе строки, устарели (строка ушла и вернулась) — сброс.
        // Live-only: observe стейт не пишет.
        if view.plan.mode != Mode::Live {
            return RowPreparation::Snapshot;
        }
        // Гард классовой пары (#1933) — до выхода «статус не менялся»:
        // пара, выставленная при неизменном статусе, иначе не замечается.
        // Сначала объяснение владельцу, потом парковка; исходы — ниже.
        // Парковка (подтверждённая, неподтверждённая или отказавшая)
        // снимает строку с тика — укороченный контур не стартует; отказ
        // объяснения строку не снимает (фриза нет), повтор следующим тиком.
        let class_sink = class_guard::BoardSink {
            board: self.board.as_ref(),
            name: &view.board.board,
        };
        if class_guard::guard_row(&class_sink, self.state.as_ref(), view.task_ref, effects.out)
            .await
        {
            return RowPreparation::Skip;
        }
        self.state.reset_stale_spawn_loops(
            &view.board.board,
            view.task_ref.number(),
            view.task_ref.status(),
        );
        // Канон сессий: переход стадии = раунд слота. Мастер-сессии
        // ревьюверов (#1626) переживают циклы задачи в пределах стадии
        // (новый цикл — компакт + раунд-промпт в ту же сессию);
        // дев-семья едина между этапами и откатами (требование
        // владельца). Снимается только мёртвая ячейка — она не «едина»
        // ни с чем и замораживает кик владельца навсегда (#397); канон
        // fast-track: исключение от спавна — живая ячейка. Какой слот
        // обрабатывается — решает хелпер.
        let prev = self
            .state
            .last_seen_status(&view.board.board, view.task_ref.number());
        if prev.as_ref() == Some(&view.task_ref.status()) {
            return RowPreparation::Snapshot;
        }
        // Граница дева: детект считается один раз до стирания вердикта в
        // review_round_pass; хелпер перехода получает готовый признак.
        let boundary = self.sync_dev_boundary(view, prev).await;
        // Возврат из паузы (#2271 срез D) — соседний детект, та же пара.
        self.sync_dev_resume(view, prev);
        // Вход в статус — начало раунда держателя (#2016). Первое
        // наблюдение строки (prev=None) не считается сменой: раунд мог
        // идти до старта тика, и пинг по нему остаётся законным.
        let entered = prev.is_some_and(|p| p != view.task_ref.status());
        let cleared = self
            .round_transition(view.board, view.task_ref, effects.out, boundary)
            .await;
        self.state.set_last_seen_status(
            &view.board.board,
            view.task_ref.number(),
            view.task_ref.status(),
        );
        if entered {
            self.state.mark_status_entry(
                &view.board.board,
                view.task_ref.number(),
                self.clock.now_ms(),
            );
        }
        // Цикл-гвард ревью-контура (#1311): счёт подряд
        // request_changes по статус-переходам; кап достигнут —
        // эскалация вместо раунда N+1, строка снята с тика.
        if self
            .review_round_pass(view.board, prev, view.task_ref, effects.out)
            .await
        {
            return RowPreparation::Skip;
        }
        match cleared {
            Some(task) => RowPreparation::Cleared(task),
            None => RowPreparation::Snapshot,
        }
    }

    /// Плечо Spawn: анти-шторм, луп-гард, гард «одна живая», CUP-гейт
    /// с преемпшеном и исполнение разрешённого спавна. Отказы ветки
    /// изолированы построчно через `actions_failed`; ошибки наверх не
    /// пробрасываются (в отличие от плеча automerge).
    async fn spawn_branch(
        &self,
        view: &RowView<'_>,
        effects: &mut RowEffects<'_>,
        task: &Task,
        action: &Action,
        slot: Slot,
    ) {
        let Some(guard) = self.spawn_precheck(view, effects, task, slot).await else {
            return;
        };
        if self.apply_spawn_hold(view, effects, task, slot) {
            return;
        }
        // Peak-окно держит только этапы целевого провайдера (#1680):
        // модель слота уже известна из карты, остальные провайдеры
        // работают в окне. CUP и исключение High остаются в доменном gate.
        let complexity = task.complexity();
        let slot_model = self.models.for_stage(slot, complexity);
        let policy = crate::spawn_models::peak_policy_for_model(
            view.plan.policy,
            &slot_model,
            self.models.peak_provider(),
        );
        let high_bypass = crate::spawn_models::peak_high_bypass(slot);
        let mut gated = gate_with_high_bypass(
            task,
            action,
            policy,
            *effects.active_now,
            view.now,
            high_bypass,
        );
        if matches!(gated, Gate::HeldCup { .. })
            && view.plan.mode == Mode::Live
            && self
                .try_preempt(view.board, task, view.ctx, effects.active_now, effects.out)
                .await
        {
            gated = gate_with_high_bypass(
                task,
                action,
                policy,
                *effects.active_now,
                view.now,
                high_bypass,
            );
        }
        match gated {
            Gate::Allowed => {
                let attempt = SpawnAttempt { slot, guard };
                self.dispatch_spawn(view, effects, task, &attempt).await;
            }
            Gate::HeldCup { active, cap } => {
                effects.out.held_cup += 1;
                tracing::info!(
                    event = "spawn.held_cup",
                    number = task.number(),
                    active,
                    cap,
                    // тир — по снапшоту строки (task_ref): очередь
                    // строилась до round_transition, клон мог сменить
                    // фасетку (возврат в Design с мёртвой ячейкой)
                    tier = if uwuwu_domain::is_continuation(view.task_ref) {
                        "continuation"
                    } else {
                        "new"
                    },
                    "Spawn held: CUP cap"
                );
            }
            Gate::DeferredPeak => {
                effects.out.deferred_peak += 1;
                tracing::info!(
                    event = "spawn.deferred_peak",
                    number = task.number(),
                    complexity = naming::complexity_name(complexity),
                    shift = complexity.tier_delta(),
                    alias = self.models.alias_for_stage(slot, complexity).as_str(),
                    model = %format!("{}/{}", slot_model.model.provider(), slot_model.model.id()),
                    "Spawn deferred: peak window"
                );
            }
        }
    }

    /// Кулдаун слота и петля спавна: None — строка снята с тика
    /// (observed/attention_flagged уже учтены), Some — луп-гард для
    /// последующей записи кулдауна при разрешённом спавне.
    async fn spawn_precheck(
        &self,
        view: &RowView<'_>,
        effects: &mut RowEffects<'_>,
        task: &Task,
        slot: Slot,
    ) -> Option<SpawnLoop> {
        let cooldown_left = {
            let last = self
                .state
                .last_spawn_ms(&view.board.board, task.number(), slot);
            last.map(|ts| self.clock.now_ms().saturating_sub(ts))
                .unwrap_or(u64::MAX)
        };
        if cooldown_left < crate::runtime_values::spawn_cooldown_ms() {
            effects.out.observed += 1;
            return None;
        }
        // Attention-механика: >2 спавнов слота при неизменном
        // статусе = петля → Needs attention, конвейер бросает строку
        let mut guard = self
            .state
            .spawn_loop(&view.board.board, task.number(), slot)
            .map(|(status, repeats)| {
                let mut g = SpawnLoop::new(status);
                for _ in 0..repeats {
                    g.register_spawn(status);
                }
                g
            })
            .unwrap_or_else(|| SpawnLoop::new(task.status()));
        if guard.register_spawn(task.status()) != LoopOutcome::Escalate {
            return Some(guard);
        }
        effects.out.attention_flagged += 1;
        tracing::warn!(
            event = "spawn.loop_escalated",
            number = task.number(),
            slot = naming::slot_key(slot),
            "Spawn loop >2: Needs attention"
        );
        if view.plan.mode == Mode::Live {
            let _ = self
                .board
                .set_status(&view.board.board, task.number(), Status::NeedsAttention)
                .await;
            let _ = self
                .board
                .post_comment(
                    task.number(),
                    &format!(
                        "⚠︎ Spawn loop: the `{}` slot spawned >2 times without \
                             status progress ({:?}). The row moved to \
                             Needs attention — owner's triage.",
                        naming::slot_key(slot),
                        task.status()
                    ),
                )
                .await;
        }
        None
    }

    /// Гард «одна живая сессия на строку» (#1163) + зрение (#1263):
    /// сироты спавна, клеймы в гонке с тиком и невидимые ячейки не
    /// дублируют раунд; слепой скан — hold до восстановления списка.
    /// true — спавн удержан, счётчик и event уже записаны.
    fn apply_spawn_hold(
        &self,
        view: &RowView<'_>,
        effects: &mut RowEffects<'_>,
        task: &Task,
        slot: Slot,
    ) -> bool {
        match self.spawn_hold(view.ctx, view.board, task, slot, view.now_ms) {
            Some(SpawnHold::Live) => {
                effects.out.held_live += 1;
                tracing::info!(
                    event = "spawn.held_live_session",
                    number = task.number(),
                    slot = naming::slot_key(slot),
                    "Spawn held: живая сессия в env строки (second source #1163)"
                );
                true
            }
            Some(SpawnHold::BlindScan) => {
                effects.out.held_blind += 1;
                tracing::info!(
                    event = "spawn.held_blind_scan",
                    number = task.number(),
                    slot = naming::slot_key(slot),
                    "Spawn held: список исполнителя недоступен — спавн без зрения невозможен (#1263)"
                );
                true
            }
            None => false,
        }
    }

    /// Разрешённый гейтом спавн: observe-режим инкрементирует только
    /// `spawns_allowed`; live-ветка — сессия, кулдаун/луп-счётчик и ячейка.
    async fn dispatch_spawn(
        &self,
        view: &RowView<'_>,
        effects: &mut RowEffects<'_>,
        task: &Task,
        attempt: &SpawnAttempt,
    ) {
        effects.out.spawns_allowed += 1;
        if view.plan.mode != Mode::Live {
            return;
        }
        match self.spawn_stage(view.board, task, attempt.slot).await {
            Ok(session) => {
                self.record_spawn(view, effects, task, attempt, session)
                    .await
            }
            Err(e) => {
                effects.out.actions_failed += 1;
                self.log_action_failed(effects.out, view.task_ref, e);
            }
        }
    }

    /// Успешный спавн: счётчик/кулдаун пишем только при реальном
    /// спавне (observe не накручивает петли, бюджетный отказ — не спавн).
    async fn record_spawn(
        &self,
        view: &RowView<'_>,
        effects: &mut RowEffects<'_>,
        task: &Task,
        attempt: &SpawnAttempt,
        session: String,
    ) {
        *effects.active_now += 1;
        self.state.set_spawn_loop(
            &view.board.board,
            task.number(),
            attempt.slot,
            attempt.guard.status(),
            attempt.guard.repeats(),
        );
        self.state.mark_spawn(
            &view.board.board,
            task.number(),
            attempt.slot,
            self.clock.now_ms(),
        );
        if let Err(e) = self
            .board
            .set_session(&view.board.board, task.number(), attempt.slot, &session)
            .await
        {
            effects.out.actions_failed += 1;
            // Сирота (#1163): сессия создана и запромпчена, ячейки нет —
            // гасим, иначе живой сеанс вне ячейки вечно держит гард.
            let _ = self
                .sessions
                .project(&view.board.project)
                .delete_session(&session)
                .await;
            self.log_action_failed(effects.out, view.task_ref, e);
        } else {
            effects.out.spawns_done += 1;
            // свежая сессия в ячейке — счётчик прошлой устарел (#1288)
            self.state
                .clear_lost_session(&view.board.board, task.number());
        }
    }

    /// Тело коммента тихого отказа пробы (#2212, NFT-1). Единая точка
    /// сборки: дедуп сравнивает именно этот текст с самым последним
    /// комментарием ленты (фильтра по классу нет): смена текста ошибки
    /// даёт новый коммент.
    pub(crate) fn automerge_probe_failure_comment(error: &str) -> String {
        format!("автомерж: проба PR отказала — {error}, строка остаётся в Review")
    }

    /// NFT-1 (#2212): отказ пробы оставляет след в задаче. Дедуп по
    /// последнему комментарию ленты: тот же текст уже в ленте — второй пост не
    /// нужен. Отказ чтения ленты не глушит причину (fail-open), отказ
    /// поста уходит в лог через общий `action.failed`. `Pending` (NFT-2)
    /// сюда не попадает: это норма без следа.
    async fn report_automerge_probe_failure(
        &self,
        out: &mut TickOutcome,
        task: &Task,
        message: &str,
    ) {
        let body = Self::automerge_probe_failure_comment(message);
        match self.board.latest_comments(task.number()).await {
            Ok(comments) if comments.last().is_some_and(|last| last.body == body) => return,
            Ok(_) => {}
            Err(e) => tracing::warn!(
                event = "automerge.failure_comment_dedup_read_failed",
                number = task.number(),
                error = %e,
                "Лента комментов недоступна — дедуп отказа, причина публикуется"
            ),
        }
        if let Err(e) = self.board.post_comment(task.number(), &body).await {
            self.log_action_failed(out, task, e);
        }
    }

    /// Плечо automerge: в observe — только probe-лог, в live — счётчик
    /// принятых форжем мержей (мерж или расписание, #1848; bounce/pending/
    /// no-op не считаются).
    async fn automerge_branch(
        &self,
        view: &RowView<'_>,
        effects: &mut RowEffects<'_>,
        task: &Task,
    ) -> UsecaseResult<()> {
        if view.plan.mode != Mode::Live {
            tracing::info!(
                event = "automerge.probe",
                number = task.number(),
                pr = task.pr().map(|u| u.as_str()).unwrap_or(""),
                "Automerge probe (observe)"
            );
            return Ok(());
        }
        let merged = match self.automerge(view.board, task, effects.out).await {
            Ok(merged) => merged,
            Err(e) => {
                // NFT-1 (#2212): только отказ пробы (Pr) даёт коммент —
                // причина обязана дойти до задачи, иначе строка висит в
                // Review без следа (инстанс origa#2052). Отказы bounce
                // (Board/Session) под этот текст не попадают: там проба
                // прошла и «проба PR отказала» было бы ложью
                if let UsecaseError::Pr(message) = &e {
                    self.report_automerge_probe_failure(effects.out, task, message)
                        .await;
                }
                return Err(self.log_action_failed(effects.out, task, e));
            }
        };
        if merged {
            effects.out.automerge_accepted += 1;
        }
        Ok(())
    }

    /// Плечо observe: стадийная сессия идёт через wakeup/сталл-проход,
    /// остальные awaits — наблюдаемый no-op.
    async fn observe_branch(
        &self,
        view: &RowView<'_>,
        effects: &mut RowEffects<'_>,
        task: &Task,
        awaits: Awaits,
    ) {
        if view.plan.mode == Mode::Live && awaits == Awaits::StageSession {
            self.observe_stage_session(
                view.board,
                view.plan,
                task,
                effects.active_now,
                view.ctx,
                effects.out,
            )
            .await;
        } else {
            effects.out.observed += 1;
        }
    }

    /// Пик-гашение идущего хода (#2206): abort, без delete и без снятия
    /// ячейки. Сессия остаётся живой — после окна тот же контекст
    /// продолжает стадию обычным wakeup'ом. Busy-жертва держала слот CUP,
    /// поэтому вычёт одного ровно соответствует прерванному ходу.
    /// Отказ abort — громкий event, повтор на следующем тике: прерванная
    /// сессия остаётся в скане busy до успеха.
    async fn peak_abort_pass(
        &self,
        victims: &[PeakAbortCandidate],
        preempts: &PreemptPool,
        active_now: &mut usize,
        out: &mut TickOutcome,
    ) {
        for victim in victims {
            match self
                .sessions
                .project(&victim.project)
                .abort_session(&victim.session)
                .await
            {
                Ok(()) => {
                    // Снять с погашенной сессии право CUP-преемпшена:
                    // повторный abort+delete в этом же тике недопустим.
                    preempts.drop_session(&victim.session);
                    *active_now = active_now.saturating_sub(1);
                    out.peak_aborts += 1;
                    tracing::info!(
                        event = "peak.abort_busy",
                        number = victim.number,
                        slot = naming::slot_key(victim.slot),
                        session = %victim.session,
                        "Пик: идущий ход GLM прерван — сессия и ячейка живы, новые ходы до конца окна гейтятся"
                    );
                }
                Err(e) => {
                    out.actions_failed += 1;
                    tracing::warn!(
                        event = "peak.abort_failed",
                        number = victim.number,
                        slot = naming::slot_key(victim.slot),
                        session = %victim.session,
                        error = %e,
                        "Пик: abort не прошёл — ход повторится на следующем тике"
                    );
                }
            }
        }
    }

    /// Отдача слота при понижении приоритета (#1259): кандидат держится
    /// капом, в пуле есть busy-жертва строго ниже рангом → гасим её
    /// (abort+delete) и освобождаем слот на этом же тике. Возвращает
    /// true, если слот освобождён (кандидату нужен повторный гейт).
    /// Готовность кандидата ДО гашения: бюджетная проба (жертва зря не
    /// гибнет); кулдаун/луп-гард/гард «одна живая» уже пройдены выше по
    /// коду тика. Пик-окно сюда не доходит: DeferredPeak проверяется
    /// гейтом раньше CUP — не-high кандидаты жертв не гасят.
    /// Отказ гашения — громкий event, ретрай следующим тиком (тихого
    /// no-op нет: abort-first с фоллбеком в гейтвее, см. opencode.rs).
    async fn try_preempt(
        &self,
        board: &BoardPlan,
        task: &Task,
        ctx: &RowContext<'_>,
        active_now: &mut usize,
        out: &mut TickOutcome,
    ) -> bool {
        if !self.sessions.project(&board.project).spawn_allowed() {
            tracing::info!(
                event = "cup.preempt.budget_held",
                number = task.number(),
                "CUP: спавн-бюджет исчерпан — гашения нет (жертва зря не гибнет)"
            );
            return false;
        }
        let Some(victim) = ctx.preempts.take(task) else {
            // Причины пустого пула для разбора: fallback-режим (скана нет
            // — пул структурно пуст), в скане нет busy low/empty-строк,
            // либо ранги не строго ниже (жертвы-low заняты равным/
            // высшим кандидатом или уже изъяты этим тиком).
            tracing::info!(
                event = "cup.preempt.no_victim",
                number = task.number(),
                active = *active_now,
                "CUP: жертвы в пуле нет — слот не отдаётся"
            );
            return false;
        };
        let victim_gw = &victim.gw;
        let aborted = victim_gw.abort_session(&victim.session).await;
        let deleted = if aborted.is_ok() {
            victim_gw.delete_session(&victim.session).await
        } else {
            Err(UsecaseError::Session(
                "abort не прошёл — delete не вызывается".into(),
            ))
        };
        match (aborted, deleted) {
            (Ok(()), Ok(())) => {
                // Burn-down корректен: жертва попала в пул только из
                // busy-учёта фазы 2 (idle не держат кап и в пул не
                // попадают) — вычёт одного слота ровно соответствует
                // погашенной трате; сатуратинг страховка от рассинхрона
                // снапшота и счётчика (спавны тика поверх busy).
                *active_now = active_now.saturating_sub(1);
                out.preempts += 1;
                if victim.nonrow {
                    // Срез H (#2271): нестрочная жертва — ячейки нет,
                    // снимать нечего; событие отличает её в журнале.
                    tracing::info!(
                        event = "cup.preempt.nonrow",
                        waiter = task.number(),
                        victim_session = %victim.session,
                        "CUP: слот отдан гашением дример/крон-сессии (abort+delete)"
                    );
                    return true;
                }
                // Гашение — не смерть (#1412): слот отобран штатно, и
                // возврат жертвы не «спавн без прогресса». Сброс на месте
                // гашения: луп-гвард слота (иначе повторные гашения волной
                // дают 5 циклов → ложная «Респавн-петля»), кулдаун спавна
                // (возврат в очередь не ждёт 15 мин) и ячейка (мёртвый id
                // не остаётся — plain-путь подхватит строку по гейту).
                // Отказ записи на доску — краш-окно: строка остаётся со
                // старым id и деградирует к прежнему dead-respawn-пути.
                self.state
                    .clear_spawn_loop(&victim.board, victim.number, victim.slot);
                self.state
                    .clear_spawn_ms(&victim.board, victim.number, victim.slot);
                match self
                    .board
                    .clear_session(&victim.board, victim.number, victim.slot)
                    .await
                {
                    Ok(()) => {
                        tracing::info!(
                            event = "cup.preempt.cleared_cell",
                            victim = victim.number,
                            "Гашение — не смерть (#1412): ячейка снята, слот в очередь"
                        );
                    }
                    Err(e) => {
                        out.actions_failed += 1;
                        tracing::warn!(
                            event = "cup.preempt.clear_failed",
                            victim = victim.number,
                            error = %e,
                            "Гашение состоялось, снятие ячейки не удалось — строка обслужится dead-веткой (прежняя механика)"
                        );
                    }
                }
                tracing::info!(
                    event = "cup.preempt",
                    waiter = task.number(),
                    victim = victim.number,
                    victim_session = %victim.session,
                    "CUP: слот отдан — low-актив погашен (abort+delete), возобновление — возврат в очередь спавна с чистым счётчиком"
                );
                true
            }
            (abort_r, delete_r) => {
                out.actions_failed += 1;
                tracing::warn!(
                    event = "cup.preempt.failed",
                    waiter = task.number(),
                    victim = victim.number,
                    abort = ?abort_r.err(),
                    delete = ?delete_r.err(),
                    "CUP: гашение жертвы не удалось — кандидат остаётся held, ретрай следующим тиком"
                );
                false
            }
        }
    }

    /// Плечо Observe стадии: будильник/респавн под политикой запуска
    /// (UC-05: пик держит не-high и будильник, и респавн; CUP держит
    /// респавн — как прямой спавн), при тишине — проход сталл-детекта.
    /// Респавн инкрементит active_now (фактический спавн в этом тике).
    /// Сбой логируется в outcome.
    async fn observe_stage_session(
        &self,
        board: &BoardPlan,
        plan: &TickPlan,
        task: &Task,
        active_now: &mut usize,
        ctx: &RowContext<'_>,
        out: &mut TickOutcome,
    ) {
        match self
            .wakeup_if_fresh(board, plan.policy, task, *active_now, ctx, out)
            .await
        {
            Ok(WakeAct::Woke) => {
                out.wakeups += 1;
                // доставленный ход занимает слот капа в этом же тике (#1231)
                *active_now += 1;
                // доставка прошла — серия потерянных доставок прервана (#1288)
                self.state.clear_lost_session(&board.board, task.number());
            }
            Ok(WakeAct::Respawned) => {
                out.spawns_done += 1;
                *active_now += 1;
                // новая сессия в ячейке — счётчик прошлой сессии устарел
                self.state.clear_lost_session(&board.board, task.number());
            }
            Ok(WakeAct::Deferred) => out.wakeups_deferred += 1,
            Ok(WakeAct::Guarded) => out.held_live += 1,
            Ok(WakeAct::GuardedBlind) => out.held_blind += 1,
            Ok(WakeAct::None) => match self
                .stall_pass(
                    board,
                    task,
                    CupGate {
                        policy: plan.policy,
                        active_now: *active_now,
                    },
                    out,
                )
                .await
            {
                Ok(StallAct::None) => {}
                Ok(StallAct::Pinged) => out.stall_pings += 1,
                Ok(StallAct::SoftPinged) => {
                    out.soft_pings += 1;
                    // доставленный ход занимает слот капа в этом же тике
                    // (#1231 семантика общих счётчиков: без инкремента K
                    // idle-строк масс-сталла видят один снапшот и оверселят кап)
                    *active_now += 1;
                    // мягкий пинг доставлен — доставка в сессию работает (#1288)
                    self.state.clear_lost_session(&board.board, task.number());
                }
                Ok(StallAct::Deferred) => out.soft_pings_deferred += 1,
                Ok(StallAct::Flagged) => out.stall_flagged += 1,
                Ok(StallAct::ProbeFailed) => out.probe_failed += 1,
                // лимитная пауза учтена гейтом (out.limit_paused), сигнал
                // массовости — tick_loop (main.rs)
                Ok(StallAct::LimitPaused) => {}
                // компакция-тишина учтена гейтом (out.compaction_running)
                Ok(StallAct::CompactionRunning) => {}
                // ожидание ответа на вопрос роли учтено гейтом
                // (out.stall_question_pending) — пинг/эскалация не ходят
                Ok(StallAct::QuestionPending) => {}
                // обе Err-ветки — путь доставки: классифицированная потеря
                // маршрутизируется, прочие отказы логируются как раньше (#1288)
                Err(e) => {
                    self.stage_delivery_err(board, plan, task, active_now, ctx, out, e)
                        .await;
                }
            },
            Err(e) => {
                self.stage_delivery_err(board, plan, task, active_now, ctx, out, e)
                    .await;
            }
        }
    }

    /// Единая Err-рука путей доставки стадии (#1288): SessionNotFound —
    /// dead-session класс, маршрутизация потери (`session_lost_pass`);
    /// прочие отказы — как раньше (лог, ретрай следующим тиком).
    #[allow(clippy::too_many_arguments)] // вердикт-проход: контекст строки+тики, прецедент stall_action
    async fn stage_delivery_err(
        &self,
        board: &BoardPlan,
        plan: &TickPlan,
        task: &Task,
        active_now: &mut usize,
        ctx: &RowContext<'_>,
        out: &mut TickOutcome,
        e: UsecaseError,
    ) {
        if !matches!(e, UsecaseError::SessionNotFound(_)) {
            out.actions_failed += 1;
            self.log_action_failed(out, task, e);
            return;
        }
        tracing::warn!(
            event = "delivery.session_lost",
            number = task.number(),
            error = %e,
            "Доставка в сессию стадии отклонена (dead-session) — маршрутизация потери"
        );
        match self
            .session_lost_pass(board, plan, task, *active_now, ctx, out)
            .await
        {
            Ok(LostAct::Respawned) => {
                out.spawns_done += 1;
                *active_now += 1;
            }
            Ok(LostAct::Escalated) => out.session_lost_flagged += 1,
            Ok(LostAct::Guarded) => out.held_live += 1,
            Ok(LostAct::GuardedBlind) => out.held_blind += 1,
            Ok(LostAct::Deferred) => out.lost_deferred += 1,
            // счётчик растёт внутри порога; либо луп-гвард сам эскалировал,
            // либо анти-ре-энтри отказ — исход учтён другими механизмами
            Ok(LostAct::Counted) => {}
            Err(e) => {
                out.actions_failed += 1;
                self.log_action_failed(out, task, e);
            }
        }
    }

    /// Цикл-гвард ревью-контура (#1311): статус-переход классифицирует
    /// домен, счётчик — персистентный state тика. Считаются переходы
    /// «ревьювер вернул строку в работу» (ReviewResult→InProgress /
    /// ReviewPlan→Design — констатация request_changes без парсинга
    /// вердиктов, ADR-106); кап — [pipeline] review_round_cap. Кап достигнут —
    /// эскалация: Needs attention + структурный дайджест вместо раунда
    /// N+1, конвейер бросает строку. Возвращает true — строка снята
    /// с тика (вызывающему: continue).
    async fn review_round_pass(
        &self,
        board: &BoardPlan,
        prev: Option<Status>,
        task: &Task,
        out: &mut TickOutcome,
    ) -> bool {
        let rounds = self.state.review_rounds(&board.board, task.number());
        // Отложенный вердикт (#1837): читаем и стираем — вердикт описывает
        // последнюю статусную запись; тик потребляет его на наблюдённом
        // переходе. Запись без вердикта write-path уже стёрла.
        let verdict = self.state.review_verdict(&board.board, task.number());
        self.state
            .set_review_verdict(&board.board, task.number(), None);
        // слот последней ревью-сессии — по паре цикла счёт-перехода
        let round_slot = if prev == Some(Status::ReviewPlan) {
            Slot::PlanReview
        } else if prev == Some(Status::ReviewTesting) {
            // #1413: пара тест-ревью цикла — дайджест называет
            // последнюю сессию правильного слота
            Slot::TestReview
        } else {
            Slot::ResultReview
        };
        match uwuwu_domain::review_round_step(
            prev,
            task.status(),
            rounds,
            verdict,
            crate::runtime_values::review_round_cap(),
        ) {
            ReviewRoundStep::Count { escalate } => {
                let next = rounds + 1;
                self.state
                    .set_review_rounds(&board.board, task.number(), next);
                if !escalate {
                    return false;
                }
                return self
                    .review_round_force_park(board, task, out, round_slot, next)
                    .await;
            }
            ReviewRoundStep::Reset => {
                self.state.set_review_rounds(&board.board, task.number(), 0);
                false
            }
            ReviewRoundStep::None => false,
        }
    }

    /// Смена статуса строки = раунд слота: решить судьбу ячейки.
    /// Сбой логируется в outcome. Возвращает очищенный клон строки.
    async fn round_transition(
        &self,
        board: &BoardPlan,
        task: &Task,
        out: &mut TickOutcome,
        boundary: bool,
    ) -> Option<Task> {
        let slot = task.stage_slot()?;
        match self
            .transition_clear_slot(board, task, slot, boundary)
            .await
        {
            Ok(cleared) => cleared,
            Err(e) => {
                out.actions_failed += 1;
                self.log_action_failed(out, task, e);
                None
            }
        }
    }

    /// Паркинг кап-точки: кап достигнут (7-й подряд request_changes без
    /// approve, #1311/#1884) — Needs attention с дайджестом, счётчик
    /// раундов сброс. false — set_status отказал: счётчик стоит на капе,
    /// ретрай следующим count-переходом (раунд N+1 пройдёт —
    /// деградация benign).
    async fn review_round_force_park(
        &self,
        board: &BoardPlan,
        task: &Task,
        out: &mut TickOutcome,
        round_slot: Slot,
        next: u32,
    ) -> bool {
        tracing::warn!(
            event = "review.rounds_escalated",
            number = task.number(),
            rounds = next,
            cap = crate::runtime_values::review_round_cap(),
            "Кап ревью-раундов: подряд request_changes без approve"
        );
        // дайджест: id последней ревью-сессии из слота строки
        // (на счёт-переходе слот ревью ещё не очищен — очистка
        // идёт при ре-входе в ревью); нет сессии — честное «—»
        let last = task
            .session_of(round_slot)
            .map(str::to_string)
            .unwrap_or_else(|| "—".into());
        let digest = format!(
            "⚠︎ Review-round cap: the {next}th request_changes in a row without an approve \
             (the {} threshold) — round {} is not assigned, the row is in \
             Needs attention, owner's triage. The findings and verdicts — in the thread \
             above; the last review session: {last}.",
            crate::runtime_values::review_round_cap(),
            next + 1
        );
        if let Err(e) = self
            .board
            .set_status(&board.board, task.number(), Status::NeedsAttention)
            .await
        {
            out.actions_failed += 1;
            self.log_action_failed(out, task, e);
            return false;
        }
        if let Err(e) = self.board.post_comment(task.number(), &digest).await {
            out.actions_failed += 1;
            self.log_action_failed(out, task, e);
        }
        self.state.set_review_rounds(&board.board, task.number(), 0);
        // инкремент после set_status: отказ паркинга не насчитывает
        // эскалацию, которой не было
        out.review_flagged += 1;
        true
    }

    /// Модель этапа для мягкого пинга (#1923): резолв живёт в
    /// `SpawnModels::for_stage`, здесь только подставка сложности задачи.
    /// Wakeup-пути зовут `for_stage` напрямую в `actions.rs`.
    pub(crate) fn stage_model(&self, slot: Slot, task: &Task) -> uwuwu_domain::SpawnModel {
        self.models.for_stage(slot, task.complexity())
    }

    pub(crate) fn log_action_failed(
        &self,
        out: &mut TickOutcome,
        task: &Task,
        e: UsecaseError,
    ) -> UsecaseError {
        tracing::error!(event = "action.failed", number = task.number(), error = %e, "Action failed");
        if e.is_executor_transport() {
            out.transport_losses += 1;
            out.transport_loss_rows.push(task.number());
        }
        e
    }
}

/// Live-набор строк («board:number») для гигиены контура вопросов (#2007).
/// None — зрение неполное: хоть одна доска не прочитана, и её строки
/// отсутствуют в снапшоте. prune по неполному набору снёс бы открытые
/// вопросы, кап и индекс адресованных целой доски (путь деградации #1503;
/// канон — `analyst.rs` и `dreamer.rs`: «полное зрение — условие prune»).
pub(crate) fn question_live_rows(
    boards: &[(&BoardPlan, Vec<Task>)],
    boards_failed: &[String],
) -> Option<HashSet<String>> {
    if !boards_failed.is_empty() {
        return None;
    }
    Some(
        boards
            .iter()
            .flat_map(|(bp, tasks)| {
                tasks
                    .iter()
                    .map(move |t| format!("{}:{}", bp.board, t.number()))
            })
            .collect(),
    )
}
