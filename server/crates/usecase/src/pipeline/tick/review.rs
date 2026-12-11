use super::*;

impl TickUseCase {
    /// Цикл-гвард ревью-контура (#1311): статус-переход классифицирует
    /// домен, счётчик — персистентный state тика. Считаются переходы
    /// «ревьювер вернул строку в работу» (ReviewResult→InProgress /
    /// ReviewPlan→Design — констатация request_changes без парсинга
    /// вердиктов, ADR-106); кап — [pipeline] review_round_cap. Кап достигнут —
    /// эскалация: Needs attention + структурный дайджест вместо раунда
    /// N+1, конвейер бросает строку. Возвращает true — строка снята
    /// с тика (вызывающему: continue).
    pub(crate) async fn review_round_pass(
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
    pub(crate) async fn round_transition(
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
    pub(crate) async fn review_round_force_park(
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
}
