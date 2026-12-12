//! PG-бэкенд состояния сервера (#2347 С4): синхронный фасад поверх
//! worker-thread (state_pg_worker) — порты TickStateStore синхронны.
//! Секции — строки server_state; запись — дифф против последнего персиста.

use super::state::{parse_state_file, StateBackend, StateFile, StateStore};
use super::state_pg_worker::{spawn, BootOut, Job};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use uwuwu_usecase::{Clock, UsecaseError, UsecaseResult};

/// Снимок секций: (section, [(key, json)]).
pub(crate) type PgSnapshot = Vec<(String, Vec<(String, String)>)>;
pub(crate) type RowKey = (String, String);
pub(crate) type Upsert = (String, String, serde_json::Value);
type DiffOps = (Vec<Upsert>, Vec<RowKey>);

pub(crate) struct PgHandle {
    tx: mpsc::Sender<Job>,
}

impl PgHandle {
    fn boot(&self, seed: Option<PgSnapshot>, since_ms: i64) -> Result<BootOut, String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(Job::Boot {
                seed,
                own_since_ms: since_ms,
                reply,
            })
            .map_err(|e| format!("state pg worker gone: {e}"))?;
        rx.recv()
            .map_err(|e| format!("state pg worker gone: {e}"))?
    }

    fn save(&self, upserts: Vec<Upsert>, deletes: Vec<RowKey>) -> Result<(), String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(Job::Save {
                upserts,
                deletes,
                reply,
            })
            .map_err(|e| format!("state pg worker gone: {e}"))?;
        rx.recv()
            .map_err(|e| format!("state pg worker gone: {e}"))?
    }
}

/// Дифф снимков по равенству значений (Value-равенство: порядок ключей
/// jsonb не важен). Upsert несёт распарсенный Value для параметра пула.
fn diff_ops(prev: &PgSnapshot, curr: &PgSnapshot) -> DiffOps {
    use std::collections::HashMap;
    fn index(snap: &PgSnapshot) -> HashMap<RowKey, String> {
        let mut m = HashMap::new();
        for (section, rows) in snap {
            for (key, json) in rows {
                m.insert((section.clone(), key.clone()), json.clone());
            }
        }
        m
    }
    fn same(a: &str, b: &str) -> bool {
        a == b
            || match (
                serde_json::from_str::<serde_json::Value>(a),
                serde_json::from_str::<serde_json::Value>(b),
            ) {
                (Ok(x), Ok(y)) => x == y,
                _ => false,
            }
    }
    let prev_map = index(prev);
    let curr_map = index(curr);
    let mut upserts = Vec::new();
    for ((section, key), json) in &curr_map {
        let changed = match prev_map.get(&(section.clone(), key.clone())) {
            Some(old) => !same(old, json),
            None => true,
        };
        if changed {
            let value: serde_json::Value =
                serde_json::from_str(json).unwrap_or(serde_json::Value::String(json.clone()));
            upserts.push((section.clone(), key.clone(), value));
        }
    }
    let deletes: Vec<RowKey> = prev_map
        .keys()
        .filter(|k| !curr_map.contains_key(*k))
        .cloned()
        .collect();
    (upserts, deletes)
}

/// Архив файла после успешной boot-миграции: state.json.migrated-<unix>
/// рядом. state.json далее не пишется — PG авторитетна.
fn archive_state_file(path: &std::path::Path, now_ms: u64) {
    let base = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("state.json")
        .to_string();
    let target = path.with_file_name(format!("{base}.migrated-{}", now_ms / 1000));
    if let Err(e) = std::fs::rename(path, &target) {
        tracing::warn!(
            event = "state.migrated_archive_failed",
            error = %e,
            path = %path.display(),
            "state.json не архивирован после миграции (PG авторитетна, файл будет игнорироваться)"
        );
    } else {
        tracing::info!(
            event = "state.migrated",
            path = %path.display(),
            "state.json мигрирован в server_state и архивирован рядом"
        );
    }
}

impl StateStore {
    /// PG-стор (#2347): boot под advisory lock — пустая server_state и
    /// живой state.json переносят секции один раз; битый файл идёт
    /// прежним громким путём через parse_state_file.
    pub(crate) fn load_pg(
        database_url: &str,
        path: PathBuf,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, String> {
        let file_state = parse_state_file(&path, clock.as_ref());
        if let Some(fs) = &file_state {
            if fs.own_comments_len() > 0 {
                tracing::warn!(
                    event = "state.own_comments_dropped",
                    count = fs.own_comments_len(),
                    "own_comments из state.json не мигрирует: реестр наполняется из task_comments по actor_kind"
                );
            }
        }
        let seed = match &file_state {
            Some(s) => Some(s.sections_snapshot()?),
            None => None,
        };
        let handle = PgHandle {
            tx: spawn(database_url.to_string()),
        };
        let retention_ms = uwuwu_usecase::runtime_values::post_retention_days()
            .saturating_mul(24 * 60 * 60 * 1000);
        let since_ms = clock.now_ms().saturating_sub(retention_ms) as i64;
        let out = handle.boot(seed, since_ms)?;
        if out.migrated {
            archive_state_file(&path, clock.now_ms());
        }
        let state = StateFile::from_sections(&out.snapshot);
        Ok(Self {
            path,
            state: Mutex::new(state),
            save_lock: Mutex::default(),
            clock,
            backend: StateBackend::Pg(handle),
            pg_own: Mutex::new(out.own_ids.into_iter().collect::<HashSet<String>>()),
            pg_persisted: Mutex::new(Some(out.snapshot)),
        })
    }

    /// Дифф-персист в PG (save_lock держит вызывающий save_now).
    pub(crate) fn save_pg_now(&self) -> UsecaseResult<()> {
        let handle = match &self.backend {
            StateBackend::Pg(h) => h,
            StateBackend::Json => return Ok(()),
        };
        let curr = {
            let guard = self.state.lock().expect("state lock");
            guard
                .sections_snapshot()
                .map_err(|e| UsecaseError::State(format!("pg snapshot: {e}")))?
        };
        let prev = self
            .pg_persisted
            .lock()
            .expect("pg persisted lock")
            .clone()
            .unwrap_or_default();
        let (upserts, deletes) = diff_ops(&prev, &curr);
        if !upserts.is_empty() || !deletes.is_empty() {
            handle
                .save(upserts, deletes)
                .map_err(|e| UsecaseError::State(format!("pg persist: {e}")))?;
        }
        *self.pg_persisted.lock().expect("pg persisted lock") = Some(curr);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::diff_ops;
    use crate::state_pg::PgSnapshot;

    fn snap(rows: &[(&str, &str, &str)]) -> PgSnapshot {
        let mut out: PgSnapshot = Vec::new();
        for (s, k, v) in rows {
            match out.iter_mut().find(|(sec, _)| sec == s) {
                Some((_, ks)) => ks.push((k.to_string(), v.to_string())),
                None => out.push((s.to_string(), vec![(k.to_string(), v.to_string())])),
            }
        }
        out
    }

    #[test]
    fn diff_insert_update_delete_and_key_order() {
        let prev = snap(&[
            ("rows", "a", "{\"x\":1,\"y\":2}"),
            ("rows", "gone", "1"),
            ("crons", "c", "{\"fails\":1}"),
        ]);
        let curr = snap(&[
            ("rows", "a", "{\"y\":2,\"x\":1}"),
            ("rows", "b", "true"),
            ("crons", "c", "{\"fails\":2}"),
        ]);
        let (upserts, deletes) = diff_ops(&prev, &curr);
        assert_eq!(deletes, vec![("rows".to_string(), "gone".to_string())]);
        let mut keys: Vec<(String, String)> = upserts
            .iter()
            .map(|(s, k, _)| (s.clone(), k.clone()))
            .collect();
        keys.sort();
        assert_eq!(
            keys,
            vec![
                ("crons".to_string(), "c".to_string()),
                ("rows".to_string(), "b".to_string()),
            ]
        );
    }
}
