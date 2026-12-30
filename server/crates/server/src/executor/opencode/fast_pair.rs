//! Пробы пары fast-строк (uwuwu#3258): токены контекста сессии и перенос
//! сессии в другой каталог. Вынесены из export.rs — канон размеров (uwuwu#2333).

use super::*;

impl OpencodeClient {
    /// Абсолютные токены контекста (uwuwu#3258): свежайший assistant-
    /// поворот хвоста; лимит модели не нужен — порог компакта девелопера
    /// пары задан в токенах. «Не измерить» — Ok(None).
    pub(super) async fn context_tokens_op(&self, session: &str) -> UsecaseResult<Option<u64>> {
        let (status, resp) = self
            .call(
                None,
                &format!(
                    "/session/{session}/message?limit={}&order=desc",
                    uwuwu_usecase::runtime_values::list_limit()
                ),
                reqwest::Method::GET,
                None,
            )
            .await?;
        Self::check(status, &format!("message tail {session}"))?;
        Ok(message_array(&resp).and_then(|m| newest_assistant_tokens(m)))
    }

    /// POST /session/:id/move (uwuwu#3258): перенос сессии в другой каталог
    /// — живая проба среза 0 на 2.6.7 (204, сессия в листинге нового
    /// directory). У пары — возврат девелопера в стабильный каталог проекта
    /// (uwuwu#3425). Отказ — Err, повтор следующим тиком.
    pub(super) async fn move_session_op(
        &self,
        session: &str,
        directory: &str,
    ) -> UsecaseResult<()> {
        let (status, _) = self
            .call(
                None,
                &format!("/session/{session}/move"),
                reqwest::Method::POST,
                Some(serde_json::json!({ "directory": directory })),
            )
            .await?;
        Self::check(status, &format!("move {session}"))
    }
}
