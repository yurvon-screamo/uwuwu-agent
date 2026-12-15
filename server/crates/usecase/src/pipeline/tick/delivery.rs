use super::*;

impl TickUseCase {
    /// Тело коммента тихого отказа пробы (#2212, NFT-1). Единая точка
    /// сборки: ключ эпизода строится из именно этого текста.
    pub(crate) fn automerge_probe_failure_comment(error: &str) -> String {
        format!("автомерж: проба PR отказала — {error}, строка остаётся в Review")
    }

    /// Ключ эпизода (#2382): нормализованное тело комментария с обеих сторон
    /// (новый отказ и лента). Вырезаются относительные длительности — Core
    /// «(in ~N min)» и Secondary «Retry-After Ns» → «Retry-After».
    pub(crate) fn automerge_probe_episode_key(body: &str) -> String {
        Self::strip_retry_after(&Self::strip_countdown(body))
    }

    fn strip_countdown(body: &str) -> String {
        let mut out = String::with_capacity(body.len());
        let mut rest = body;
        while let Some(at) = rest.find(" (in ~") {
            let Some(end) = rest[at..].find(" min)") else {
                break;
            };
            out.push_str(&rest[..at]);
            rest = &rest[at + end + " min)".len()..];
        }
        out.push_str(rest);
        out
    }

    fn strip_retry_after(body: &str) -> String {
        let mut out = String::with_capacity(body.len());
        let mut rest = body;
        while let Some(at) = rest.find("Retry-After ") {
            let after = &rest[at + "Retry-After ".len()..];
            let digits = after.bytes().take_while(|b| b.is_ascii_digit()).count();
            if digits == 0 || !after[digits..].starts_with('s') {
                break;
            }
            out.push_str(&rest[..at]);
            out.push_str("Retry-After");
            rest = &after[digits + 1..];
        }
        out.push_str(rest);
        out
    }

    /// Эпизодная публикация transient-отказа пробы (#2382, восстановлена
    /// #2466): ровно один след на эпизод. Маркер главнее ленты: тот же
    /// ключ — молчим; Some("")/иной ключ — публикуем без ленты; None —
    /// легаси-поиск по ленте с усыновлением. Fail-open при отказе чтения;
    /// отказ поста маркер не ставит и растит actions_failed один раз.
    pub(crate) async fn report_automerge_probe_failure(
        &self,
        board: &str,
        out: &mut TickOutcome,
        task: &Task,
        message: &str,
    ) {
        let body = Self::automerge_probe_failure_comment(message);
        self.publish_automerge_episode(board, out, task, &body)
            .await;
    }

    /// Тело коммента закрытого целевого PR (#2613): называет URL ячейки,
    /// голову PR и ветку строки — причина терминальности видна владельцу.
    pub(crate) fn automerge_closed_comment(
        url: &str,
        head_ref: Option<&str>,
        branch: Option<&str>,
    ) -> String {
        format!(
            "автомерж: PR в ячейке закрыт без мержа — {url}, голова PR: {}, ветка строки: {}, строка остаётся в Review до решения владельца",
            head_ref.filter(|h| !h.is_empty()).unwrap_or("неизвестна"),
            branch.filter(|b| !b.is_empty()).unwrap_or("не задана")
        )
    }

    /// Эпизодная публикация закрытого целевого PR (#2613): тот же маркер
    /// и дедуп, что у probe-failure (#2382); тело своё — проба отказала
    /// успешно, текст отказа пробы здесь лгал бы.
    pub(crate) async fn report_automerge_closed_terminal(
        &self,
        board: &str,
        out: &mut TickOutcome,
        task: &Task,
        url: Option<&str>,
        head_ref: Option<&str>,
    ) {
        let body = Self::automerge_closed_comment(
            url.unwrap_or("не указан"),
            head_ref,
            task.branch().map(|b| b.as_str()),
        );
        self.publish_automerge_episode(board, out, task, &body)
            .await;
    }

    /// Тело коммента уже идущего мержа (#2631): стабильный текст без
    /// счётчиков и длительностей — ключ эпизода не должен плавать
    /// между тиками; называет URL PR.
    pub(crate) fn automerge_merge_in_progress_comment(url: &str) -> String {
        format!(
            "автомерж: мерж PR уже идёт в форже — {url}, строка остаётся в Review, мерж будет предложен следующим тиком"
        )
    }

    /// Эпизодная публикация уже идущего мержа (#2631): тот же маркер
    /// и дедуп, что у probe-failure (#2382) и closed-terminal (#2613).
    pub(crate) async fn report_automerge_merge_in_progress(
        &self,
        board: &str,
        out: &mut TickOutcome,
        task: &Task,
        url: &str,
    ) {
        let body = Self::automerge_merge_in_progress_comment(url);
        self.publish_automerge_episode(board, out, task, &body)
            .await;
    }

    /// Общая эпизодная публикация (#2382): ровно один след на ключ тела.
    pub(crate) async fn publish_automerge_episode(
        &self,
        board: &str,
        out: &mut TickOutcome,
        task: &Task,
        body: &str,
    ) {
        let key = Self::automerge_probe_episode_key(body);
        match self.state.automerge_probe_episode(board, task.number()) {
            Some(marker) if marker == key => {
                tracing::debug!(
                    event = "automerge.probe_failure_deduped",
                    number = task.number()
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
        if let Err(e) = self.board.post_comment(task.number(), body).await {
            out.actions_failed += 1;
            self.log_action_failed(out, task, e);
            return;
        }
        self.state
            .set_automerge_probe_episode(board, task.number(), Some(key));
    }

    /// Плечо automerge: observe — probe-лог, live — счётчик мержей (#1848).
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
        let outcome = match self.automerge(view.board, task, effects.out).await {
            Ok(outcome) => outcome,
            Err(e) => {
                // #2466: transient-отказ пробы — эпизодная публикация и
                // возврат Ok БЕЗ сброса маркера. Возврат Err запрещён
                // контрактом: process_row пробрасывает его «?» и обрывает
                // весь обход тика (run_finish не вызывается) — при долгой
                // мёртвой авторизации это клин конвейера за одной строкой
                // вместо петли bounce. Definitive-отказ пробы уже bounce'нут
                // внутри automerge() (#2422); сюда доходят только отказы
                // записи самого bounce.
                if let UsecaseError::PrTransient(message) = &e {
                    self.report_automerge_probe_failure(
                        &view.board.board,
                        effects.out,
                        task,
                        message,
                    )
                    .await;
                    return Ok(());
                }
                return Err(self.log_action_failed(effects.out, task, e));
            }
        };
        // #2613: закрытый целевой PR — эпизодная публикация у вызывающего;
        // маркер НЕ очищается в Some("") (его ставит публикация), иначе
        // коммент переопубликовывался бы каждый тик.
        if let AutomergeOutcome::ClosedTerminal { url, head_ref } = &outcome {
            self.report_automerge_closed_terminal(
                &view.board.board,
                effects.out,
                task,
                url.as_deref(),
                head_ref.as_deref(),
            )
            .await;
            return Ok(());
        }
        // #2631: мерж уже идёт в форже — эпизодная публикация у
        // вызывающего; маркер НЕ очищается в Some("") (его ставит
        // публикация), иначе коммент переопубликовывался бы каждый тик.
        if let AutomergeOutcome::MergeInProgress { url } = &outcome {
            self.report_automerge_merge_in_progress(&view.board.board, effects.out, task, url)
                .await;
            return Ok(());
        }
        // #2382: успешная проба (Ok шлюза любого исхода) закрывает эпизод —
        // следующий отказ с тем же ключом опубликуется снова.
        self.state.set_automerge_probe_episode(
            &view.board.board,
            task.number(),
            Some(String::new()),
        );
        if outcome == AutomergeOutcome::Merged {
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
