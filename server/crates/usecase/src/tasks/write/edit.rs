use super::expectations::EditExpectations;
use super::*;

impl TaskWriteUseCase {
    pub(super) async fn edit_impl(
        &self,
        project: &str,
        number: u64,
        patch: TaskPatch,
    ) -> UsecaseResult<EditReceipt> {
        let board = self.board_of(project);
        if board.is_empty() {
            return Err(UsecaseError::Board(format!(
                "project «{project}» is not in the config"
            )));
        }
        let need_rows = patch.title.is_some();
        self.guard_patch_preconditions(&board, number, &patch)
            .await?;
        let rows = if need_rows {
            self.board.read_board(&board).await?
        } else {
            Vec::new()
        };
        // Ожидания контрольного чтения носителя (честная квитанция #1331):
        // после всех записей один read_issue сверяет всё изменённое.
        let mut want = EditExpectations {
            title: None,
            branch: None,
            pr: None,
            priority: None,
            automerge: None,
            depth: patch.depth,
            direct: patch.direct,
            complexity: None,
            kind: None,
        };
        let (status_delivery, owner_answer_ignored, verdict_without_transition) =
            self.edit_status_phase(&board, number, &patch).await?;
        want.title = self.edit_title_phase(number, &patch, &rows).await?;
        self.edit_fields_phase(&board, number, &patch, &mut want)
            .await?;
        self.verify_edit_delivery(&board, number, want).await?;
        Ok(EditReceipt {
            status: status_delivery,
            owner_answer_ignored,
            verdict_without_transition,
        })
    }

    async fn edit_status_phase(
        &self,
        board: &str,
        number: u64,
        patch: &TaskPatch,
    ) -> UsecaseResult<(Option<StatusDelivery>, bool, bool)> {
        let mut status_delivery: Option<StatusDelivery> = None;
        let mut owner_answer_ignored = false;
        let mut verdict_without_transition = false;
        if let Some(status) = patch.status {
            let answer = patch.owner_answer.as_deref();
            let (current, answer_used) = self
                .guard_canon(board, number, status, answer, patch)
                .await?;
            owner_answer_ignored = answer.is_some() && !answer_used;
            verdict_without_transition = patch.verdict.is_some() && current == status;
            // Гейт полноты полей на выходе из Analys (#1280): волна
            // аналитики обязана выпускать строки с явными Приоритетом
            // и Automerge — решение разбора, не пустота носителя.
            // Идемпотентная переустановка (current == status) — тоже выход
            // из Analys под гейтом; снос (Deleted) мимо — task_close
            // дубликатов полей не требует.
            if current == Status::Analys && status != Status::Deleted {
                self.ensure_analys_exit_complete(number, patch).await?;
            }
            tracing::info!(
                event = "board.status_transition",
                number,
                from = %naming::status_name(current),
                to = %naming::status_name(status),
                "Гард канона пропустил переход"
            );
            status_delivery = Some(self.board.set_status(board, number, status).await?);
            // Инвариант отложенного вердикта (#1837): статусная запись
            // с вердиктом записывает/перезаписывает его, без вердикта —
            // стирает; отложенный вердикт всегда описывает последнюю
            // статусную запись строки.
            self.state.set_review_verdict(board, number, patch.verdict);
        }
        Ok((
            status_delivery,
            owner_answer_ignored,
            verdict_without_transition,
        ))
    }

    /// Релейный пост использованного `owner_answer` комментарием владельца в канал user
    /// (#2733): актор `owner`, текст дословно. Штамп [`OWNER_ANSWER_RELAY_REF`] при kind
    /// `owner`: boot-загрузка PG-реестра поднимает такие посты после рестарта serve,
    /// UI-комментарии без штампа будят конвейер (#2605). Живая метка — сразу; проверки
    /// доставки чтением нет (fire-and-forget, провал — UC-58).
    /// #2789: `identity` вызывающего пишется в строку и живую метку; без неё метки нет.
    pub async fn post_owner_answer_comment(
        &self,
        number: u64,
        text: &str,
        identity: Option<&str>,
    ) -> UsecaseResult<PostedComment> {
        let author = CommentAuthor {
            kind: "owner".to_string(),
            actor_ref: Some(OWNER_ANSWER_RELAY_REF.to_string()),
            identity: identity.map(str::to_string),
        };
        let posted = self
            .board
            .post_comment_authored(number, text, CommentChannel::User, Some(&author))
            .await?;
        // Пустой id — нестандартный ответ носителя: маркировать нечего,
        // fail-open как у ролевых постов (возможна разовая эхо-будка).
        if posted.node_id.is_empty() {
            tracing::warn!(
                event = "write.delivery_unverified",
                kind = "owner_answer_relay",
                number,
                "node_id пуст — маркировка релея пропущена (fail-open)"
            );
        } else if let Some(identity) = identity {
            self.state
                .mark_own_comment(&posted.node_id, self.clock.now_ms(), Some(identity));
        }
        Ok(posted)
    }

    async fn edit_fields_phase(
        &self,
        board: &str,
        number: u64,
        patch: &TaskPatch,
        want: &mut EditExpectations,
    ) -> UsecaseResult<()> {
        // ветка/PR — нативные поля issue (в снапшоте не живут)
        let mut field_patch: Vec<(&str, Option<String>)> = Vec::new();
        if let Some(b) = &patch.branch {
            let name = uwuwu_domain::BranchName::parse(b).ok_or_else(|| {
                UsecaseError::Board(format!("branch «{b}» is invalid (spaces/glob characters)"))
            })?;
            field_patch.push(("Branch", Some(name.as_str().to_string())));
            want.branch = Some(name.as_str().to_string());
        }
        if let Some(p) = &patch.pr {
            let url = uwuwu_domain::PrUrl::parse(p)
                .ok_or_else(|| UsecaseError::Board(format!("PR «{p}» is not an http(s) URL")))?;
            field_patch.push(("PR", Some(url.as_str().to_string())));
            want.pr = Some(url.as_str().to_string());
        }
        if !field_patch.is_empty() {
            self.fields.store(number, &field_patch).await?;
        }
        // Приоритет/Automerge/Depth/Direct/Complexity — ячейки снапшота
        // доски: единая точка записи board-адаптера с кеш-гигиеной
        // (read-your-writes #1258); мимо неё значения протухали в снапшоте
        // до TTL (проба на проде 18.11). Глубина на edit (#2163) пишется
        // тем же портом, что и на create — ячейка Depth и кеш снапшота не
        // расходятся.
        if patch.priority.is_some()
            || patch.automerge.is_some()
            || patch.depth.is_some()
            || patch.direct.is_some()
            || patch.complexity.is_some()
        {
            self.board
                .set_board_cells(
                    board,
                    number,
                    patch.priority.as_deref(),
                    patch.automerge,
                    patch.direct,
                    patch.depth.map(naming::depth_name),
                    patch.complexity.as_deref(),
                )
                .await?;
            want.priority = patch.priority.clone();
            want.automerge = patch.automerge;
            want.complexity = patch.complexity.clone();
        }
        // тип — нативный issue Type (#1271): PATCH {"type": имя}, мимо
        // снапшота доски; контрольное чтение ниже сверяет парс носителя
        if let Some(kind) = patch.kind {
            self.board
                .set_issue_type(number, naming::task_type_native_name(kind))
                .await?;
            want.kind = Some(kind);
        }
        Ok(())
    }
}
