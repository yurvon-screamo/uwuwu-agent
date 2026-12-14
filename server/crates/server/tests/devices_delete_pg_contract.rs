#![allow(dead_code)]
//! PG-контракт удаления занятого привязанного устройства (#2475,
//! пин тестера): NFT-3 в отдельном файле — канон 200 строк на файл
//! (uwuwu#2333) не даёт расти devices_routes_pg_contract.rs.

mod board;
#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;

use board::inner::fields_devices::{DeviceEdit, DEVICE_IN_USE};
use board::{cleanup, pg_board};

fn bind(projects: &[&str]) -> DeviceEdit<'static> {
    DeviceEdit {
        name: None,
        spec: None,
        url: None,
        is_default: None,
        enabled: None,
        projects: Some(projects.iter().map(|p| p.to_string()).collect()),
    }
}

/// NFT-3 (#2475, пин тестера): удаление привязанного НЕ-дефолтного
/// устройства — отказ DEVICE_IN_USE (не silent cascade привязок);
/// после отвязки проектов удаление проходит и устройство уходит
/// из маршрутов роутера.
#[tokio::test]
async fn delete_of_bound_non_default_device_is_refused_until_unbound() {
    let Some((board, pool, dbname, admin)) = pg_board("devices-routes-delete").await else {
        return;
    };
    let now = 1_800_000_000_000_i64;

    let _id_default = board
        .create_device("route-def", "spec", "https://def.example", true, now)
        .await
        .expect("create default");
    let id_bound = board
        .create_device("route-bound", "spec", "https://bound.example", false, now)
        .await
        .expect("create bound candidate");
    assert!(board
        .edit_device(id_bound, &bind(&["proj-x"]))
        .await
        .expect("bind proj-x"));

    let del = board
        .delete_device(id_bound)
        .await
        .expect_err("delete of bound non-default must fail");
    assert!(del.to_string().contains(DEVICE_IN_USE), "{del}");
    // Привязка на месте: отказ ничего не каскадит.
    let routes = board.list_device_routes().await.expect("routes");
    let bound = routes
        .iter()
        .find(|r| r.name == "route-bound")
        .expect("bound still listed");
    assert_eq!(bound.projects, vec!["proj-x".to_string()]);

    // Отвязка — и удаление проходит, маршрута больше нет.
    assert!(board
        .edit_device(id_bound, &bind(&[]))
        .await
        .expect("unbind proj-x"));
    assert!(board
        .delete_device(id_bound)
        .await
        .expect("delete after unbind"));
    let routes = board
        .list_device_routes()
        .await
        .expect("routes after delete");
    assert!(
        routes.iter().all(|r| r.name != "route-bound"),
        "удалённое устройство не в маршрутах: {routes:?}"
    );
    assert!(routes.iter().any(|r| r.name == "route-def" && r.is_default));

    cleanup(pool, dbname, admin).await;
}
