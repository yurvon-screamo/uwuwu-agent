//! Импортер GitHub-хаба в PostgreSQL (#1531 С8): одноразовая операция
//! кат-овера без фриза. Снапшот — доски и issue хаба; дельта-проход
//! (UWUWU_IMPORT_DELTA=1) добирает изменённые после снапшота строки
//! upsert'ом. Сносится отдельным follow-up PR после приёмки кат-овера.

use crate::db;
use uwuwu_usecase::{TaskBoardRepo, UsecaseResult};

pub struct ImportReport {
    pub tasks: usize,
    pub comments: usize,
    pub sessions: usize,
    pub goals: usize,
}

fn milestones_project_prefix(title: &str) -> Option<(String, String)> {
    let title = title.trim();
    let rest = title.strip_prefix('[')?;
    let (proj, name) = rest.split_once(']')?;
    let name = name.trim();
    if proj.is_empty() || name.is_empty() {
        return None;
    }
    Some((proj.to_string(), name.to_string()))
}

pub async fn import_hub(
    database_url: &str,
    hub_repo: &str,
    gh_token: &str,
    boards: &[(String, String)],
    delta: bool,
    source: &dyn TaskBoardRepo,
) -> UsecaseResult<ImportReport> {
    db::migrations::migrate(database_url).await?;
    let pool = db::open_pool(database_url)?;
    let client = pool.get().await.map_err(db::map_err)?;
    let existing: i64 = client
        .query_one("SELECT count(*) FROM tasks", &[])
        .await
        .map_err(db::map_err)?
        .get(0);
    if existing > 0 && !delta {
        return Err(uwuwu_usecase::UsecaseError::Board(format!(
            "import: tasks непуста ({existing}) — повторный импорт запрещён; дельта-проход: UWUWU_IMPORT_DELTA=1"
        )));
    }
    let hub = source;
    let mut report = ImportReport {
        tasks: 0,
        comments: 0,
        sessions: 0,
        goals: 0,
    };
    for (project, board) in boards {
        let rows = hub.read_board(board).await?;
        for task in &rows {
            // Тёзка чужого репозитория с тем же номером (#2349): глобальный
            // номер PG схлопнул бы две задачи в одну — пропускаем чужую.
            let namesakes = hub.rows_with_number(board, task.number()).await?;
            if super::import_namesake::foreign_namesake(task.title(), &namesakes, hub_repo) {
                tracing::warn!(
                    event = "hub.import.foreign_skipped",
                    project,
                    board,
                    number = task.number(),
                    title = task.title(),
                    "Импорт хаба: строка-тёзка чужого репозитория пропущена"
                );
                continue;
            }
            super::import_task::import_task(
                &pool,
                hub,
                project,
                board,
                task,
                delta,
                &mut report.tasks,
                &mut report.comments,
                &mut report.sessions,
            )
            .await?;
        }
    }
    // Цели: milestones хаба (open и closed), префикс [проект] в тайтле.
    let goals = super::import_task::fetch_milestones(hub_repo, gh_token).await?;
    if delta {
        // Дельта: цели, снятые в хабе после снапшота, удаляем из копии.
        for (project, _) in boards {
            let kept: Vec<i64> = goals
                .iter()
                .filter(|g| {
                    super::import_task::milestone_project(g).as_deref() == Some(project.as_str())
                })
                .map(|g| g.number)
                .collect();
            client
                .execute(
                    "DELETE FROM goals WHERE project = $1 AND NOT (id = ANY($2))",
                    &[project, &kept],
                )
                .await
                .map_err(db::map_err)?;
        }
    }
    for g in &goals {
        let (proj, title) = match milestones_project_prefix(&g.title) {
            Some((proj, title)) => (proj, super::import_task::pg_text(&title)),
            None => continue,
        };
        let affected = client
            .execute(
                "INSERT INTO goals (id, project, title, body, status) VALUES ($1,$2,$3,$4,$5) \
                 ON CONFLICT (id) DO UPDATE SET project=EXCLUDED.project, title=EXCLUDED.title, \
                 body=EXCLUDED.body, status=EXCLUDED.status, updated_at=now()",
                &[
                    &g.number,
                    &super::import_task::pg_text(&proj),
                    &title,
                    &super::import_task::pg_text(&g.body),
                    &if g.closed { "closed" } else { "open" },
                ],
            )
            .await
            .map_err(db::map_err)?;
        report.goals += affected as usize;
    }
    client
        .execute(
            "SELECT setval('tasks_number_seq', COALESCE((SELECT max(number) FROM tasks), 0) + 1, false)",
            &[],
        )
        .await
        .map_err(db::map_err)?;
    client
        .execute(
            "SELECT setval('goals_id_seq', COALESCE((SELECT max(id) FROM goals), 0) + 1, false)",
            &[],
        )
        .await
        .map_err(db::map_err)?;
    // Сверка счётчиков с БД (Common-3 ревью): в снапшот-режиме БД была пуста,
    // итоги обязаны совпасть точно; в дельте — не меньше отчётных.
    let db_tasks: i64 = client
        .query_one("SELECT count(*) FROM tasks", &[])
        .await
        .map_err(db::map_err)?
        .get(0);
    let db_comments: i64 = client
        .query_one("SELECT count(*) FROM task_comments", &[])
        .await
        .map_err(db::map_err)?
        .get(0);
    let db_goals: i64 = client
        .query_one("SELECT count(*) FROM goals", &[])
        .await
        .map_err(db::map_err)?
        .get(0);
    let mismatch = !delta
        && (db_tasks as usize != report.tasks
            || db_comments as usize != report.comments
            || db_goals as usize != report.goals);
    if mismatch {
        return Err(uwuwu_usecase::UsecaseError::State(format!(
            "import reconcile mismatch: db tasks={db_tasks} comments={db_comments} goals={db_goals} vs report tasks={} comments={} goals={}",
            report.tasks, report.comments, report.goals
        )));
    }
    Ok(report)
}
