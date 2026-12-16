//! Записывающие методы TaskBoardRepo поверх PostgreSQL (#1531), часть 2:
//! создание и правки тела; трейтовый метод делегирует сюда.

use super::{event, ms_of, not_found, PostgresBoard};
use crate::db;
use std::collections::BTreeMap;
use uwuwu_domain::{BranchName, PrUrl};
use uwuwu_usecase::{BodyEdit, BodyEdits, TaskBoardRepo, UsecaseError, UsecaseResult};

impl PostgresBoard {
    pub(crate) async fn w_create_issue(
        &self,
        board: &str,
        project: &str,
        title: &str,
        body: &str,
        kind_name: Option<&str>,
    ) -> UsecaseResult<u64> {
        let project_name = if !project.is_empty() {
            project.to_string()
        } else {
            self.project_of(board).unwrap_or_else(|| board.to_string())
        };
        let mut client = crate::db::checkout(&self.pool, "board.repo_write2")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let dup = tx
        .query_opt(
            "SELECT number FROM tasks WHERE project = $1 AND title = $2 AND status <> 'Deleted'",
            &[&project_name, &title],
        )
        .await
        .map_err(db::map_err)?;
        if let Some(d) = dup {
            return Err(UsecaseError::Board(format!(
                "postgres board: title «{title}» already taken by #{} — duplicates forbidden",
                d.get::<_, i64>("number")
            )));
        }
        let row = tx
            .query_one("SELECT nextval('tasks_number_seq') AS n", &[])
            .await
            .map_err(db::map_err)?;
        let number: i64 = row.get("n");
        let kind = kind_name
            .and_then(uwuwu_usecase::parse_task_type)
            .map(|k| uwuwu_usecase::task_type_name(k).to_string());
        let (statement, result) = uwuwu_domain::split_body(body);
        tx.execute(
            "INSERT INTO tasks (number, project, title, status, kind, statement, result) \
         VALUES ($1, $2, $3, 'Analys', $4, $5, $6)",
            &[&number, &project_name, &title, &kind, &statement, &result],
        )
        .await
        .map_err(db::map_err)?;
        tx.execute(
            "INSERT INTO task_body_revisions (number, editor, content) VALUES ($1, '', $2)",
            &[&number, &body],
        )
        .await
        .map_err(db::map_err)?;
        event(&tx, Some(number), "create", "{}").await?;
        // INSERT выше всегда ставит 'Analys' — рождение строки в стадии
        // аналитики будит сайдкары сразу (#2609).
        self.commit_wake_analys(tx, true).await?;
        Ok(number as u64)
    }

    pub(crate) async fn w_set_issue_type(&self, number: u64, kind_name: &str) -> UsecaseResult<()> {
        let kind = uwuwu_usecase::parse_task_type(kind_name).ok_or_else(|| {
            UsecaseError::Board(format!("postgres board: тип «{kind_name}» вне словаря"))
        })?;
        let name = uwuwu_usecase::task_type_name(kind);
        self.update_col(number, "kind", Some(name), "edit_fields")
            .await
    }

    pub(crate) async fn w_rename_issue(&self, number: u64, title: &str) -> UsecaseResult<()> {
        self.update_col(number, "title", Some(title), "edit_fields")
            .await
    }

    pub(crate) async fn w_patch_cells(
        &self,
        number: u64,
        mutate: uwuwu_usecase::FmMutator,
    ) -> UsecaseResult<()> {
        let mut map: std::collections::BTreeMap<String, String> = Default::default();
        if let Some(b) = self
            .issue_fields(number)
            .await?
            .branch()
            .map(|b| b.as_str().to_string())
        {
            map.insert("branch".into(), b);
        }
        mutate(&mut map);
        if let Some(v) = map.get("branch") {
            if let Some(b) = BranchName::parse(v) {
                self.set_branch("", number, &b).await?;
            }
        }
        if let Some(v) = map.get("pr") {
            if let Some(p) = PrUrl::parse(v) {
                self.set_pr("", number, &p).await?;
            }
        }
        Ok(())
    }

    pub(crate) async fn w_close_issue_ext(
        &self,
        number: u64,
        not_planned: bool,
    ) -> UsecaseResult<()> {
        let mut client = crate::db::checkout(&self.pool, "board.repo_write2")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let n = tx
            .execute(
                "UPDATE tasks SET status = 'Done', closed_at = COALESCE(closed_at, now()), \
             updated_at = now() WHERE number = $1",
                &[&(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        if n == 0 {
            return Err(not_found(number));
        }
        // Флаг отклонения — в журнале (#2497): закрытие не по
        // результату обязано быть видно, а не немым событием.
        event(
            &tx,
            Some(number as i64),
            "close",
            &format!("{{\"not_planned\":{not_planned}}}"),
        )
        .await?;
        self.commit_wake(tx).await?;
        Ok(())
    }

    pub(crate) async fn w_archive_row(&self, _board: &str, _number: u64) -> UsecaseResult<()> {
        // холодный ящик убран с носителем (#1531): история строке не мешает
        Ok(())
    }

    pub(crate) async fn w_issues_with_title(&self, title: &str) -> UsecaseResult<Vec<u64>> {
        let client = crate::db::checkout(&self.pool, "board.repo_write2")
            .await
            .map_err(db::map_err)?;
        let rows = client
            .query(
                "SELECT number FROM tasks WHERE title = $1 ORDER BY number",
                &[&title],
            )
            .await
            .map_err(db::map_err)?;
        Ok(rows
            .iter()
            .map(|r| r.get::<_, i64>("number") as u64)
            .collect())
    }

    pub(crate) async fn w_replace_body(&self, number: u64, body_md: &str) -> UsecaseResult<()> {
        let mut client = crate::db::checkout(&self.pool, "board.repo_write2")
            .await
            .map_err(db::map_err)?;
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        let (statement, result) = uwuwu_domain::split_body(body_md);
        let n = tx
            .execute(
                "UPDATE tasks SET statement = $1, result = $2, updated_at = now() WHERE number = $3",
                &[&statement, &result, &(number as i64)],
            )
            .await
            .map_err(db::map_err)?;
        if n == 0 {
            return Err(not_found(number));
        }
        tx.execute(
            "INSERT INTO task_body_revisions (number, editor, content) VALUES ($1, '', $2)",
            &[&(number as i64), &body_md],
        )
        .await
        .map_err(db::map_err)?;
        event(&tx, Some(number as i64), "body_replace", "{}").await?;
        let analys = self.row_is_analys(&tx, number).await;
        self.commit_wake_analys(tx, analys).await?;
        Ok(())
    }

    pub(crate) async fn w_body_edits(
        &self,
        number: u64,
        after_ms: u64,
        limit: usize,
    ) -> UsecaseResult<BodyEdits> {
        let client = crate::db::checkout(&self.pool, "board.repo_write2")
            .await
            .map_err(db::map_err)?;
        let rows = client
        .query(
            "SELECT (extract(epoch from created_at)*1000)::bigint AS created_at, editor, content FROM task_body_revisions \
             WHERE number = $1 ORDER BY id DESC",
            &[&(number as i64)],
        )
        .await
        .map_err(db::map_err)?;
        let all: Vec<BodyEdit> = rows
            .iter()
            .map(|r| BodyEdit {
                edited_ms: ms_of(r, "created_at"),
                editor: r.get("editor"),
                after_body: r.get("content"),
            })
            .collect();
        let mut filtered: Vec<BodyEdit> = Vec::new();
        let mut predecessor: Option<BodyEdit> = None;
        for edit in all {
            if edit.edited_ms > after_ms {
                filtered.push(edit);
            } else {
                predecessor = Some(edit);
                break;
            }
        }
        let total = filtered.len();
        let shown = total.min(limit);
        let predecessor = filtered.get(shown).cloned().or(predecessor);
        Ok(BodyEdits {
            total,
            edits: filtered[..shown].to_vec(),
            predecessor,
        })
    }

    /// Самая ранняя ревизия тела по номерам (#2637): DISTINCT ON
    /// (number) с ORDER BY number, id ASC — индекс (number, id DESC)
    /// даёт группировку по номеру, внутри группы сортировка по id
    /// ASC берёт старейшую выдачу истории; колонка content не читается.
    pub(crate) async fn w_body_first_edits(
        &self,
        _board: &str,
        numbers: &[u64],
    ) -> UsecaseResult<BTreeMap<u64, u64>> {
        if numbers.is_empty() {
            return Ok(BTreeMap::new());
        }
        let client = crate::db::checkout(&self.pool, "board.repo_write2")
            .await
            .map_err(db::map_err)?;
        let nums: Vec<i64> = numbers.iter().map(|n| *n as i64).collect();
        let rows = client
            .query(
                "SELECT DISTINCT ON (number) number, \
                 (extract(epoch from created_at)*1000)::bigint AS created_at \
                 FROM task_body_revisions WHERE number = ANY($1) \
                 ORDER BY number, id ASC",
                &[&nums],
            )
            .await
            .map_err(db::map_err)?;
        Ok(rows
            .iter()
            .map(|r| (r.get::<_, i64>("number") as u64, ms_of(r, "created_at")))
            .collect())
    }
}
