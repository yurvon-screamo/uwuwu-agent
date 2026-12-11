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
    ) -> UsecaseResult<String> {
        let (id, stale) = self
            .comment_verified_stateful(number, text, reply_to)
            .await?;
        if stale {
            return Err(stale_comment_error(number));
        }
        Ok(id)
    }

    /// Как `comment_verified`, но исход `Stale` не отказ: id поста известен,
    /// и вызывающий (вопросы #2007) обязан его сохранить — иначе коммент
    /// лежит в карточке неадресованным и будит держателя, а запись теряется.
    /// Возвращает (id, stale): stale = носитель пост не подтвердил.
    pub async fn comment_verified_stateful(
        &self,
        number: u64,
        text: &str,
        reply_to: Option<&str>,
    ) -> UsecaseResult<(String, bool)> {
        if text.trim().is_empty() {
            return Err(UsecaseError::Board("the comment is empty".into()));
        }
        // #2114: комментарий — штатный носитель вложений (скрины отчётов
        // через blob_put). Гард стоит в общей точке comment-путей: comment,
        // comment_verified и comment_verified_stateful (#2007) — до поста.
        crate::attachment_guard::guard(text)?;
        let body = match reply_to {
            Some(anchor) => format!("> {anchor}\n\n{text}"),
            None => text.to_string(),
        };
        let id = self.board.post_comment(number, &body).await?;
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
            return Ok((id, false));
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
                Ok((id, false))
            }
            Delivery::Stale => {
                tracing::error!(
                    event = "write.delivery_mismatch",
                    kind = "comment",
                    number,
                    "Пост коммента не подтвердился чтением ленты носителя"
                );
                Ok((id, true))
            }
            Delivery::Blind => {
                tracing::warn!(
                    event = "write.delivery_unverified",
                    kind = "comment",
                    number,
                    "Чтение ленты носителя не удалось — мутация принята, маркировка сохранена"
                );
                self.state.mark_own_comment(&id, self.clock.now_ms());
                Ok((id, false))
            }
        }
    }
}
