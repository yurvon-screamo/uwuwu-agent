use super::*;

impl TickUseCase {
    /// Тело коммента тихого отказа пробы (#2212, NFT-1). Единая точка
    /// сборки: ключ эпизода строится из именно этого текста.
    pub(crate) fn automerge_probe_failure_comment(error: &str) -> String {
        format!("автомерж: проба PR отказала — {error}, строка остаётся в Review")
    }

    /// Ключ эпизода отказа пробы (#2382): нормализованное тело комментария.
    /// Вырезаются относительные длительности — Core «(in ~N min)» (абсолютный
    /// reset остаётся частью ключа) и Secondary «Retry-After Ns» (сводится к
    /// «Retry-After»); остальной текст без изменений. Один и тот же ключ
    /// строится с обеих сторон: у нового отказа и у готового тела из ленты.
    pub(crate) fn automerge_probe_episode_key(body: &str) -> String {
        let mut out = String::with_capacity(body.len());
        let mut rest = body;
        while !rest.is_empty() {
            let core_at = rest.find(" (in ~");
            let secondary_at = rest.find("Retry-After ");
            let next = match (core_at, secondary_at) {
                (Some(a), Some(b)) => a.min(b),
                (Some(a), None) => a,
                (None, Some(b)) => b,
                (None, None) => {
                    out.push_str(rest);
                    break;
                }
            };
            out.push_str(&rest[..next]);
            let tail = &rest[next..];
            if let Some(stripped) = tail.strip_prefix(" (in ~") {
                match stripped.find(" min)") {
                    Some(end) => rest = &stripped[end + " min)".len()..],
                    None => {
                        out.push_str(tail);
                        break;
                    }
                }
            } else if let Some(stripped) = tail.strip_prefix("Retry-After ") {
                let digits = stripped.bytes().take_while(|b| b.is_ascii_digit()).count();
                if digits > 0 && stripped[digits..].starts_with('s') {
                    out.push_str("Retry-After");
                    rest = &stripped[digits + 1..];
                } else {
                    out.push_str(tail);
                    break;
                }
            } else {
                out.push_str(tail);
                break;
            }
        }
        out
    }

    /// NFT-1 (#2212) + эпизодность (#2382): отказ пробы оставляет ровно один
    /// след на эпизод. Живой маркер главнее ленты: Some(K) с тем же ключом —
    /// молчим; Some("") (успех закрыл эпизод) и Some(K1!=K) (смена причины) —
    /// публикуем без чтения ленты. None — легаси-ветка: самый свежий коммент
    /// ленты с тем же ключом усыновляется как маркер без поста. Отказ чтения
    /// ленты не глушит причину (fail-open); отказ поста маркер не ставит.
    /// `Pending` (NFT-2) сюда не попадает: это норма без следа.
    pub(crate) async fn report_automerge_probe_failure(
        &self,
        board: &str,
        out: &mut TickOutcome,
        task: &Task,
        message: &str,
    ) {
        let body = Self::automerge_probe_failure_comment(message);
        let key = Self::automerge_probe_episode_key(&body);
        match self.state.automerge_probe_episode(board, task.number()) {
            Some(marker) if marker == key => {
                tracing::debug!(
                    event = "automerge.probe_failure_deduped",
                    number = task.number(),
                    "Повтор эпизода отказа пробы — в ленту не публикуется"
                );
                return;
            }
            Some(_) => {}
            None => match self.board.latest_comments(task.number()).await {
                Ok(comments)
                    if comments
                        .iter()
                        .rev()
                        .any(|c| Self::automerge_probe_episode_key(&c.body) == key) =>
                {
                    self.state
                        .set_automerge_probe_episode(board, task.number(), Some(key));
                    return;
                }
                Ok(_) => {}
                Err(e) => tracing::warn!(
                    event = "automerge.failure_comment_dedup_read_failed",
                    number = task.number(),
                    error = %e,
                    "Лента комментов недоступна — дедуп отказа, причина публикуется"
                ),
            },
        }
        if let Err(e) = self.board.post_comment(task.number(), &body).await {
            self.log_action_failed(out, task, e);
            return;
        }
        self.state
            .set_automerge_probe_episode(board, task.number(), Some(key));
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
                    self.report_automerge_probe_failure(
                        &view.board.board,
                        effects.out,
                        task,
                        message,
                    )
                    .await;
                }
                return Err(self.log_action_failed(effects.out, task, e));
            }
        };
        // #2382: успешная проба (Ok шлюза любого исхода) закрывает эпизод —
        // следующий отказ с тем же ключом опубликуется снова.
        self.state.set_automerge_probe_episode(
            &view.board.board,
            task.number(),
            Some(String::new()),
        );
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
