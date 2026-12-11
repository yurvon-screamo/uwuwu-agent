use super::*;

impl TickUseCase {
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
    pub(crate) async fn report_automerge_probe_failure(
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
    pub(crate) async fn automerge_branch(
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

    /// Единая Err-рука путей доставки стадии (#1288): SessionNotFound —
    /// dead-session класс, маршрутизация потери (`session_lost_pass`);
    /// прочие отказы — как раньше (лог, ретрай следующим тиком).
    #[allow(clippy::too_many_arguments)] // вердикт-проход: контекст строки+тики, прецедент stall_action
    pub(crate) async fn stage_delivery_err(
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
}
