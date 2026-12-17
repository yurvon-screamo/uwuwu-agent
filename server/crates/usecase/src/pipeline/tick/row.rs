use super::*;
use crate::pipeline::class_guard;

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
    pub(super) now: uwuwu_domain::UtcMinute,
    pub(super) now_ms: u64,
    pub(super) ctx: &'a RowContext<'a>,
}

/// Счётчики хода строки: кап и outcome тика.
pub(crate) struct RowEffects<'a> {
    pub(super) active_now: &'a mut usize,
    pub(super) out: &'a mut TickOutcome,
}

/// Слот и состояние луп-гарда, переносимые в запись разрешённого
/// спавна; создаётся только после вердикта гейта.
pub(crate) struct SpawnAttempt {
    pub(super) slot: Slot,
    pub(super) guard: SpawnLoop,
    /// Пик-фолбэк (#2738): модель спавна вместо основной карты этапа;
    /// None — основная модель этапа.
    pub(super) model: Option<uwuwu_domain::SpawnModel>,
}

/// Итог подготовки строки: `Snapshot` — работаем с исходным снапшотом,
/// `Cleared` — с очищенной тенью после round_transition,
/// `Skip` — строка снята с тика (enrichment/кап ревью-раундов).
pub(crate) enum RowPreparation {
    Snapshot,
    Cleared(Task),
    Skip,
}

impl TickUseCase {
    /// Один ход обхода глобальной очереди кандидатов (#1586): строка уже
    /// заняла своё место в порядке; здесь — подготовка, гард-цепочка и
    /// действие тика (спавн/автомерж/наблюдение). Эффекты — в общий
    /// счётчик капа и outcome тика; решение «какая строка следующая»
    /// здесь не принимается.
    pub(crate) async fn process_row(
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
    pub(crate) async fn prepare_row(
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
        // Гейт повторного тестирования (#2526) — до round_transition.
        if self
            .tester_gate_pass(view.board, prev, view.task_ref, effects.out)
            .await
        {
            return RowPreparation::Skip;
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
}
