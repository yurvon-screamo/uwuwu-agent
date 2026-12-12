//! Импорт одной задачи хаба в PostgreSQL (#1531 С8): строка, ревизия,
//! сессии, комментарии — одной транзакцией.

use crate::db;
use serde_json::Value;
use uwuwu_domain::Task;
use uwuwu_usecase::{TaskBoardRepo, UsecaseResult};

/// Санитизация текста под PostgreSQL: NUL-байт в живых данных хаба
/// (доска origa, дефект тестера раунда fail-цикла) валит вставку целиком.
/// Режем NUL из всех свободных текстовых параметров импорта (проза, ветка,
/// PR-URL, id сессий, проект цели); enum-имена NUL нести не могут по построению.
pub fn pg_text(s: &str) -> String {
    s.chars().filter(|c| *c != '\0').collect()
}

pub struct Milestone {
    pub number: i64,
    pub title: String,
    pub body: String,
    pub closed: bool,
}

pub async fn fetch_milestones(repo: &str, token: &str) -> UsecaseResult<Vec<Milestone>> {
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

#[allow(clippy::too_many_arguments)]
pub async fn import_task(
    pool: &deadpool_postgres::Pool,
    hub: &dyn TaskBoardRepo,
    project: &str,
    board: &str,
    task: &Task,
    delta: bool,
    report_tasks: &mut usize,
    report_comments: &mut usize,
    report_sessions: &mut usize,
) -> UsecaseResult<()> {
    let number = task.number();
    let view = hub.read_issue(board, number).await?;
    let fields = hub.issue_fields(number).await?;
    let kind = task
        .kind()
        .map(|k| uwuwu_usecase::task_type_name(k).to_string());
    let closed_at = task
        .closed_at()
        .and_then(|ms| chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms as i64));
    let mut client = pool.get().await.map_err(db::map_err)?;
    let tx = client.transaction().await.map_err(db::map_err)?;
    db::set_local_timeouts(&tx).await?;
    tx.execute(
        "INSERT INTO tasks (number, project, title, status, kind, priority, complexity, \
         automerge, direct, depth, branch, pr_url, closed_at, body) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,\
         $13::timestamptz, $14) \
         ON CONFLICT (number) DO UPDATE SET project=EXCLUDED.project, title=EXCLUDED.title, \
         status=EXCLUDED.status, kind=EXCLUDED.kind, priority=EXCLUDED.priority, \
         complexity=EXCLUDED.complexity, automerge=EXCLUDED.automerge, direct=EXCLUDED.direct, \
         depth=EXCLUDED.depth, branch=EXCLUDED.branch, pr_url=EXCLUDED.pr_url, \
         closed_at=EXCLUDED.closed_at, body=EXCLUDED.body, updated_at=now()",
        &[
            &(number as i64),
            &project,
            &pg_text(task.title()),
            &uwuwu_usecase::status_name(task.status()).to_string(),
            &kind,
            &uwuwu_usecase::priority_name(task.priority()).to_string(),
            &uwuwu_usecase::complexity_name(task.complexity()).to_string(),
            &task.automerge(),
            &task.direct(),
            &uwuwu_usecase::depth_name(task.depth()).to_string(),
            &fields.branch().map(|b| pg_text(b.as_str())),
            &fields.pr().map(|p| pg_text(p.as_str())),
            &closed_at,
            &pg_text(&view.body),
        ],
    )
    .await
    .map_err(db::map_err)?;
    tx.execute(
        "INSERT INTO task_body_revisions (number, editor, content) SELECT $1, 'import', $2 \
         WHERE NOT EXISTS (SELECT 1 FROM task_body_revisions WHERE number = $1 AND editor = 'import')",
        &[&(number as i64), &pg_text(&view.body)],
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
            let affected = tx
                .execute(
                    "INSERT INTO task_sessions (number, slot, session_id) \
                     SELECT $1,$2,$3 WHERE NOT EXISTS \
                     (SELECT 1 FROM task_sessions WHERE number=$1 AND slot=$2 AND session_id=$3 AND cleared_at IS NULL)",
                    &[&(number as i64), &key, &pg_text(s.as_str())],
                )
                .await
                .map_err(db::map_err)?;
            *report_sessions += affected as usize;
        }
    }
    if delta {
        // Дельта: сессии, снятые в хабе после снапшота, гасим в копии.
        let keys: Vec<String> = uwuwu_domain::Slot::ALL
            .into_iter()
            .filter(|slot| *slot != uwuwu_domain::Slot::Design)
            .filter_map(|slot| {
                fields
                    .session(slot)
                    .map(|s| format!("{}={}", uwuwu_usecase::slot_key(slot), pg_text(s.as_str())))
            })
            .collect();
        tx.execute(
            "UPDATE task_sessions SET cleared_at = now() WHERE number = $1 AND cleared_at IS NULL \
             AND NOT ((slot || '=' || session_id) = ANY($2))",
            &[&(number as i64), &keys],
        )
        .await
        .map_err(db::map_err)?;
    }
    for c in &view.comments {
        let node = if c.id.is_empty() {
            format!("import-{}-{}", number, (*report_comments))
        } else {
            c.id.clone()
        };
        let affected = tx
            .execute(
                "INSERT INTO task_comments (node_id, number, actor_kind, body, created_at) \
                 VALUES ($1,$2,'unknown',$3, to_timestamp($4::double precision/1000.0)) \
                 ON CONFLICT (node_id) DO NOTHING",
                &[
                    &pg_text(&node),
                    &(number as i64),
                    &pg_text(&c.body),
                    &(c.created_ms as f64),
                ],
            )
            .await
            .map_err(db::map_err)?;
        *report_comments += affected as usize;
    }
    super::event(&tx, Some(number as i64), "import", "{}").await?;
    tx.commit().await.map_err(db::map_err)?;
    *report_tasks += 1;
    Ok(())
}

/// Проект milestone по префиксу `[проект]` в тайтле (дельта-удаление целей).
pub fn milestone_project(g: &Milestone) -> Option<String> {
    let rest = g.title.trim().strip_prefix('[')?;
    let (proj, name) = rest.split_once(']')?;
    if proj.is_empty() || name.trim().is_empty() {
        return None;
    }
    Some(proj.to_string())
}
