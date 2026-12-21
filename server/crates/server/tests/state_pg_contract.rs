#![allow(dead_code)]
//! PG-контракт состояния сервера (#2347 С4): boot-миграция state.json в
//! server_state идемпотентна, рестарт не теряет секции, битый файл —
//! громкий путь с уликой, own_comments не мигрирует (реестр наполняется
//! из task_comments по actor_kind). Модули зеркалятся по #[path] —
//! крейт бинарный, как у доски и вики тестов.

#[path = "../src/clock.rs"]
mod clock;
#[path = "../src/db/mod.rs"]
mod db;
#[path = "../src/state.rs"]
mod state;
#[path = "../src/state_pg.rs"]
mod state_pg;
#[path = "../src/state_pg_worker.rs"]
mod state_pg_worker;

use std::path::PathBuf;
use std::sync::Arc;
use uwuwu_usecase::TickStateStore;

struct FixedClock(u64);

impl uwuwu_usecase::Clock for FixedClock {
    fn utc_minute(&self) -> uwuwu_domain::UtcMinute {
        uwuwu_domain::UtcMinute {
            minute_of_day: 0,
            weekday: 1,
        }
    }
    fn now_ms(&self) -> u64 {
        self.0
    }
}

fn clock() -> Arc<dyn uwuwu_usecase::Clock> {
    Arc::new(FixedClock(1_700_000_100_000))
}

fn replace_dbname(url: &str, dbname: &str) -> String {
    let (base, query) = match url.find('?') {
        Some(i) => (&url[..i], &url[i..]),
        None => (url, ""),
    };
    match base.rfind('/') {
        Some(i) => format!("{}/{dbname}{query}", &base[..i]),
        None => url.to_string(),
    }
}

/// Своя БД на тест (паттерн board_pg_contract): (url, dbname, admin_url).
async fn pg_state_db(label: &str) -> Option<(String, String, String)> {
    let url = match std::env::var("TEST_DATABASE_URL") {
        Ok(v) if !v.trim().is_empty() => v,
        _ => {
            if std::env::var_os("CI").is_some() {
                panic!("TEST_DATABASE_URL обязателен под CI (PG-тесты #2347)");
            }
            eprintln!("SKIP: TEST_DATABASE_URL не задан — тест состояния «{label}» пропущен");
            return None;
        }
    };
    assert!(
        url.contains("localhost") || url.contains("127.0.0.1"),
        "TEST_DATABASE_URL обязан быть локальным"
    );
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    // Имя ≤63 байт: Postgres обрезает идентификаторы, pid+nanos обязаны влезать (#2750).
    let dbname = format!(
        "uwuwu_s_{}_{}_{nanos}",
        &label[..label.len().min(24)],
        std::process::id()
    );
    let admin = db::open_pool(&url).expect("admin pool");
    {
        let client = admin.get().await.expect("admin client");
        client
            .execute(&format!("CREATE DATABASE \"{dbname}\""), &[])
            .await
            .expect("create test database");
    }
    admin.close();
    let test_url = replace_dbname(&url, &dbname);
    db::migrations::migrate(&test_url).await.expect("миграции");
    Some((test_url, dbname, url))
}

async fn drop_db(dbname: String, admin_url: String) {
    if let Ok(admin) = db::open_pool(&admin_url) {
        if let Ok(client) = admin.get().await {
            let _ = client
                .execute(
                    &format!("DROP DATABASE IF EXISTS \"{dbname}\" WITH (FORCE)"),
                    &[],
                )
                .await;
        }
        admin.close();
    }
}

fn temp_dir(label: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "uwuwu-state-pg-{label}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn snapshot_of(store: &state::StateStore) -> String {
    let guard = store.state.lock().expect("state lock");
    serde_json::to_string(&guard.sections_snapshot().expect("snapshot")).expect("json")
}

async fn count_where(url: &str, section: &str) -> i64 {
    let pool = db::open_pool(url).expect("pool");
    let client = pool.get().await.expect("client");
    let n: i64 = client
        .query_one(
            "SELECT count(*) FROM server_state WHERE section = $1",
            &[&section],
        )
        .await
        .expect("count")
        .get(0);
    pool.close();
    n
}

async fn total_count(url: &str) -> i64 {
    let pool = db::open_pool(url).expect("pool");
    let client = pool.get().await.expect("client");
    let n: i64 = client
        .query_one("SELECT count(*) FROM server_state", &[])
        .await
        .expect("count")
        .get(0);
    pool.close();
    n
}

#[tokio::test]
async fn boot_migration_idempotent_and_restart() {
    let Some((url, dbname, admin)) = pg_state_db("migrate").await else {
        return;
    };
    let dir = temp_dir("migrate");
    let path = dir.join("state.json");
    std::fs::write(
        &path,
        r#"{"rows":{"Задачи origa:42":{"last_status":"In Progress","stall":["In Progress",100,2]}},"crons":{"loop-x":{"last_fire_ms":555,"fails":2}},"dreamer_sessions_seeded":true,"own_comments":{"gh-own-1":1000}}"#,
    )
    .expect("fixture");
    let store1 = state::StateStore::load_pg(&url, path.clone(), clock()).expect("load_pg 1");
    // Перенос: секции на месте, own_comments не мигрировал, файл архивирован.
    assert_eq!(count_where(&url, "rows").await, 1);
    assert_eq!(count_where(&url, "crons").await, 1);
    assert_eq!(count_where(&url, "dreamer_sessions_seeded").await, 1);
    assert_eq!(count_where(&url, "own_comments").await, 0);
    assert!(!path.exists(), "state.json должен быть архивирован");
    let migrated: Vec<_> = std::fs::read_dir(&dir)
        .expect("dir")
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("state.json.migrated-")
        })
        .collect();
    assert_eq!(migrated.len(), 1, "архив миграции рядом ровно один");
    let snap1 = snapshot_of(&store1);
    let total1 = total_count(&url).await;
    assert!(snap1.contains("Задачи origa:42"), "снимок несёт строку");
    assert!(
        !snap1.contains("gh-own-1"),
        "реестр постов в секции не едет"
    );
    drop(store1);
    // Второй бут: идемпотентность (нет повторного переноса), рестарт не теряет.
    let store2 = state::StateStore::load_pg(&url, path.clone(), clock()).expect("load_pg 2");
    assert_eq!(snapshot_of(&store2), snap1);
    assert_eq!(total_count(&url).await, total1);
    assert_eq!(
        store2.last_seen_status("Задачи origa", 42),
        Some(uwuwu_domain::Status::InProgress)
    );
    drop(store2);
    let _ = std::fs::remove_dir_all(&dir);
    drop_db(dbname, admin).await;
}

#[tokio::test]
async fn corrupt_file_loud_path() {
    let Some((url, dbname, admin)) = pg_state_db("corrupt").await else {
        return;
    };
    let dir = temp_dir("corrupt");
    let path = dir.join("state.json");
    std::fs::write(&path, "{broken json").expect("fixture");
    let store = state::StateStore::load_pg(&url, path.clone(), clock()).expect("load_pg");
    // Громкий путь сохранён: улика рядом, server_state пуст, старт живой.
    assert_eq!(total_count(&url).await, 0);
    assert!(!path.exists(), "битый файл убран rename-уликой");
    let corrupt: Vec<_> = std::fs::read_dir(&dir)
        .expect("dir")
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("state.json.corrupt-")
        })
        .collect();
    assert_eq!(corrupt.len(), 1, "улика битого файла сохранена");
    // Дальше стор пишется в PG как обычно.
    store.set_review_rounds("Задачи uwuwu", 1, 3);
    store.save().expect("save");
    assert_eq!(count_where(&url, "review_rounds").await, 1);
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
    drop_db(dbname, admin).await;
}

#[tokio::test]
async fn own_registry_from_pg_comments() {
    let Some((url, dbname, admin)) = pg_state_db("ownreg").await else {
        return;
    };
    let dir = temp_dir("ownreg");
    let path = dir.join("state.json");
    let store = state::StateStore::load_pg(&url, path.clone(), clock()).expect("load_pg пустой");
    // Комментарии-агенты в PG видны реестру только после перезагрузки стора:
    // вставляем строки PG-доски напрямую, затем «рестарт».
    drop(store);
    {
        let pool = db::open_pool(&url).expect("pool");
        let client = pool.get().await.expect("client");
        client
            .execute(
                "INSERT INTO tasks (number, project, title, status) VALUES (77,'origa','t','Todo')",
                &[],
            )
            .await
            .expect("task");
        client
            .execute(
                "INSERT INTO task_comments (node_id, number, actor_kind, body) VALUES ('pg-own-1',77,'agent','привет')",
                &[],
            )
            .await
            .expect("agent comment");
        client
            .execute(
                "INSERT INTO task_comments (node_id, number, actor_kind, body) VALUES ('pg-other-1',77,'unknown','чужой')",
                &[],
            )
            .await
            .expect("unknown comment");
        // #2605 Low-2 ревью кода: конвейерные kind boot-списка и
        // исключённые owner/oauth посеяны явно — опечатка в списке
        // state_pg_worker обязана ловиться здесь.
        for (node_id, kind) in [
            ("pg-own-tick", "tick"),
            ("pg-own-dev", "developer"),
            ("pg-own-rev", "analyst-reviewer"),
            ("pg-other-owner", "owner"),
            ("pg-other-oauth", "oauth"),
        ] {
            client
                .execute(
                    "INSERT INTO task_comments (node_id, number, actor_kind, body) \
                     VALUES ($1,77,$2,'x')",
                    &[&node_id, &kind],
                )
                .await
                .expect("kind comment");
        }
        // #2733: релейный owner-коммент со штампом `owner_answer` —
        // свой после перезагрузки; та же строка за окном retention
        // (created_at старше окна) — нет: ветка штампа живёт внутри
        // того же окна, что и список конвейерных акторов.
        client
            .execute(
                "INSERT INTO task_comments (node_id, number, actor_kind, actor_ref, body, author_identity) \
                 VALUES ('pg-relay-owner',77,'owner','owner_answer','релей','ses_caller2789')",
                &[],
            )
            .await
            .expect("relay comment");
        // #2789: релейная строка без идентичности (до V17) в реестр
        // НЕ поднимается (остаток 1) — ведёт себя как UI-пост; чужая
        // ролевая строка с идентичностью автора поднимается
        // посессионной меткой (единое boot-правило всех веток).
        client
            .execute(
                "INSERT INTO task_comments (node_id, number, actor_kind, actor_ref, body) \
                 VALUES ('pg-relay-null',77,'owner','owner_answer','легаси-релей')",
                &[],
            )
            .await
            .expect("legacy relay comment");
        client
            .execute(
                "INSERT INTO task_comments (node_id, number, actor_kind, body, author_identity) \
                 VALUES ('pg-own-tester',77,'tester','пост тестера','ses_tester2789')",
                &[],
            )
            .await
            .expect("tester comment with identity");
        client
            .execute(
                "INSERT INTO task_comments (node_id, number, actor_kind, actor_ref, body, created_at) \
                 VALUES ('pg-relay-old',77,'owner','owner_answer','старый релей', to_timestamp(1600000000))",
                &[],
            )
            .await
            .expect("old relay comment");
        // #2733 Low-1 ревью кода: та же старая строка конвейерного
        // актора — скобки вокруг OR в boot-запросе держатся именно
        // этим негативом (без скобок окно retention применилось бы
        // только к ветке штампа, и старая строка поднялась бы).
        client
            .execute(
                "INSERT INTO task_comments (node_id, number, actor_kind, body, created_at) \
                 VALUES ('pg-old-agent',77,'agent','старый агент', to_timestamp(1600000000))",
                &[],
            )
            .await
            .expect("old pipeline comment");
        pool.close();
    }
    let store =
        state::StateStore::load_pg(&url, path.clone(), clock()).expect("load_pg после вставки");
    assert!(
        store.own_comment("pg-own-1", None),
        "агент-коммент из PG — свой"
    );
    assert!(
        !store.own_comment("pg-other-1", None),
        "unknown-коммент — не свой"
    );
    for node_id in ["pg-own-tick", "pg-own-dev", "pg-own-rev"] {
        assert!(
            store.own_comment(node_id, None),
            "{node_id} — свой по boot-списку"
        );
    }
    for node_id in ["pg-other-owner", "pg-other-oauth"] {
        assert!(
            !store.own_comment(node_id, None),
            "{node_id} — не свой (owner/oauth исключены)"
        );
    }
    // #2733/#2789: штамп релея поднимает релейный пост в реестр
    // «своих» после перезагрузки — метка переживает рестарт serve;
    // строка за окном retention не поднимается. Метка посессионна:
    // свою сессию срезает, чужого читателя — нет (граница (б)).
    assert!(
        store.own_comment("pg-relay-owner", Some("ses_caller2789")),
        "релейный owner-коммент — своё эхо вызывающей сессии после load_pg"
    );
    assert!(
        !store.own_comment("pg-relay-owner", Some("ses_holder2789")),
        "активный держатель чужой релей после рестарта не срезает"
    );
    assert!(
        !store.own_comment("pg-relay-owner", None),
        "сессионная метка читателю без идентичности не видна"
    );
    assert!(
        !store.own_comment("pg-relay-null", None)
            && !store.own_comment("pg-relay-null", Some("ses_caller2789")),
        "легаси-релей без идентичности в реестр не поднимается (остаток 1)"
    );
    assert!(
        store.own_comment("pg-own-tester", Some("ses_tester2789")),
        "ролевой пост с идентичностью автора — посессионная метка после рестарта"
    );
    assert!(
        !store.own_comment("pg-own-tester", Some("ses_design2789")),
        "держатель Design пост тестера после рестарта не срезает"
    );
    assert!(
        !store.own_comment("pg-relay-old", None),
        "релей за окном retention — не свой"
    );
    assert!(
        !store.own_comment("pg-old-agent", None),
        "конвейерная строка за окном retention — не своя (скобки OR)"
    );
    store.mark_own_comment("live-1", 1_700_000_100_000, None);
    assert!(
        store.own_comment("live-1", None),
        "живая метка работает в процессе"
    );
    drop(store);
    let store = state::StateStore::load_pg(&url, path.clone(), clock()).expect("load_pg рестарт");
    assert!(
        store.own_comment("pg-own-1", None),
        "реестр из PG переживает рестарт"
    );
    assert!(
        !store.own_comment("live-1", None),
        "живые метки не персистятся (секции нет)"
    );
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
    drop_db(dbname, admin).await;
}
