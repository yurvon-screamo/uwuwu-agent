use super::*;

/// Исход гейта (#2526): true — вход удержан/запаркован, строка снята
/// с тика (re-entry маркер не ставится, промпт/спавн тестера нет).
impl TickUseCase {
    /// HEAD ветки из пробы PR — единственная точка чтения (#2526).
    /// Err пробы ≡ неизвестный HEAD: warn + None, дальше гейт ведёт
    /// себя fail-open одинаково на записи и на сверке.
    pub(crate) async fn head_sha_of(&self, board: &BoardPlan, task: &Task) -> Option<String> {
        match self
            .prs
            .probe(
                &board.repo,
                task.pr().map(|u| u.as_str()),
                task.branch().map(|b| b.as_str()),
            )
            .await
        {
            Ok(probe) => probe.head_sha,
            Err(e) => {
                tracing::warn!(
                    event = "tester_gate.head_unknown",
                    number = task.number(),
                    error = %e,
                    "HEAD пробы PR неизвестен — гейт тестера fail-open"
                );
                None
            }
        }
    }

    /// Матрица гейта по наблюдённому тиком переходу (#2526): запись
    /// fail-HEAD на `Testing → In Progress`, очистка на pass-выходе и
    /// прочих выходах из Testing, точка сверки на входе в Testing при
    /// заданном fail-состоянии (канонический маршрут через Result
    /// review этим покрыт: `In Progress → ReviewResult` состояние не
    /// трогает). `ReviewTesting → Testing` — вне гейта всегда.
    pub(crate) async fn tester_gate_pass(
        &self,
        board: &BoardPlan,
        prev: Option<Status>,
        task: &Task,
        out: &mut TickOutcome,
    ) -> bool {
        let cur = task.status();
        if prev == Some(Status::Testing) && cur == Status::InProgress {
            self.tester_fail_record(board, task).await;
            return false;
        }
        if prev == Some(Status::Testing) {
            // pass (`Testing → ReviewTesting`) и прочие выходы из
            // fail-цикла: гейт-состояние очищено целиком.
            self.state
                .set_tester_fail_state(&board.board, task.number(), None);
            return false;
        }
        if cur != Status::Testing || prev == Some(Status::ReviewTesting) {
            return false;
        }
        self.tester_entry_check(board, task, out).await
    }

    /// Fail тестера: записать текущий HEAD. Новый HEAD против
    /// записанного сбрасывает счётчик удержаний (счётчик принадлежит
    /// эпизоду HEAD — перенос через Err-допуск закрыт здесь); тот же
    /// HEAD счётчик сохраняет. HEAD неизвестен — запись пропущена.
    async fn tester_fail_record(&self, board: &BoardPlan, task: &Task) {
        let Some(head) = self.head_sha_of(board, task).await else {
            return;
        };
        let recorded = self.state.tester_fail_state(&board.board, task.number());
        let holds = match &recorded {
            Some((recorded_head, holds)) if *recorded_head == head => *holds,
            _ => 0,
        };
        self.state
            .set_tester_fail_state(&board.board, task.number(), Some((head, holds)));
    }

    /// Вход в Testing (prev ≠ ReviewTesting): без fail-состояния —
    /// первый тест-цикл, базовая линия текущим HEAD; с ним — сверка.
    async fn tester_entry_check(
        &self,
        board: &BoardPlan,
        task: &Task,
        out: &mut TickOutcome,
    ) -> bool {
        let recorded = self.state.tester_fail_state(&board.board, task.number());
        let Some((fail_head, holds)) = recorded else {
            if let Some(head) = self.head_sha_of(board, task).await {
                self.state
                    .set_tester_fail_state(&board.board, task.number(), Some((head, 0)));
            }
            return false;
        };
        let Some(head) = self.head_sha_of(board, task).await else {
            // HEAD неизвестен: fail-open, состояние не тронуто.
            return false;
        };
        if head != fail_head {
            // Новая дельта (коммит разработчика или sync-коммиты
            // тестера по слову владельца): обычный повторный ход.
            self.state
                .set_tester_fail_state(&board.board, task.number(), Some((head, 0)));
            return false;
        }
        if holds == 0 {
            self.tester_gate_hold(board, task, out, head).await
        } else {
            self.tester_gate_park(board, task, out, head).await
        }
    }

    /// Первое удержание на неизменном HEAD: строка возвращается в
    /// In Progress (dev-слот), счётчик = 1 после успешного
    /// `set_status`. Отказ записи: счётчик и состояние не тронуты,
    /// `last_seen` не продвинут — следующий тик видит вход заново.
    async fn tester_gate_hold(
        &self,
        board: &BoardPlan,
        task: &Task,
        out: &mut TickOutcome,
        head: String,
    ) -> bool {
        tracing::warn!(
            event = "tester_gate.held",
            number = task.number(),
            head = %head,
            "Repeat Testing entry on unchanged HEAD — round held, row back to In Progress"
        );
        let digest = format!(
            "⚠︎ Tester gate: повторный вход в Testing на неизменном HEAD {head} после \
             fail тестера — раунд не спавнится, строка возвращена в In Progress. \
             Исправьте причину fail, запушьте новый коммит и верните строку в тестирование."
        );
        if let Err(e) = self
            .board
            .set_status(&board.board, task.number(), Status::InProgress)
            .await
        {
            out.actions_failed += 1;
            self.log_action_failed(out, task, e);
            return true;
        }
        self.state
            .set_tester_fail_state(&board.board, task.number(), Some((head, 1)));
        self.state
            .set_last_seen_status(&board.board, task.number(), Status::InProgress);
        if let Err(e) = self.board.post_comment(task.number(), &digest).await {
            out.actions_failed += 1;
            self.log_action_failed(out, task, e);
        }
        out.tester_gate_flagged += 1;
        true
    }

    /// Второй такой вход на том же HEAD: парковка в Needs attention с
    /// одним дайджестом-вопросом владельцу, гейт-состояние очищено
    /// целиком после успешной парковки (возврат владельца по
    /// owner_answer не упирается в старое удержание).
    async fn tester_gate_park(
        &self,
        board: &BoardPlan,
        task: &Task,
        out: &mut TickOutcome,
        head: String,
    ) -> bool {
        tracing::warn!(
            event = "tester_gate.parked",
            number = task.number(),
            head = %head,
            "Repeat Testing entry on unchanged HEAD again — parked in Needs attention"
        );
        let digest = format!(
            "⚠︎ Tester gate: повторный вход в Testing на неизменном HEAD {head} после \
             fail тестера — второй раз подряд. Вместо очередного дельта-раунда без \
             дельты строка запаркована в Needs attention: запушьте фикс (или разрешите \
             тестеру sync-коммиты) и верните строку в работу."
        );
        if let Err(e) = self
            .board
            .set_status(&board.board, task.number(), Status::NeedsAttention)
            .await
        {
            out.actions_failed += 1;
            self.log_action_failed(out, task, e);
            return true;
        }
        self.state
            .set_tester_fail_state(&board.board, task.number(), None);
        self.state
            .set_last_seen_status(&board.board, task.number(), Status::NeedsAttention);
        if let Err(e) = self.board.post_comment(task.number(), &digest).await {
            out.actions_failed += 1;
            self.log_action_failed(out, task, e);
        }
        out.tester_gate_flagged += 1;
        true
    }
}
