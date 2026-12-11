//! Импортер GitHub-хаба в PostgreSQL (#1531 С8): одноразовая операция
//! кат-овера без фриза. Снапшот — доски и issue хаба; дельта-проход
//! (UWUWU_IMPORT_DELTA=1) добирает изменённые после снапшота строки
//! upsert'ом. Сносится отдельным follow-up PR после приёмки кат-овера.

use crate::db;
use serde_json::Value;
use uwuwu_domain::Task;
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
            import_task(&pool, hub, project, board, task, &mut report).await?;
        }
    }
    // Цели: milestones хаба (open и closed), префикс [проект] в тайтле.
    let goals = fetch_milestones(hub_repo, gh_token).await?;
    for g in &goals {
        let (proj, title) = match milestones_project_prefix(&g.title) {
            Some(v) => v,
            None => continue,
        };
        client
            .execute(
                "INSERT INTO goals (id, project, title, body, status) VALUES ($1,$2,$3,$4,$5) \
                 ON CONFLICT (id) DO UPDATE SET project=EXCLUDED.project, title=EXCLUDED.title, \
                 body=EXCLUDED.body, status=EXCLUDED.status, updated_at=now()",
                &[
                    &g.number,
                    &proj,
                    &title,
                    &g.body,
                    &if g.closed { "closed" } else { "open" },
                ],
            )
            .await
            .map_err(db::map_err)?;
        report.goals += 1;
    }
    client
        .execute(
            "SELECT setval('tasks_number_seq', COALESCE((SELECT max(number) FROM tasks), 0) + 1, false)",
            &[],
        )
        .await
        .map_err(db::map_err)?;
    Ok(report)
}

struct Milestone {
    number: i64,
    title: String,
    body: String,
    closed: bool,
}

async fn fetch_milestones(repo: &str, token: &str) -> UsecaseResult<Vec<Milestone>> {
    let client = reqwest::Client::new();
    let mut out = Vec::new();
    for state in ["open", "closed"] {
        let url =
            format!("https://api.github.com/repos/{repo}/milestones?state={state}&per_page=100");
        let resp = client
            .get(&url)
            .header("Authorization", format!("Bearer {token}"))
            .header("User-Agent", "uwuwu-import")
            .send()
            .await
            .map_err(|e| uwuwu_usecase::UsecaseError::State(format!("milestones: {e}")))?;
        if !resp.status().is_success() {
            return Err(uwuwu_usecase::UsecaseError::State(format!(
                "milestones HTTP {}",
                resp.status()
            )));
        }
        let items: Vec<Value> = resp
            .json()
            .await
            .map_err(|e| uwuwu_usecase::UsecaseError::State(format!("milestones json: {e}")))?;
        for m in &items {
            out.push(Milestone {
                number: m["number"].as_i64().unwrap_or_default(),
                title: m["title"].as_str().unwrap_or_default().to_string(),
                body: m["body"].as_str().unwrap_or_default().to_string(),
                closed: state == "closed",
            });
        }
    }
    Ok(out)
}

async fn import_task(
    pool: &deadpool_postgres::Pool,
    hub: &dyn TaskBoardRepo,
    project: &str,
    board: &str,
    task: &Task,
    report: &mut ImportReport,
) -> UsecaseResult<()> {
    let number = task.number();
    let view = hub.read_issue(board, number).await?;
    let fields = hub.issue_fields(number).await.unwrap_or_default();
    let kind = task
        .kind()
        .map(|k| uwuwu_usecase::task_type_name(k).to_string());
    let closed_at = task.closed_at();
    let mut client = pool.get().await.map_err(db::map_err)?;
    let tx = client.transaction().await.map_err(db::map_err)?;
    db::set_local_timeouts(&tx).await?;
    tx.execute(
        "INSERT INTO tasks (number, project, title, status, kind, priority, complexity, \
         automerge, direct, depth, branch, pr_url, closed_at, body) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,\
         CASE WHEN $13::bigint IS NULL THEN NULL ELSE to_timestamp($13::double precision/1000.0) END, $14) \
         ON CONFLICT (number) DO UPDATE SET project=EXCLUDED.project, title=EXCLUDED.title, \
         status=EXCLUDED.status, kind=EXCLUDED.kind, priority=EXCLUDED.priority, \
         complexity=EXCLUDED.complexity, automerge=EXCLUDED.automerge, direct=EXCLUDED.direct, \
         depth=EXCLUDED.depth, branch=EXCLUDED.branch, pr_url=EXCLUDED.pr_url, \
         closed_at=EXCLUDED.closed_at, body=EXCLUDED.body, updated_at=now()",
        &[
            &(number as i64),
            &project,
            &task.title().to_string(),
            &uwuwu_usecase::status_name(task.status()).to_string(),
            &kind,
            &uwuwu_usecase::priority_name(task.priority()).to_string(),
            &uwuwu_usecase::complexity_name(task.complexity()).to_string(),
            &task.automerge(),
            &task.direct(),
            &uwuwu_usecase::depth_name(task.depth()).to_string(),
            &fields.branch().map(|b| b.as_str().to_string()),
            &fields.pr().map(|p| p.as_str().to_string()),
            &closed_at.map(|c| c as i64),
            &view.body,
        ],
    )
    .await
    .map_err(db::map_err)?;
    tx.execute(
        "INSERT INTO task_body_revisions (number, editor, content) SELECT $1, 'import', $2 \
         WHERE NOT EXISTS (SELECT 1 FROM task_body_revisions WHERE number = $1 AND editor = 'import')",
        &[&(number as i64), &view.body],
    )
    .await
    .map_err(db::map_err)?;
    for slot in uwuwu_domain::Slot::ALL {
        if let Some(s) = fields.session(slot) {
            let key = uwuwu_usecase::slot_key(slot);
            // дев-семья делит ячейку dev (#1237): Design не дублируем
            if slot == uwuwu_domain::Slot::Design {
                continue;
            }
            tx.execute(
                "INSERT INTO task_sessions (number, slot, session_id) \
                 SELECT $1,$2,$3 WHERE NOT EXISTS \
                 (SELECT 1 FROM task_sessions WHERE number=$1 AND slot=$2 AND session_id=$3 AND cleared_at IS NULL)",
                &[&(number as i64), &key, &s.as_str().to_string()],
            )
            .await
            .map_err(db::map_err)?;
            report.sessions += 1;
        }
    }
    for c in &view.comments {
        let node = if c.id.is_empty() {
            format!("import-{}-{}", number, report.comments)
        } else {
            c.id.clone()
        };
        tx.execute(
            "INSERT INTO task_comments (node_id, number, actor_kind, body, created_at) \
             VALUES ($1,$2,'unknown',$3, to_timestamp($4::double precision/1000.0)) \
             ON CONFLICT (node_id) DO NOTHING",
            &[&node, &(number as i64), &c.body, &(c.created_ms as i64)],
        )
        .await
        .map_err(db::map_err)?;
        report.comments += 1;
    }
    super::event(&tx, Some(number as i64), "import", "{}").await?;
    tx.commit().await.map_err(db::map_err)?;
    report.tasks += 1;
    Ok(())
}
