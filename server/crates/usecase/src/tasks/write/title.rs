use super::*;

impl TaskWriteUseCase {
    pub(super) async fn edit_title_phase(
        &self,
        number: u64,
        patch: &TaskPatch,
        rows: &[Task],
    ) -> UsecaseResult<Option<String>> {
        let mut want_title: Option<String> = None;
        if let Some(title) = &patch.title {
            if rows
                .iter()
                .any(|t| t.number() != number && t.title() == title)
            {
                return Err(UsecaseError::Board(format!(
                    "title «{title}» is already taken by another row"
                )));
            }
            // холодный ящик (#1293, Low дельта-раунда 2): rename-гард
            // сверяется и с закрытыми вне снапшота строками — инвариант
            // «тайтл уникален» единый с create (issues_with_title, REST);
            // сбой поиска — fail-open (первичный снапшот-гард отработал)
            let cold = match self.board.issues_with_title(title).await {
                Ok(found) => found,
                Err(e) => {
                    tracing::warn!(
                        event = "dup_check.search_failed",
                        title = %title,
                        error = %e,
                        "the REST title search is unavailable during rename — the cold guard is skipped"
                    );
                    Vec::new()
                }
            };
            if let Some(other) = cold.iter().find(|n| **n != number) {
                return Err(UsecaseError::Board(format!(
                    "title «{title}» is already taken by issue #{other} — duplicates forbidden (the row is outside the snapshot: cold box)"
                )));
            }
            self.board.rename_issue(number, title).await?;
            want_title = Some(title.clone());
        }
        Ok(want_title)
    }
}
