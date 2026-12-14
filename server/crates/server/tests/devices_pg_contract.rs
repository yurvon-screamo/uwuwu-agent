#![allow(dead_code)]
//! PG-контракт реестра устройств контура (#2415): CRUD поверх
//! PostgreSQL на живом инстансе (docker pgvector через
//! ops/pg-test.sh) — порядок списка, дубль имени, правка без
//! касания `last_seen_ms`, heartbeat и жёсткое удаление.

mod board;
#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;

use board::inner::fields_devices::{DeviceEdit, DEVICE_NAME_DUPLICATE};
use board::{cleanup, pg_board};

fn edit<'a>(
    name: Option<&'a str>,
    spec: Option<&'a str>,
    url: Option<&'a str>,
    is_default: Option<bool>,
    enabled: Option<bool>,
) -> DeviceEdit<'a> {
    DeviceEdit {
        name,
        spec,
        url,
        is_default,
        enabled,
        projects: None,
    }
}

fn no_edit<'a>() -> DeviceEdit<'a> {
    edit(None, None, None, None, None)
}

#[tokio::test]
async fn devices_crud_duplicate_edit_heartbeat_delete() {
    let Some((board, pool, dbname, admin)) = pg_board("devices").await else {
        return;
    };
    let now = 1_800_000_000_000_i64;

    // Регистрация: метка видения — момент подключения.
    let id1 = board
        .create_device(
            "mac-studio-01",
            "macOS 15.2 · Apple M2 Ultra · 64 GB",
            "https://node-a.example",
            true,
            now,
        )
        .await
        .expect("create first");
    let id2 = board
        .create_device(
            "dev-thinkpad",
            "Arch Linux · Ryzen 7 7840U · 32 GB",
            "http://127.0.0.1:2",
            false,
            now - 60_000,
        )
        .await
        .expect("create second");
    assert!(id2 > id1);

    // Дубль имени — маркер 409-контура, не общий 500.
    let dup = board
        .create_device("mac-studio-01", "другая конфигурация", "", false, now)
        .await
        .expect_err("duplicate name must fail");
    assert!(
        dup.to_string().contains(DEVICE_NAME_DUPLICATE),
        "дубль имени обязан нести маркер: {dup}"
    );

    // Список: новые сверху (ORDER BY id DESC). Миграция V13 сидит
    // прод-состав (kisa/redmi) — проверяем свои строки поиском.
    let rows = board.list_devices().await.expect("list");
    assert!(rows.len() >= 2, "свои две строки присутствуют");
    assert_eq!(rows[0].name, "dev-thinkpad");
    assert_eq!(rows[1].name, "mac-studio-01");
    assert_eq!(rows[0].last_seen_ms, now - 60_000);
    let first = rows.iter().find(|r| r.id == id1).expect("first row");
    assert_eq!(first.url, "https://node-a.example");
    assert!(first.is_default && first.enabled);
    assert!(first.projects.is_empty());

    // Правка имени/конфигурации не трогает метку видения.
    assert!(board
        .edit_device(
            id1,
            &edit(
                Some("mac-studio-01pro"),
                Some("macOS 15.2 · M2 Ultra"),
                None,
                None,
                None,
            ),
        )
        .await
        .expect("edit"));
    let rows = board.list_devices().await.expect("list after edit");
    let edited = rows.iter().find(|r| r.id == id1).expect("edited row");
    assert_eq!(edited.name, "mac-studio-01pro");
    assert_eq!(edited.spec, "macOS 15.2 · M2 Ultra");
    assert_eq!(edited.last_seen_ms, now);

    // Правка дублем имени — тот же маркер.
    let dup_edit = board
        .edit_device(id1, &edit(Some("dev-thinkpad"), None, None, None, None))
        .await
        .expect_err("duplicate rename must fail");
    assert!(dup_edit.to_string().contains(DEVICE_NAME_DUPLICATE));

    // Пустой патч: ряд существует — Ok(true), но событие правки в
    // журнал не пишется (нет изменений) (#2415 ревью).
    let edit_events = |pool: &deadpool_postgres::Pool| {
        let pool = pool.clone();
        async move {
            let client = pool.get().await.expect("client");
            client
                .query_one(
                    "SELECT count(*) FROM task_events WHERE op = 'device_edit'",
                    &[],
                )
                .await
                .expect("events")
                .get::<_, i64>(0)
        }
    };
    let before = edit_events(&pool).await;
    assert!(board
        .edit_device(id1, &no_edit())
        .await
        .expect("empty patch on existing row"));
    assert_eq!(edit_events(&pool).await, before, "пустой патч без события");

    // Отсутствующий id: правка и heartbeat — честное «нет».
    assert!(!board
        .edit_device(999_999, &edit(Some("x"), None, None, None, None),)
        .await
        .expect("edit missing"));
    assert_eq!(
        board
            .heartbeat_device(999_999, now)
            .await
            .expect("heartbeat missing"),
        None
    );

    // Heartbeat обновляет только метку видения.
    assert_eq!(
        board.heartbeat_device(id2, now).await.expect("heartbeat"),
        Some(now)
    );
    let rows = board.list_devices().await.expect("list after heartbeat");
    let beaten = rows.iter().find(|r| r.id == id2).expect("beaten row");
    assert_eq!(beaten.last_seen_ms, now);
    assert_eq!(beaten.name, "dev-thinkpad");

    // Жёсткое отключение: строка удаляется, повтор — false.
    assert!(board.delete_device(id2).await.expect("delete"));
    assert!(!board.delete_device(id2).await.expect("delete again"));
    let rows = board.list_devices().await.expect("list after delete");
    assert!(!rows.iter().any(|r| r.id == id2), "строка удалена");
    assert!(rows.iter().any(|r| r.id == id1), "первая строка на месте");

    cleanup(pool, dbname, admin).await;
}
