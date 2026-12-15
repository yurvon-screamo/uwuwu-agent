//! Тело IssueFieldStore::store поверх PostgreSQL (#1531 ревью Common-9).

use super::{event, family_slot, not_found, PostgresBoard};
use crate::db;
use uwuwu_domain::{BranchName, PrUrl, SessionRef, Slot};
use uwuwu_usecase::UsecaseResult;

impl PostgresBoard {
    pub async fn store_impl(
        &self,
        number: u64,
        patch: &[(&str, Option<String>)],
    ) -> UsecaseResult<()> {
        let mut client = crate::db::checkout(self.pool(), "board.fields_store")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let exists = tx
            .query_opt("SELECT 1 FROM tasks WHERE number = $1", &[&(number as i64)])
            .await
            .map_err(db::map_err)?;
        if exists.is_none() {
            return Err(not_found(number));
        }
        for (name, value) in patch {
            match (*name, value) {
                ("Сессия dev", Some(v)) => {
                    set_session_tx(&tx, number, Slot::Dev, v).await?;
                }
                ("Сессия dev", None) => {
                    clear_session_tx(&tx, number, Slot::Dev).await?;
                }
                ("Сессия план-ревью" | "Сессия ревью", Some(v)) => {
                    set_session_tx(&tx, number, Slot::PlanReview, v).await?;
                }
                ("Сессия план-ревью" | "Сессия ревью", None) => {
                    clear_session_tx(&tx, number, Slot::PlanReview).await?;
                }
                ("Сессия ревью кода", Some(v)) => {
                    set_session_tx(&tx, number, Slot::ResultReview, v).await?;
                }
                ("Сессия ревью кода", None) => {
                    clear_session_tx(&tx, number, Slot::ResultReview).await?;
                }
                ("Сессия ревью тестов", Some(v)) => {
                    set_session_tx(&tx, number, Slot::TestReview, v).await?;
                }
                ("Сессия ревью тестов", None) => {
                    clear_session_tx(&tx, number, Slot::TestReview).await?;
                }
                ("Сессия тест", Some(v)) => {
                    set_session_tx(&tx, number, Slot::Test, v).await?;
                }
                ("Сессия тест", None) => {
                    clear_session_tx(&tx, number, Slot::Test).await?;
                }
                ("Branch", Some(v)) => {
                    if BranchName::parse(v).is_some() {
                        tx.execute(
                            "UPDATE tasks SET branch = $1, updated_at = now() WHERE number = $2",
                            &[&v, &(number as i64)],
                        )
                        .await
                        .map_err(db::map_err)?;
                    }
                }
                ("Branch", None) => {
                    tx.execute(
                        "UPDATE tasks SET branch = NULL, updated_at = now() WHERE number = $1",
                        &[&(number as i64)],
                    )
                    .await
                    .map_err(db::map_err)?;
                }
                ("PR", Some(v)) => {
                    if PrUrl::parse(v).is_some() {
                        tx.execute(
                            "UPDATE tasks SET pr_url = $1, updated_at = now() WHERE number = $2",
                            &[&v, &(number as i64)],
                        )
                        .await
                        .map_err(db::map_err)?;
                    }
                }
                ("PR", None) => {
                    tx.execute(
                        "UPDATE tasks SET pr_url = NULL, updated_at = now() WHERE number = $1",
                        &[&(number as i64)],
                    )
                    .await
                    .map_err(db::map_err)?;
                }
                (n, Some(v)) if n == uwuwu_usecase::F_PRIORITY => {
                    let name = uwuwu_usecase::priority_name(uwuwu_usecase::parse_priority(v));
                    tx.execute(
                        "UPDATE tasks SET priority = $1, updated_at = now() WHERE number = $2",
                        &[&name, &(number as i64)],
                    )
                    .await
                    .map_err(db::map_err)?;
                }
                (n, _) if n == uwuwu_usecase::F_PRIORITY => {
                    tx.execute(
                        "UPDATE tasks SET priority = '', updated_at = now() WHERE number = $1",
                        &[&(number as i64)],
                    )
                    .await
                    .map_err(db::map_err)?;
                }
                (n, v) if n == uwuwu_usecase::F_AUTOMERGE || n == "Autodone" => {
                    let on = v.as_deref().is_some_and(|x| x == "on" || x == "true");
                    tx.execute(
                        "UPDATE tasks SET automerge = $1, updated_at = now() WHERE number = $2",
                        &[&on, &(number as i64)],
                    )
                    .await
                    .map_err(db::map_err)?;
                }
                (n, v) if n == uwuwu_usecase::F_DIRECT => {
                    let on = v.as_deref() == Some("on");
                    tx.execute(
                        "UPDATE tasks SET direct = $1, updated_at = now() WHERE number = $2",
                        &[&on, &(number as i64)],
                    )
                    .await
                    .map_err(db::map_err)?;
                }
                (n, Some(v)) if n == uwuwu_usecase::F_DEPTH => {
                    let name = uwuwu_usecase::depth_name(uwuwu_usecase::parse_depth(v));
                    tx.execute(
                        "UPDATE tasks SET depth = $1, updated_at = now() WHERE number = $2",
                        &[&name, &(number as i64)],
                    )
                    .await
                    .map_err(db::map_err)?;
                }
                (n, Some(v)) if n == uwuwu_usecase::F_COMPLEXITY => {
                    let name = uwuwu_usecase::complexity_name(uwuwu_usecase::parse_complexity(v));
                    tx.execute(
                        "UPDATE tasks SET complexity = $1, updated_at = now() WHERE number = $2",
                        &[&name, &(number as i64)],
                    )
                    .await
                    .map_err(db::map_err)?;
                }
                _ => {}
            }
        }
        event(&tx, Some(number as i64), "edit_fields", "{}").await?;
        let analys = self.row_is_analys(&tx, number).await;
        self.commit_wake_analys(tx, analys).await?;
        Ok(())
    }
}

async fn set_session_tx(
    tx: &deadpool_postgres::Transaction<'_>,
    number: u64,
    slot: Slot,
    session: &str,
) -> UsecaseResult<()> {
    let Some(s) = SessionRef::parse(session) else {
        return Ok(());
    };
    let key = uwuwu_usecase::slot_key(family_slot(slot));
    tx.execute(
        "UPDATE task_sessions SET cleared_at = now() \
         WHERE number = $1 AND slot = $2 AND cleared_at IS NULL",
        &[&(number as i64), &key],
    )
    .await
    .map_err(db::map_err)?;
    tx.execute(
        "INSERT INTO task_sessions (number, slot, session_id) VALUES ($1, $2, $3)",
        &[&(number as i64), &key, &s.as_str().to_string()],
    )
    .await
    .map_err(db::map_err)?;
    Ok(())
}

async fn clear_session_tx(
    tx: &deadpool_postgres::Transaction<'_>,
    number: u64,
    slot: Slot,
) -> UsecaseResult<()> {
    let key = uwuwu_usecase::slot_key(family_slot(slot));
    tx.execute(
        "UPDATE task_sessions SET cleared_at = now() \
         WHERE number = $1 AND slot = $2 AND cleared_at IS NULL",
        &[&(number as i64), &key],
    )
    .await
    .map_err(db::map_err)?;
    Ok(())
}
