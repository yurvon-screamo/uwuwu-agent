//! Миграционная матрица (uwuwu#2216, план §6 S1 / «Проверка»): пустая
//! схема даёт таблицы и версию, повтор идемпотентен, расхождение истории
//! refinery — громкий отказ, чужая размерность колонки — громкий отказ
//! открытия бэкенда, параллельные прогоны под advisory lock сходятся.

#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;
#[allow(dead_code)]
mod search;

use search::pg_backend::PgSemanticBackend;
use search::support::{pg_test, FakeWiki, FixedEmbedder};
use std::sync::Arc;

/// Номер версии из имени файла миграции `V<num>__<name>.sql`
/// (uwuwu#2492): имя вне формата — паника с именем файла, чтобы дрейф
/// формата был виден сразу, а не тихим пропуском файла.
fn parse_migration_version(file_name: &str) -> u32 {
    let stem = file_name
        .strip_suffix(".sql")
        .unwrap_or_else(|| panic!("файл миграции вне формата V<num>__<name>.sql: {file_name}"));
    let digits = stem
        .strip_prefix('V')
        .and_then(|rest| rest.split_once("__"))
        .map(|(num, name)| {
            assert!(
                !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) && !name.is_empty(),
                "файл миграции вне формата V<num>__<name>.sql: {file_name}"
            );
            num
        })
        .unwrap_or_else(|| panic!("файл миграции вне формата V<num>__<name>.sql: {file_name}"));
    digits
        .parse::<u32>()
        .unwrap_or_else(|_| panic!("номер версии миграции не парсится: {file_name}"))
}

/// Исторические разрывы набора, санкционированные происхождением:
/// V9 перенумерована в V11 коммитом ea0aa411 (каналы коллидировали с
/// уже применённой V10 вложений), файл V9 на диске отсутствует.
/// Новые разрывы этим не разрешаются — только названный V9.
const KNOWN_MIGRATION_GAPS: &[u32] = &[9];

/// Чистая проверка набора версий (uwuwu#2492): без дублей и без разрывов
/// 1..=max кроме KNOWN_MIGRATION_GAPS. Сообщение называет первую
/// недостающую/дубльную версию.
fn assert_contiguous(versions: &[u32]) {
    assert_contiguous_with_gaps(versions, KNOWN_MIGRATION_GAPS);
}

fn assert_contiguous_with_gaps(versions: &[u32], allowed_gaps: &[u32]) {
    let mut sorted: Vec<u32> = versions.to_vec();
    sorted.sort_unstable();
    for pair in sorted.windows(2) {
        assert_ne!(
            pair[0], pair[1],
            "дубль версии миграции V{} в наборе",
            pair[0]
        );
    }
    if let Some(max) = sorted.last().copied() {
        for expected in 1..=max {
            if allowed_gaps.contains(&expected) {
                continue;
            }
            assert!(
                sorted.binary_search(&expected).is_ok(),
                "разрыв в наборе миграций: не хватает V{expected} (1..=V{max})"
            );
        }
    }
}

/// Чистая сверка двух списков версий (uwuwu#2492): расхождение называет
/// обе дельты — файлы без embed и embed без файлов.
fn assert_versions_equal(fs_versions: &[u32], embedded: &[u32]) {
    let fs_sorted: Vec<u32> = {
        let mut v = fs_versions.to_vec();
        v.sort_unstable();
        v
    };
    let mut emb_sorted = embedded.to_vec();
    emb_sorted.sort_unstable();
    let only_fs: Vec<u32> = fs_sorted
        .iter()
        .filter(|v| !emb_sorted.contains(v))
        .copied()
        .collect();
    let only_embedded: Vec<u32> = emb_sorted
        .iter()
        .filter(|v| !fs_sorted.contains(v))
        .copied()
        .collect();
    assert!(
        only_fs.is_empty() && only_embedded.is_empty(),
        "набор файлов миграций расходится со встроенным реестром: \
         файлы без embed {only_fs:?}, embed без файлов {only_embedded:?} \
         (stale-embed или файл не подхватился макросом)"
    );
}

/// Ожидаемые версии схемы (uwuwu#2492): вывод из файлов `V*.sql` вместо
/// литеральных пинов — ренамбер на master не красит чужие ветки.
/// Файловый список обязан совпасть с embed-реестром бинаря.
fn expected_versions() -> Vec<u32> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let mut versions = Vec::new();
    let entries = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("каталог миграций {}: {e}", dir.display()));
    for entry in entries {
        let entry = entry.expect("запись каталога миграций");
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".sql") {
            versions.push(parse_migration_version(&name));
        }
    }
    assert_contiguous(&versions);
    assert_versions_equal(&versions, &db::migrations::embedded_versions());
    versions.sort_unstable();
    versions
}

fn expected_schema_version() -> i32 {
    *expected_versions().last().expect("набор миграций пуст") as i32
}

async fn tables_and_version(pool: &deadpool_postgres::Pool) -> (i64, i32) {
    let client = pool.get().await.expect("client");
    let tables: i64 = client
        .query_one(
            "SELECT count(*) FROM information_schema.tables \
             WHERE table_schema = 'public' AND table_name IN \
             ('wiki_docs','wiki_doc_revisions','db_meta','search_chunks','search_meta',
              'tasks','task_comments','task_body_revisions','task_sessions','task_events','goals','server_state','attachments','devices','device_projects','spawn_settings')",
            &[],
        )
        .await
        .expect("tables")
        .get(0);
    let version: i32 = client
        .query_one("SELECT max(version) FROM refinery_schema_history", &[])
        .await
        .expect("version")
        .get(0);
    (tables, version)
}

#[tokio::test]
async fn empty_schema_gets_tables_and_repeat_is_idempotent() {
    let Some(pg) = pg_test("migrations-empty").await else {
        return;
    };
    let (tables, version) = tables_and_version(&pg.pool).await;
    assert_eq!(
        tables, 16,
        "набор таблиц применился на пустой БД (V11 каналы — ренамбер V9 в ea0aa411, V10 вложения, V12 устройства, V13 маршруты устройств)"
    );
    assert_eq!(
        version,
        expected_schema_version(),
        "версия схемы выводится из набора файлов V*.sql (uwuwu#2492), не пинится литералом"
    );

    db::migrations::migrate(&pg.url)
        .await
        .expect("повтор идемпотентен");
    let (tables2, version2) = tables_and_version(&pg.pool).await;
    assert_eq!((tables2, version2), (tables, version));
    // Расширение vector в public — носитель типа для search_path тестов.
    let client = pg.pool.get().await.expect("client");
    let ext: String = client
        .query_one(
            "SELECT extname FROM pg_extension WHERE extname = 'vector'",
            &[],
        )
        .await
        .expect("extension row")
        .get(0);
    assert_eq!(ext, "vector");
    pg.cleanup().await;
}

#[tokio::test]
async fn divergent_history_refuses_loudly() {
    let Some(pg) = pg_test("migrations-divergent").await else {
        return;
    };
    {
        let client = pg.pool.get().await.expect("client");
        client
            .execute(
                "INSERT INTO refinery_schema_history (version, name, applied_on, checksum) \
                 SELECT 99, 'V99__fake', applied_on, checksum FROM refinery_schema_history ORDER BY version DESC LIMIT 1",
                &[],
            )
            .await
            .expect("fake history row");
    }
    let err = db::migrations::migrate(&pg.url)
        .await
        .expect_err("расхождение истории обязано отказать");
    let text = err.to_string();
    assert!(
        text.contains("divergent") || text.contains("миграци"),
        "отказ называет причину: {text}"
    );
    pg.cleanup().await;
}

#[tokio::test]
async fn wrong_vector_dimension_refuses_backend_open() {
    let Some(pg) = pg_test("migrations-dims").await else {
        return;
    };
    {
        let client = pg.pool.get().await.expect("client");
        client
            .execute("DROP INDEX search_chunks_embedding_hnsw", &[])
            .await
            .expect("drop hnsw");
        client
            .execute(
                "ALTER TABLE search_chunks ALTER COLUMN embedding TYPE halfvec(512) USING embedding::halfvec(512)",
                &[],
            )
            .await
            .expect("alter to foreign dims");
    }
    let wiki = Arc::new(FakeWiki {
        docs: Default::default(),
    });
    let err =
        match PgSemanticBackend::open(pg.pool.clone(), wiki, None, Arc::new(FixedEmbedder)).await {
            Ok(_) => panic!("чужая размерность обязана отказать открытию"),
            Err(e) => e,
        };
    assert!(
        err.to_string().contains("размерность"),
        "отказ называет размерность: {err}"
    );
    pg.cleanup().await;
}

#[tokio::test]
async fn parallel_migrations_converge() {
    let Some(pg) = pg_test("migrations-parallel").await else {
        return;
    };
    // Сброс истории поверх применённой схемы = состояние «два контейнера
    // rolling-деплоя на пустой БД»: оба прогона обязаны сойтись.
    {
        let client = pg.pool.get().await.expect("client");
        client
            .execute("DROP TABLE refinery_schema_history", &[])
            .await
            .ok();
        client
            .execute("DROP TABLE attachments, device_projects, spawn_settings, devices, search_chunks, search_meta, wiki_doc_revisions, wiki_docs, db_meta, task_comments, task_body_revisions, task_sessions, task_events, goals, tasks, server_state CASCADE", &[])
            .await
            .expect("reset schema");
    }
    let (a, b) = tokio::join!(
        db::migrations::migrate(&pg.url),
        db::migrations::migrate(&pg.url),
    );
    a.expect("первый прогон");
    b.expect("второй прогон под тем же lock");
    let (tables, version) = tables_and_version(&pg.pool).await;
    assert_eq!(tables, 16);
    assert_eq!(version, expected_schema_version());
    pg.cleanup().await;
}

/// Бэкфилл каналов V11 (#2399 UC-2; renumber с V9 — #2448) на заполненной до-миграционной
/// схеме: симуляция апгрейда (колонка снята, история V11 удалена,
/// легаси-комменты с reply_to-цепочкой на месте) — миграция обязана
/// разложить каналы по actor_kind и не потерять треды.
#[tokio::test]
async fn channel_backfill_from_actor_kind_preserves_threads() {
    let Some(pg) = pg_test("migrations-channel-backfill").await else {
        return;
    };
    {
        let client = pg.pool.get().await.expect("client");
        client
            .execute("ALTER TABLE task_comments DROP COLUMN channel", &[])
            .await
            .expect("снять колонку канала (состояние V8)");
        // #2789: колонку V17 тоже снять — иначе повторное применение
        // V17 упадёт «column already exists» на перемотанной схеме.
        client
            .execute("ALTER TABLE task_comments DROP COLUMN author_identity", &[])
            .await
            .expect("снять колонку идентичности автора (состояние V8)");
        // Refinery требует непрерывной истории: снять надо и V10 вложений,
        // и V11 каналов мастера — иначе удалённая строка посреди истории
        // divergent. Таблицы вложений, устройств и маршрутов тоже сносим —
        // V10/V12/V13 пересоздадут.
        client
            .execute(
                "DROP TABLE attachments, device_projects, spawn_settings, devices",
                &[],
            )
            .await
            .expect("снять таблицы вложений и устройств (состояние V8)");
        // V14 сидит на tasks: состояние V8 — без CHECK инварианта (#2495),
        // иначе повторное применение V14 упадёт дубликатом constraint.
        client
            .execute(
                "ALTER TABLE tasks DROP CONSTRAINT tasks_done_closed_at_invariant",
                &[],
            )
            .await
            .expect("снять CHECK инварианта (состояние V8)");
        client
            .execute(
                "DELETE FROM refinery_schema_history WHERE version >= 9",
                &[],
            )
            .await
            .expect("история V9+V10+V11 снята");
        client
            .execute(
                "INSERT INTO tasks (number, project, title, status) VALUES (2399, 'uwuwu', 'probe', 'In Progress')",
                &[],
            )
            .await
            .expect("строка задачи");
        let rows: [(&str, &str); 9] = [
            ("bf-owner", "owner"),
            ("bf-analyst", "analyst"),
            ("bf-adesign", "analyst-reviewer"),
            ("bf-design", "design"),
            ("bf-planrev", "plan-reviewer"),
            ("bf-dev", "developer"),
            ("bf-cqr", "code-quality-reviewer"),
            ("bf-tester", "tester"),
            ("bf-system", "system"),
        ];
        for (node, actor) in rows {
            client
                .execute(
                    "INSERT INTO task_comments (node_id, number, actor_kind, body) VALUES ($1, 2399, $2, 'текст')",
                    &[&node, &actor],
                )
                .await
                .expect("легаси-коммент");
        }
        // тред: ответ на developer-коммент с reply_to
        client
            .execute(
                "INSERT INTO task_comments (node_id, number, actor_kind, body, reply_to) \
                 SELECT 'bf-reply', 2399, 'code-quality-reviewer', 'ответ', id FROM task_comments WHERE node_id = 'bf-dev'",
                &[],
            )
            .await
            .expect("тредовый коммент");
        client
            .execute(
                "INSERT INTO task_comments (node_id, number, actor_kind, body) VALUES ('bf-unknown', 2399, 'unknown', 'текст')",
                &[],
            )
            .await
            .expect("легаси-коммент unknown");
        client
            .execute(
                "INSERT INTO task_comments (node_id, number, actor_kind, body) VALUES ('bf-agent', 2399, 'agent', 'текст')",
                &[],
            )
            .await
            .expect("легаси-коммент agent");
    }
    db::migrations::migrate(&pg.url)
        .await
        .expect("миграция V11 на заполненную схему");
    let client = pg.pool.get().await.expect("client");
    let rows = client
        .query(
            "SELECT node_id, channel, reply_to FROM task_comments WHERE number = 2399 ORDER BY id",
            &[],
        )
        .await
        .expect("каналы после бэкфилла");
    let got: Vec<(String, String, Option<i64>)> = rows
        .iter()
        .map(|r| {
            (
                r.get::<_, String>("node_id"),
                r.get::<_, String>("channel"),
                r.get::<_, Option<i64>>("reply_to"),
            )
        })
        .collect();
    let expect: [(&str, &str); 12] = [
        ("bf-owner", "user"),
        ("bf-analyst", "analys"),
        ("bf-adesign", "analys"),
        ("bf-design", "design"),
        ("bf-planrev", "design"),
        ("bf-dev", "dev"),
        ("bf-cqr", "dev"),
        ("bf-tester", "test"),
        ("bf-system", "system"),
        ("bf-reply", "dev"),
        ("bf-unknown", "system"),
        ("bf-agent", "system"),
    ];
    assert_eq!(got.len(), expect.len(), "все комменты на месте: {got:?}");
    for ((node, channel, _reply), (enode, echan)) in got.iter().zip(expect.iter()) {
        assert_eq!(
            (node.as_str(), channel.as_str()),
            (*enode, *echan),
            "{node}"
        );
    }
    let reply = got
        .iter()
        .find(|(n, _, _)| n == "bf-reply")
        .expect("ответ на месте");
    assert!(reply.2.is_some(), "reply_to цепочка цела: {reply:?}");
    // CHECK: мусорный канал не записывается
    let bad = client
        .execute(
            "INSERT INTO task_comments (node_id, number, actor_kind, channel, body) VALUES ('bf-bad', 2399, 'owner', 'bogus', 'текст')",
            &[],
        )
        .await;
    assert!(bad.is_err(), "CHECK канала обязан отклонять мусор");
    pg.cleanup().await;
}

/// Чистые пины вывода ожидаемой версии (uwuwu#2492, Low-2): без PG —
/// парсер имён, непрерывность и сверка FS ↔ embed ложатся красным
/// ещё до стенда.
#[test]
fn migration_version_parser_pins() {
    assert_eq!(parse_migration_version("V7__rename_split_columns.sql"), 7);
    assert_eq!(parse_migration_version("V13__device_routes.sql"), 13);
}

#[test]
#[should_panic(expected = "вне формата")]
fn migration_version_parser_rejects_name_without_separator() {
    let _ = parse_migration_version("V7.sql");
}

#[test]
#[should_panic(expected = "вне формата")]
fn migration_version_parser_rejects_foreign_name() {
    let _ = parse_migration_version("notes.sql");
}

#[test]
#[should_panic(expected = "не хватает V2")]
fn contiguous_rejects_gap() {
    assert_contiguous(&[1, 3, 4]);
}

#[test]
#[should_panic(expected = "дубль версии миграции V2")]
fn contiguous_rejects_duplicate() {
    assert_contiguous(&[1, 2, 2, 3]);
}

#[test]
fn contiguous_accepts_full_range() {
    assert_contiguous(&[3, 1, 2]);
}

#[test]
fn contiguous_accepts_historical_v9_gap() {
    // Живой набор: V9 перенумерована в V11 (ea0aa411) — санкционированный разрыв.
    assert_contiguous(&[1, 2, 3, 4, 5, 6, 7, 8, 10, 11]);
}

#[test]
#[should_panic(expected = "не хватает V5")]
fn contiguous_rejects_new_gap_beside_historical() {
    assert_contiguous_with_gaps(&[1, 2, 3, 4, 6, 7, 8, 10], KNOWN_MIGRATION_GAPS);
}

#[test]
#[should_panic(expected = "файлы без embed")]
fn versions_equal_names_stale_embed_delta() {
    assert_versions_equal(&[1, 2, 3], &[1, 2]);
}

#[test]
#[should_panic(expected = "embed без файлов")]
fn versions_equal_names_embed_without_file_delta() {
    assert_versions_equal(&[1, 2], &[1, 2, 3]);
}

#[test]
#[should_panic(expected = "вне формата")]
fn migration_version_parser_rejects_empty_name_segment() {
    let _ = parse_migration_version("V7__.sql");
}

#[test]
#[should_panic(expected = "вне формата")]
fn migration_version_parser_rejects_lowercase_prefix() {
    let _ = parse_migration_version("v7__rename.sql");
}

#[test]
#[should_panic(expected = "не парсится")]
fn migration_version_parser_rejects_overflow_version() {
    let _ = parse_migration_version("V99999999999999999999__huge.sql");
}

#[test]
fn live_migration_set_is_contiguous_and_embedded() {
    let versions = expected_versions();
    assert!(!versions.is_empty(), "набор миграций пуст");
    assert_eq!(versions.first(), Some(&1));
}
