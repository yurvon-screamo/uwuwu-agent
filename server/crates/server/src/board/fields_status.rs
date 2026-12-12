//! BoardStatusRepo поверх PostgreSQL (#1531): каталог — канон кода.

use super::PostgresBoard;
use crate::db;
use async_trait::async_trait;
use uwuwu_usecase::{UsecaseError, UsecaseResult};

#[async_trait]
impl uwuwu_usecase::BoardStatusRepo for PostgresBoard {
    async fn fresh_field(&self, _board: &str) -> UsecaseResult<uwuwu_usecase::StatusFieldImage> {
        const CANON: &[uwuwu_domain::Status] = &[
            uwuwu_domain::Status::Draft,
            uwuwu_domain::Status::Analys,
            uwuwu_domain::Status::ReviewAnalys,
            uwuwu_domain::Status::Todo,
            uwuwu_domain::Status::Design,
            uwuwu_domain::Status::ReviewPlan,
            uwuwu_domain::Status::InProgress,
            uwuwu_domain::Status::ReviewResult,
            uwuwu_domain::Status::Testing,
            uwuwu_domain::Status::ReviewTesting,
            uwuwu_domain::Status::UserReview,
            uwuwu_domain::Status::Done,
            uwuwu_domain::Status::NeedsAttention,
            uwuwu_domain::Status::Wait,
            uwuwu_domain::Status::Deleted,
        ];
        Ok(uwuwu_usecase::StatusFieldImage {
            field_node_id: "postgres-status-canon".into(),
            options: CANON
                .iter()
                .map(|s| {
                    let name = uwuwu_usecase::status_name(*s);
                    uwuwu_usecase::StatusOption {
                        id: format!("pgstat-{}", name.to_lowercase().replace(' ', "-")),
                        name: name.to_string(),
                        color: None,
                        description: None,
                    }
                })
                .collect(),
        })
    }

    async fn fresh_distribution(
        &self,
        board: &str,
    ) -> UsecaseResult<std::collections::HashMap<u64, Option<String>>> {
        let client = self.pool().get().await.map_err(db::map_err)?;
        let project = self.project_of(board);
        let rows = match &project {
            Some(p) => client
                .query("SELECT number, status FROM tasks WHERE project = $1", &[p])
                .await
                .map_err(db::map_err)?,
            None => client
                .query("SELECT number, status FROM tasks", &[])
                .await
                .map_err(db::map_err)?,
        };
        let mut out = std::collections::HashMap::new();
        for r in &rows {
            let raw: String = r.get("status");
            out.insert(
                r.get::<_, i64>("number") as u64,
                if raw.is_empty() { None } else { Some(raw) },
            );
        }
        Ok(out)
    }

    async fn rename(
        &self,
        _image: &uwuwu_usecase::StatusFieldImage,
        _option_id: &str,
        _new_name: &str,
    ) -> UsecaseResult<Vec<uwuwu_usecase::StatusOption>> {
        Err(UsecaseError::Board(
            "postgres board: статус — канон кода (#1531), rename на носителе не поддерживается"
                .into(),
        ))
    }

    async fn verify_catalog(&self, board: &str) -> UsecaseResult<Vec<(String, String)>> {
        let image = self.fresh_field(board).await?;
        Ok(image.options.into_iter().map(|o| (o.id, o.name)).collect())
    }

    fn invalidate_meta(&self, _board: &str) {}
}
