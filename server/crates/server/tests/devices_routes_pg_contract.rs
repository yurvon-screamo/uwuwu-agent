#![allow(dead_code)]
//! PG-контракт маршрутов реестра устройств (#2475): дефолт один,
//! гарды выключения/удаления занятого устройства, привязки проектов
//! и синглтон карт моделей spawn_settings.

mod board;
#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;

use board::inner::fields_devices::{DeviceEdit, DEVICE_IN_USE};
use board::{cleanup, pg_board};

fn edit(enabled: Option<bool>, is_default: Option<bool>) -> DeviceEdit<'static> {
    DeviceEdit {
        name: None,
        spec: None,
        url: None,
        is_default,
        enabled,
        projects: None,
    }
}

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

fn bind_off(projects: &[&str]) -> DeviceEdit<'static> {
    DeviceEdit {
        enabled: Some(false),
        ..bind(projects)
    }
}

#[tokio::test]
async fn device_routes_guards_bindings_and_spawn_settings() {
    let Some((board, pool, dbname, admin)) = pg_board("devices-routes").await else {
        return;
    };
    let now = 1_800_000_000_000_i64;

    let id_a = board
        .create_device("route-a", "spec-a", "https://a.example", true, now)
        .await
        .expect("create a as default");
    let id_b = board
        .create_device("route-b", "spec-b", "https://b.example", false, now)
        .await
        .expect("create b");

    // Гард NFT-3: дефолт нельзя удалить или выключить.
    let del = board
        .delete_device(id_a)
        .await
        .expect_err("delete of default must fail");
    assert!(del.to_string().contains(DEVICE_IN_USE), "{del}");
    let off = board
        .edit_device(id_a, &edit(Some(false), None))
        .await
        .expect_err("disable of default must fail");
    assert!(off.to_string().contains(DEVICE_IN_USE), "{off}");

    // Назначение нового дефолта снимает флаг со старого.
    let id_c = board
        .create_device("route-c", "spec-c", "https://c.example", true, now)
        .await
        .expect("create c as default");
    let routes = board.list_device_routes().await.expect("routes");
    let route_a = routes.iter().find(|r| r.name == "route-a").expect("a");
    assert!(!route_a.is_default, "старый дефолт снят");
    let route_c = routes.iter().find(|r| r.name == "route-c").expect("c");
    assert!(route_c.is_default && route_c.enabled);

    // Привязки: переназначение проекта уводит его от прежнего устройства.
    assert!(board
        .edit_device(id_c, &bind(&["proj-a", "proj-b"]))
        .await
        .expect("bind c"));
    assert!(!board
        .edit_device(999_999, &bind(&["proj-a"]))
        .await
        .expect("bind missing"));
    let off_bound = board
        .edit_device(id_c, &edit(Some(false), None))
        .await
        .expect_err("disable of bound must fail");
    assert!(off_bound.to_string().contains(DEVICE_IN_USE), "{off_bound}");
    assert!(board
        .edit_device(id_b, &bind(&["proj-a"]))
        .await
        .expect("rebind proj-a to b"));
    let routes = board
        .list_device_routes()
        .await
        .expect("routes after rebind");
    let route_c = routes.iter().find(|r| r.name == "route-c").expect("c");
    assert_eq!(route_c.projects, vec!["proj-b".to_string()]);
    let route_b = routes.iter().find(|r| r.name == "route-b").expect("b");
    assert_eq!(route_b.projects, vec!["proj-a".to_string()]);
    assert_eq!(route_b.url, "https://b.example");

    // L1 (#2475 ревью): один PATCH «отвязать все проекты + выключить»
    // проходит — гард смотрит состояние после применения привязок.
    assert!(board
        .edit_device(id_b, &bind_off(&[]))
        .await
        .expect("unbind+off in one edit"));
    let routes = board.list_device_routes().await.expect("routes after off");
    let route_b = routes.iter().find(|r| r.name == "route-b").expect("b");
    assert!(
        !route_b.enabled && route_b.projects.is_empty(),
        "{route_b:?}"
    );

    // Снятие единственного дефолта запрещено: сначала назначить другое.
    let unset = board
        .edit_device(id_c, &edit(None, Some(false)))
        .await
        .expect_err("unset default must fail");
    assert!(unset.to_string().contains(DEVICE_IN_USE), "{unset}");

    // spawn_settings: сид миграции читается, запись заменяет карты.
    let seeded = board
        .get_spawn_settings()
        .await
        .expect("settings")
        .expect("seed row");
    assert_eq!(seeded.0.len(), 3, "три алиаса в сиде");
    assert_eq!(seeded.2.len(), 9, "девять назначений в сиде");
    let mut aliases = seeded.0.clone();
    aliases.insert("flash".to_string(), "test/flash-model#high".to_string());
    let mut fallbacks = seeded.1.clone();
    fallbacks.insert("smart".to_string(), "test/common-model#high".to_string());
    board
        .update_spawn_settings(&aliases, &fallbacks, &seeded.2)
        .await
        .expect("update settings");
    let updated = board
        .get_spawn_settings()
        .await
        .expect("settings after update")
        .expect("row");
    assert_eq!(updated.0["flash"], "test/flash-model#high");
    assert_eq!(
        updated.1["smart"], "test/common-model#high",
        "фолбэк алиаса пережил roundtrip (#2738)"
    );

    cleanup(pool, dbname, admin).await;
}
