//! Worker-thread PG-бэкенда состояния (#2347 С4): собственный runtime,
//! пул и SQL server_state. Синхронный фасад — в state_pg.rs.

use super::state_pg::{PgSnapshot, RowKey, Upsert};
use std::sync::mpsc;

const ADVISORY_KEY: i64 = 1_397_969_748;

pub(crate) struct BootOut {
    pub snapshot: PgSnapshot,
    pub own_ids: Vec<String>,
    pub migrated: bool,
}

pub(crate) enum Job {
    Boot {
        seed: Option<PgSnapshot>,
        own_since_ms: i64,
        reply: mpsc::Sender<Result<BootOut, String>>,
    },
    Save {
        upserts: Vec<Upsert>,
        deletes: Vec<RowKey>,
        reply: mpsc::Sender<Result<(), String>>,
    },
}

/// Поток воркера: jobs до закрытия канала; падение пула/миграций —
/// громкий error в журнал и тихий выход (фасад получит gone-канал).
pub(crate) fn spawn(database_url: String) -> mpsc::Sender<Job> {
    let (tx, rx) = mpsc::channel::<Job>();
    std::thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(r) => r,
            Err(e) => {
                tracing::error!(event = "state_pg.runtime_failed", error = %e, "state pg runtime не создан");
                return;
            }
        };
        runtime.block_on(async move {
            let pool = match crate::db::open_pool(&database_url) {
                Ok(p) => p,
                Err(e) => {
                    tracing::error!(event = "state_pg.pool_failed", error = %e, "state pg пул не открыт");
                    return;
                }
            };
            if let Err(e) = crate::db::migrations::migrate(&database_url).await {
                tracing::error!(event = "state_pg.migrate_failed", error = %e, "state pg миграции не применены");
                return;
            }
            while let Ok(job) = rx.recv() {
                match job {
                    Job::Boot {
                        seed,
                        own_since_ms,
                        reply,
                    } => {
                        let _ = reply.send(boot(&pool, seed, own_since_ms).await);
                    }
                    Job::Save {
                        upserts,
                        deletes,
                        reply,
                    } => {
                        let _ = reply.send(apply_save(&pool, upserts, deletes).await);
                    }
                }
            }
        });
    });
    tx
}

async fn boot(
    pool: &deadpool_postgres::Pool,
    seed: Option<PgSnapshot>,
    own_since_ms: i64,
) -> Result<BootOut, String> {
    let mut client = crate::db::checkout(pool, "state_pg_worker")
        .await
        .map_err(|e| e.to_string())?;
    client
        .query_one("SELECT pg_advisory_lock($1)", &[&ADVISORY_KEY])
        .await
        .map_err(|e| e.to_string())?;
    let result = boot_locked(&mut client, seed, own_since_ms).await;
    let _ = client
        .query_one("SELECT pg_advisory_unlock($1)", &[&ADVISORY_KEY])
        .await;
    result
}

async fn boot_locked(
    client: &mut deadpool_postgres::Client,
    seed: Option<PgSnapshot>,
    own_since_ms: i64,
) -> Result<BootOut, String> {
    let count: i64 = client
        .query_one("SELECT count(*) FROM server_state", &[])
        .await
        .map_err(|e| e.to_string())?
        .get(0);
    let mut migrated = false;
    if count == 0 {
        if let Some(seed) = &seed {
            let tx = client.transaction().await.map_err(|e| e.to_string())?;
            for (section, rows) in seed {
                for (key, json) in rows {
                    tx.execute(
                        "INSERT INTO server_state (section, key, value) VALUES ($1,$2,$3::text::jsonb) \
                         ON CONFLICT (section, key) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
                        &[section, key, json],
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                }
            }
            tx.commit().await.map_err(|e| e.to_string())?;
            migrated = true;
        }
    }
    let rows = client
        .query("SELECT section, key, value::text FROM server_state", &[])
        .await
        .map_err(|e| e.to_string())?;
    let mut snapshot: PgSnapshot = Vec::new();
    for row in rows {
        let section: String = row.get(0);
        let key: String = row.get(1);
        let json: String = row.get(2);
        match snapshot.iter_mut().find(|(s, _)| *s == section) {
            Some((_, ks)) => ks.push((key, json)),
            None => snapshot.push((section, vec![(key, json)])),
        }
    }
    // #2605: реестр своих постов восстанавливается по конвейерным
    // kind целиком — комментарии несут разрешённую роль, а не только
    // легаси-«agent»; owner и внешние oauth сюда не входят (их
    // посты обязаны будить конвейер, а не глушиться как своё эхо).
    // #2733: вторая ветка — релейные посты ответа владельца (kind
    // `owner` со штампом `owner_answer`): метка «своих» переживает
    // рестарт serve. Скобки вокруг OR обязательны — окно retention
    // общее на обе ветки. UI-комментарии владельца без штампа сюда
    // не входят и будят конвейер по правилу #2605.
    let own_sql = format!(
        "SELECT node_id FROM task_comments WHERE (actor_kind IN \
         ('agent', 'tick', 'system', 'developer', 'design', 'plan-reviewer', \
          'code-quality-reviewer', 'tester', 'test-reviewer', 'dreamer', \
          'analyst', 'analyst-reviewer') \
         OR (actor_kind = 'owner' AND actor_ref = '{}')) \
         AND created_at >= to_timestamp($1::double precision / 1000.0)",
        uwuwu_usecase::OWNER_ANSWER_RELAY_REF
    );
    let own_rows = client
        .query(own_sql.as_str(), &[&(own_since_ms as f64)])
        .await
        .map_err(|e| e.to_string())?;
    let own_ids = own_rows.iter().map(|r| r.get::<_, String>(0)).collect();
    Ok(BootOut {
        snapshot,
        own_ids,
        migrated,
    })
}

async fn apply_save(
    pool: &deadpool_postgres::Pool,
    upserts: Vec<Upsert>,
    deletes: Vec<RowKey>,
) -> Result<(), String> {
    let mut client = crate::db::checkout(pool, "state_pg_worker")
        .await
        .map_err(|e| e.to_string())?;
    let tx = client.transaction().await.map_err(|e| e.to_string())?;
    for (section, key) in &deletes {
        tx.execute(
            "DELETE FROM server_state WHERE section = $1 AND key = $2",
            &[section, key],
        )
        .await
        .map_err(|e| e.to_string())?;
    }
    for (section, key, value) in &upserts {
        let text = value.to_string();
        tx.execute(
            "INSERT INTO server_state (section, key, value) VALUES ($1,$2,$3::text::jsonb) \
             ON CONFLICT (section, key) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
            &[section, key, &text],
        )
        .await
        .map_err(|e| e.to_string())?;
    }
    tx.commit().await.map_err(|e| e.to_string())
}
