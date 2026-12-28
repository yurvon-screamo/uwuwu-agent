//! Тело тика: чтение досок → сканы → нестрочные проходы (master CI, пара
//! fast-строк, вопросы) → обход строк. Вынесен из tick.rs — канон размеров
//! (uwuwu#2333).

use super::*;

impl TickUseCase {
    pub async fn run(&self, plan: &TickPlan) -> UsecaseResult<TickOutcome> {
        let mut out = TickOutcome::default();
        let mut boards = self.run_read_boards(plan, &mut out).await?;
        let enrich_failed = self.run_enrich(&mut boards).await;
        // Гигиена контура вопросов (#2007): записи закрытых вопросов старше
        // TTL, счётчики/индекс адресованных — по уходу строки с досок.
        // Строки читаются до collect_candidates: тот дренирует снапшот.
        // Неполное зрение — prune не ходит: отказ чтения одной доски (#1503)
        // выкинул бы её строки из live, и гигиена снесла бы открытые вопросы,
        // кап и индекс адресованных целой доски. Канон репо: dreamer.rs («полное зрение — условие prune»).
        if let Some(live) = question_live_rows(&boards, &out.boards_failed) {
            self.state.prune_questions(&live);
        }
        let scan = self.run_scan(&boards, &mut out).await;
        let (preempt_pool, row_sessions) = self.run_preempt_row_victims(&boards, &scan.scan);
        self.run_preempt_nonrow_victims(&preempt_pool, &row_sessions, &scan.per_exec);
        let global_active: usize = if scan.any_ok {
            scan.scan.iter().filter(|s| s.busy).count()
        } else {
            scan.fallback_active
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
        let peak_victims = self.run_peak_victims(plan, &boards, &scan.scan, only, now);
        self.peak_abort_pass(&peak_victims, &preempt_pool, &mut active_now, &mut out)
            .await;
        // Watcher красного master (uwuwu#2492): до обхода строк и до
        // дренирования снапшота кандидатами — поиск дубля по тайтлу
        // смотрит в живой снапшот досок. Только Live.
        if plan.mode == Mode::Live {
            self.master_ci_pass(&boards, now_ms, &mut out).await;
        }
        // Граница возвратов мёртвого хода (#2793): прунинг карты по
        // снапшоту досок до дебаг-фильтра кандидатов — фильтр
        // UWUWU_ONLY_TASK не должен стирать границы прочих строк.
        {
            let mut map = self.turn_returns.lock().unwrap();
            prune_turn_returns(&mut map, &boards, &out.boards_failed);
        }
        // Мастер-пара fast-строк (uwuwu#3258): до обхода строк, одна доставка на пару.
        self.pair_pass(
            plan,
            &boards,
            &scan,
            &enrich_failed,
            &mut active_now,
            &mut out,
        )
        .await;
        let rows = collect_candidates(&mut boards, only);
        let holders = self.stage_holders(&rows);
        // Вопросы агентов (#2007): проход до обхода строк — слот из общего
        // active_now, правило порядка по карте держателей стадий. Исключение
        // из «проход ячейки не читает»: снапшот служит только порядку,
        // резолв адресата вопроса остался в task_ask.
        self.question_pass(plan, &holders, &mut active_now, &mut out)
            .await;
        for (_, _, board, task) in &rows {
            // Пер-проектное зрение (#1263): контекст доски — список её
            // исполнителя; чужие исполнители зрение проекта не гасят.
            let executor = self.sessions.project_executor_name(&board.project);
            let sightings = scan
                .sight_by_executor
                .get(executor.as_str())
                .and_then(|v| v.as_deref());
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
            let mut effects = row::RowEffects {
                active_now: &mut active_now,
                out: &mut out,
            };
            self.process_row(&view, &mut effects).await?;
        }
        self.run_finish(&out, plan);
        Ok(out)
    }
}
