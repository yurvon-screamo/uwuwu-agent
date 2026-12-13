use super::*;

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
        self.comment_verified_stateful_channel(number, text, reply_to, None, None)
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
        let (posted, stale) = self
            .comment_verified_stateful_channel(number, text, reply_to, channel, session)
            .await?;
        if stale {
            return Err(stale_comment_error(number));
        }
        Ok(posted)
    }

    /// Канал сессии: слот задачи, чьей текущей сессией является `session`
    /// (task_sessions через issue_fields). Нет сессии/слота — None.
    async fn session_channel(&self, number: u64, session: Option<&str>) -> Option<CommentChannel> {
        let session = session.map(str::trim).filter(|s| !s.is_empty())?;
        let fields = self.board.issue_fields(number).await.ok()?;
        // Дев-семья делит ячейку сессии (Design|Dev — один носитель):
        // та же сессия матчится в обоих слотах, приоритет — Dev (сама
        // ячейка), иначе каждая сессия разработчика уезжала бы в Design.
        let mut slots: Vec<uwuwu_domain::Slot> = uwuwu_domain::Slot::ALL.to_vec();
        slots.sort_by_key(|s| *s != uwuwu_domain::Slot::Dev);
        slots
            .iter()
            .find(|slot| {
                fields
                    .session(**slot)
                    .is_some_and(|s| s.as_str() == session)
            })
            .and_then(|slot| CommentChannel::of_slot(*slot))
    }

    pub async fn comment_verified_stateful_channel(
        &self,
        number: u64,
        text: &str,
        reply_to: Option<&str>,
        channel: Option<CommentChannel>,
        session: Option<&str>,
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
        // коммуникации с владельцем). Явный чужой парный канал при
        // известной сессии и системный — громкий отказ до поста.
        let own = self.session_channel(number, session).await;
        let effective = match channel {
            Some(explicit) => {
                if explicit == CommentChannel::System
                    || (own.is_some() && !explicit.allows_agent_write(own))
                {
                    return Err(UsecaseError::Board(format!(
                        "comment #{number}: channel «{}» is not writable from this session \
                         (own channel: {}) — verdicts go to your stage pair channel, \
                         owner questions to «user»",
                        crate::naming::channel_name(explicit),
                        own.map(crate::naming::channel_name).unwrap_or("unknown"),
                    )));
                }
                explicit
            }
            None => reply_channel.or(own).unwrap_or(CommentChannel::User),
        };
        let body = match &resolved_anchor {
            Some(anchor) => format!("> {anchor}\n\n{text}"),
            None => text.to_string(),
        };
        let posted = self
            .board
            .post_comment_in_channel(number, &body, effective)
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
                self.state.mark_own_comment(&id, self.clock.now_ms());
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
                self.state.mark_own_comment(&id, self.clock.now_ms());
                Ok((posted, false))
            }
        }
    }
}
