use super::*;

/// Громкий отказ гарда канала (#2399): агент пишет только в
/// пользовательский канал и каналы своей пары; системный зарезервирован.
fn channel_refused(
    number: u64,
    channel: CommentChannel,
    own: Option<CommentChannel>,
) -> UsecaseError {
    UsecaseError::Board(format!(
        "comment #{number}: channel «{}» is not writable from this session \
         (own channel: {}) — verdicts go to your stage pair channel, \
         owner questions to «user»; re-post with an explicit writable channel \
         or without the reply anchor",
        crate::naming::channel_name(channel),
        own.map(crate::naming::channel_name).unwrap_or("unknown"),
    ))
}

fn stale_comment_error(number: u64) -> UsecaseError {
    UsecaseError::Board(format!(
        "comment #{number}: the post was not confirmed by reading the carrier feed — \
         do not retry blindly (duplicate risk), verify via task_get"
    ))
}

impl TaskWriteUseCase {
    /// Коммент с квитанцией id: тот же write-путь, что `comment`, но
    /// идентификатор возвращается — адресованным комментам (#2007)
    /// нужен якорь записи вопроса/ответа. Пустой id носителя — fail-open
    /// как у `comment` (маркировка невозможна, пост принят).
    pub async fn comment_verified(
        &self,
        number: u64,
        text: &str,
        reply_to: Option<&str>,
    ) -> UsecaseResult<PostedComment> {
        let (posted, stale) = self
            .comment_verified_stateful(number, text, reply_to)
            .await?;
        if stale {
            return Err(stale_comment_error(number));
        }
        Ok(posted)
    }

    /// Как `comment_verified`, но исход `Stale` не отказ: id поста известен,
    /// и вызывающий (вопросы #2007) обязан его сохранить — иначе коммент
    /// лежит в карточке неадресованным и будит держателя, а запись теряется.
    /// Возвращает (PostedComment, stale): stale = носитель пост не подтвердил.
    /// Сверка доставки — прежняя, по node_id (верификация не меняется #2270).
    pub async fn comment_verified_stateful(
        &self,
        number: u64,
        text: &str,
        reply_to: Option<&str>,
    ) -> UsecaseResult<(PostedComment, bool)> {
        let oauth = crate::comment_oauth_author();
        self.comment_verified_stateful_channel(
            number,
            text,
            reply_to,
            None,
            None,
            None,
            oauth.as_deref(),
        )
        .await
    }

    /// Как `comment_verified`, но с каналом (#2399 UC-4).
    pub async fn comment_verified_channel(
        &self,
        number: u64,
        text: &str,
        reply_to: Option<&str>,
        channel: Option<CommentChannel>,
        session: Option<&str>,
    ) -> UsecaseResult<PostedComment> {
        // #2682 UC-148: прямой пост фабричного OAuth-клиента без
        // валидного `session` отклоняется ДО гарда канала и до записи.
        // Проверяется только форма входа (`SessionRef::parse` — префикс
        // `ses_`), разрешимость не проверяется (слово владельца 8537);
        // медиированные пути вопросов сюда не ходят по построению.
        if crate::comment_factory_client()
            && !session.is_some_and(|s| uwuwu_domain::SessionRef::parse(s).is_some())
        {
            tracing::warn!(
                event = "comment.session_required",
                number,
                "Прямой пост фабричного клиента без валидной session отклонён (#2682)"
            );
            return Err(UsecaseError::Board(format!(
                "comment #{number}: `session` is required for factory-client posts (#2682): \
                 pass the literal session id from your spawn prompt or take it from the shell \
                 `echo $OPENCODE_SESSION_ID` — the post was refused before writing"
            )));
        }
        let oauth = crate::comment_oauth_author();
        let (posted, stale) = self
            .comment_verified_stateful_channel(
                number,
                text,
                reply_to,
                channel,
                session,
                None,
                oauth.as_deref(),
            )
            .await?;
        if stale {
            return Err(stale_comment_error(number));
        }
        Ok(posted)
    }

    /// Слот сессии: чьей текущей ячейкой является `session`
    /// (task_sessions через issue_fields). Нет сессии/слота — None.
    /// Дев-семья делит ячейку (Design|Dev): приоритет — Dev (сама
    /// ячейка), иначе каждая сессия разработчика матчилась бы в Design.
    async fn session_slot(&self, number: u64, session: Option<&str>) -> Option<uwuwu_domain::Slot> {
        let session = session.map(str::trim).filter(|s| !s.is_empty())?;
        let fields = self.board.issue_fields(number).await.ok()?;
        let mut slots: Vec<uwuwu_domain::Slot> = uwuwu_domain::Slot::ALL.to_vec();
        slots.sort_by_key(|s| *s != uwuwu_domain::Slot::Dev);
        slots
            .iter()
            .copied()
            .find(|slot| fields.session(*slot).is_some_and(|s| s.as_str() == session))
    }

    /// Проект строки по доскам конфига — первый ключ мастер-резолва
    /// (#2605): строка живёт ровно на одной доске.
    async fn project_of_number(&self, number: u64) -> Option<String> {
        for (project, board) in &self.boards {
            if self.board.row_exists(board, number).await.unwrap_or(false) {
                return Some(project.clone());
            }
        }
        None
    }

    /// Иерархия автора комментария (#2605 UC-1/UC-2): явный hint →
    /// слот сессии → мастер-роль волны → дример → OAuth-клиент
    /// транспорта → None (носитель штампует scoped-актор/«agent»).
    /// Пары гарда канала — от роли сессии (слот или мастер),
    /// hint в гард не входит (вопрос пары адресата этим не сужается).
    async fn resolve_comment_author(
        &self,
        number: u64,
        session: Option<&str>,
        actor_hint: Option<&str>,
        oauth_ref: Option<&str>,
    ) -> (
        Option<CommentAuthor>,
        Vec<CommentChannel>,
        Option<CommentChannel>,
    ) {
        let slot = self.session_slot(number, session).await;
        let mut own_default = slot.and_then(CommentChannel::of_slot);
        let mut own: Vec<CommentChannel> = match slot {
            Some(uwuwu_domain::Slot::Design) | Some(uwuwu_domain::Slot::Dev) => {
                vec![CommentChannel::Design, CommentChannel::Dev]
            }
            Some(s) => CommentChannel::of_slot(s).into_iter().collect(),
            None => Vec::new(),
        };
        let mut master_role: Option<String> = None;
        let trimmed = session.map(str::trim).filter(|s| !s.is_empty());
        if slot.is_none() {
            if let Some(ses) = trimmed {
                let project = self.project_of_number(number).await;
                match self.state.master_role_of_session(ses, project.as_deref()) {
                    MasterRoleLookup::Found(role) => {
                        own = vec![crate::naming::channel_of_actor_kind(&role)];
                        own_default = own.first().copied();
                        master_role = Some(role);
                    }
                    MasterRoleLookup::Ambiguous => {
                        tracing::warn!(
                            event = "comment.author_ambiguous",
                            number,
                            session = ses,
                            "сессия привязана к нескольким мастер-ролям — автор не угадывается"
                        );
                    }
                    MasterRoleLookup::NotFound => {}
                }
            }
        }
        let dreamer = trimmed.is_some_and(|ses| self.state.is_dreamer_session(ses));
        let author_by_session = actor_hint
            .map(str::trim)
            .filter(|h| !h.is_empty())
            .map(CommentAuthor::role)
            .or_else(|| slot.map(|s| CommentAuthor::role(s.actor_kind())))
            .or_else(|| master_role.map(CommentAuthor::role))
            .or_else(|| dreamer.then(|| CommentAuthor::role("dreamer")));
        // #2682 Low-2: различитель остатка — session передана, но не
        // разрешилась (ручная/кросс-строковая с OAuth-штампом проходит
        // по слову 8537; стадийная с неверной session — остаток режима).
        // Телеметрия, не проверка: пост принимается как прежде.
        if author_by_session.is_none() {
            if let (Some(ses), Some(oauth)) =
                (trimmed, oauth_ref.map(str::trim).filter(|r| !r.is_empty()))
            {
                tracing::info!(
                    event = "comment.oauth_fallback_with_session",
                    number,
                    session = ses,
                    oauth_ref = oauth,
                    "session передана, но не разрешилась; автор — OAuth-клиент транспорта (#2682)"
                );
            }
        }
        let author = author_by_session.or_else(|| {
            oauth_ref
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .map(CommentAuthor::oauth)
        });
        (author, own, own_default)
    }

    // Восемь параметров с OAuth-снимком #2605 — принятый техдолг
    // value-объекта комментария, как у set_board_cells (#1662).
    #[allow(clippy::too_many_arguments)]
    pub async fn comment_verified_stateful_channel(
        &self,
        number: u64,
        text: &str,
        reply_to: Option<&str>,
        channel: Option<CommentChannel>,
        session: Option<&str>,
        actor_hint: Option<&str>,
        oauth_ref: Option<&str>,
    ) -> UsecaseResult<(PostedComment, bool)> {
        if text.trim().is_empty() {
            return Err(UsecaseError::Board("the comment is empty".into()));
        }
        // #2114: комментарий — штатный носитель вложений (скрины отчётов
        // через blob_put). Гард стоит в общей точке comment-путей: comment,
        // comment_verified и comment_verified_stateful (#2007) — до поста.
        crate::attachment_guard::guard(text)?;
        // reply_to по database_id (#2270): числовой якорь резолвится в
        // цитату комментария ленты; незнакомый номер — громкий отказ,
        // а не цитата самого номера. Нечисловой якорь — литеральная
        // цитата как прежде (внутренние якоря вопросов нечисловы).
        let mut reply_channel: Option<CommentChannel> = None;
        let resolved_anchor = match reply_to {
            Some(raw) if raw.trim().parse::<u64>().is_ok() => {
                let wanted: u64 = raw.trim().parse().expect("parsed above");
                let feed = self.board.latest_comments(number).await?;
                let found = feed
                    .iter()
                    .find(|c| c.database_id == Some(wanted))
                    .ok_or_else(|| {
                        UsecaseError::Board(format!(
                            "comment #{number}: reply_to {wanted} — no comment with that \
                             database_id in the visible feed; re-read task_get and pass a \
                             shown comment_id (or a literal quote anchor)"
                        ))
                    })?;
                reply_channel = Some(found.channel);
                let first_line = found
                    .body
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .unwrap_or_default()
                    .chars()
                    .take(200)
                    .collect::<String>();
                Some(first_line)
            }
            other => other.map(str::to_string),
        };
        // Канал поста (#2399 UC-4): явный > канал цели reply (тред не
        // переезжает) > канал слота сессии > пользовательский (дефолт
        // коммуникации с владельцем). Гард един для явной ветки и
        // наследования: системный канал запрещён всегда; при известной
        // сессии допустимы только пользовательский и каналы её пары
        // (дев-семья — Design и Dev); чужой парный — громкий отказ до
        // поста, а не молчаливая запись в чужой канал через reply_to.
        // #2605: автор по иерархии источников (hint → слот → мастер-
        // роль → дример → OAuth); гард канала — по роли сессии.
        let (author, allowed, own) = self
            .resolve_comment_author(number, session, actor_hint, oauth_ref)
            .await;
        // Правило допустимости — доменное (единственный владелец);
        // здесь только множество пар текущей сессии.
        let writable = |ch: CommentChannel| ch.allows_agent_write(&allowed);
        let effective = match channel {
            Some(explicit) => {
                if !writable(explicit) {
                    return Err(channel_refused(number, explicit, own));
                }
                explicit
            }
            None => {
                if let Some(inherited) = reply_channel {
                    if !writable(inherited) {
                        return Err(channel_refused(number, inherited, own));
                    }
                }
                reply_channel.or(own).unwrap_or(CommentChannel::User)
            }
        };
        let body = match &resolved_anchor {
            Some(anchor) => format!("> {anchor}\n\n{text}"),
            None => text.to_string(),
        };
        // #2605 Low-3 ревью кода: внешний oauth-пост своим не
        // маркируется — зеркало boot-исключения oauth в
        // state_pg_worker; иначе фильтр self-эха срежет внешний
        // комментарий у держателя. Ролевые посты маркируются как прежде.
        // #2789: идентичность автора — валидная форма сессии из
        // параметра пути (`SessionRef::parse`); та же идентичность
        // пишется в строку (`author_identity`) и в живую метку —
        // один источник (`CommentAuthor.identity`). Пост с автором
        // kind `oauth` идентичность не несёт никуда: метки нет,
        // строка NULL (релей внешнего клиента — отдельный путь
        // `post_owner_answer_comment` с автором kind `owner`).
        let is_oauth = author.as_ref().is_some_and(|a| a.kind == "oauth");
        let mark_own = !is_oauth;
        let identity = if is_oauth {
            None
        } else {
            session
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(uwuwu_domain::SessionRef::parse)
                .map(|r| r.as_str().to_string())
        };
        let author = author.map(|a| a.with_identity(identity.clone()));
        let posted = self
            .board
            .post_comment_authored(number, &body, effective, author.as_ref())
            .await?;
        let id = posted.node_id.clone();
        // Пустой id — нестандартный ответ носителя: маркировка и
        // контрольное чтение невозможны, fail-open (возможна разовая
        // эхо-будка) — поведение маркировки сохранено (#1204).
        if id.is_empty() {
            tracing::warn!(
                event = "write.delivery_unverified",
                kind = "comment",
                number,
                "node_id пуст — верификация доставки невозможна (fail-open)"
            );
            return Ok((posted, false));
        }
        // Контрольное чтение ленты: коммент присутствует = факт доставки.
        let repo = self.board.clone();
        let needle = id.clone();
        match verify_carrier(
            self.clock.as_ref(),
            move || {
                let repo = repo.clone();
                async move { repo.latest_comments(number).await }
            },
            move |cs: &Vec<CommentRef>| cs.iter().any(|c| c.id == needle),
        )
        .await
        {
            Delivery::Verified(_) => {
                if mark_own {
                    self.state
                        .mark_own_comment(&id, self.clock.now_ms(), identity.as_deref());
                }
                Ok((posted, false))
            }
            Delivery::Stale => {
                tracing::error!(
                    event = "write.delivery_mismatch",
                    kind = "comment",
                    number,
                    "Пост коммента не подтвердился чтением ленты носителя"
                );
                Ok((posted, true))
            }
            Delivery::Blind => {
                tracing::warn!(
                    event = "write.delivery_unverified",
                    kind = "comment",
                    number,
                    "Чтение ленты носителя не удалось — мутация принята, маркировка сохранена"
                );
                if mark_own {
                    self.state
                        .mark_own_comment(&id, self.clock.now_ms(), identity.as_deref());
                }
                Ok((posted, false))
            }
        }
    }
}
