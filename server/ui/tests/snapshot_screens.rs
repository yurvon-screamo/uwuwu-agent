//! Матрица снапшотов экранов (#2371, UC-1; #2391: запись инвентаря —
//! единственный источник имени, размера и сида): карточка, модалка
//! новой задачи, цели, расписание и детальный вид «В работе».
mod common;
use common::run_snapshot_by_id;

#[test]
fn card_desktop_snapshot() {
    run_snapshot_by_id("card-desktop");
}

/// Высокий вьюпорт записи инвентаря: вкладки каналов (#2399)
/// и лента умещаются целиком.
#[test]
fn card_comments_channels_snapshot() {
    run_snapshot_by_id("card-comments");
}

/// #2605: подписи авторов по каналам — OAuth-снимок, пара аналитики
/// с историческим поясом и системный tick.
#[test]
fn card_authors_user_snapshot() {
    run_snapshot_by_id("card-authors-user");
}

#[test]
fn card_authors_analys_snapshot() {
    run_snapshot_by_id("card-authors-analys");
}

#[test]
fn card_authors_system_snapshot() {
    run_snapshot_by_id("card-authors-system");
}

#[test]
fn card_mobile_snapshot() {
    run_snapshot_by_id("card-mobile");
}

/// Объёмный прогон (S7 #2508, L3): тред на 200 комментариев
/// рендерится без паники, accessibility-дерево полное.
#[test]
fn card_volume_200_comments_renders() {
    let _guard = common::snapshot_serial_lock();
    let mut ui_test = common::UiTest::new(common::DESKTOP);
    common::seed_for_screen(ui_test.harness.state_mut(), "card-volume");
    ui_test.harness.check_accessibility();
    ui_test.harness.run_steps(5);
}

#[test]
fn new_task_modal_snapshot() {
    run_snapshot_by_id("new-task-modal");
}

#[test]
fn goals_desktop_snapshot() {
    run_snapshot_by_id("goals-desktop");
}

#[test]
fn schedule_desktop_snapshot() {
    run_snapshot_by_id("schedule-desktop");
}

/// Мобильные состояния вкладок (#2417, хвост #2391): размеры
/// 390x884 и 390x1173 из дизайна адаптивных вкладок, пиксели —
/// факт реализации (schedule-mobile честно пинит срез правой
/// колонки на 390 — баг-строка #2420).
#[test]
fn goals_mobile_snapshot() {
    run_snapshot_by_id("goals-mobile");
}

#[test]
fn schedule_mobile_snapshot() {
    run_snapshot_by_id("schedule-mobile");
}

#[test]
fn board_detail_snapshot() {
    run_snapshot_by_id("board-detail");
}

// Экраны #2416: общий список проектов, вход, попап переключателя.
#[test]
fn projects_list_snapshot() {
    run_snapshot_by_id("projects-list");
}

#[test]
fn projects_empty_snapshot() {
    run_snapshot_by_id("projects-empty");
}

#[test]
fn projects_error_snapshot() {
    run_snapshot_by_id("projects-error");
}

#[test]
fn projects_mobile_snapshot() {
    run_snapshot_by_id("projects-mobile");
}

#[test]
fn login_snapshot() {
    run_snapshot_by_id("login");
}

#[test]
fn login_error_snapshot() {
    run_snapshot_by_id("login-error");
}

#[test]
fn login_mobile_snapshot() {
    run_snapshot_by_id("login-mobile");
}

#[test]
fn project_selector_popup_snapshot() {
    run_snapshot_by_id("project-selector-popup");
}

// Вкладка «Подключения» и её модалки (#2375).
#[test]
fn connections_desktop_snapshot() {
    run_snapshot_by_id("connections-desktop");
}
#[test]
fn connections_empty_snapshot() {
    run_snapshot_by_id("connections-empty");
}
#[test]
fn connections_error_snapshot() {
    run_snapshot_by_id("connections-error");
}
#[test]
fn connections_mobile_snapshot() {
    run_snapshot_by_id("connections-mobile");
}
#[test]
fn connection_register_modal_snapshot() {
    run_snapshot_by_id("connection-register-modal");
}
#[test]
fn connection_registered_modal_snapshot() {
    run_snapshot_by_id("connection-registered-modal");
}
#[test]
fn connection_delete_modal_snapshot() {
    run_snapshot_by_id("connection-delete-modal");
}

// Экраны устройств (#2415): список, пусто, ошибка чтения,
// мобильная ширина и три диалога поверх списка.
#[test]
fn devices_desktop_snapshot() {
    run_snapshot_by_id("devices-desktop");
}

#[test]
fn devices_empty_snapshot() {
    run_snapshot_by_id("devices-empty");
}

#[test]
fn devices_error_snapshot() {
    run_snapshot_by_id("devices-error");
}

#[test]
fn devices_mobile_snapshot() {
    run_snapshot_by_id("devices-mobile");
}

#[test]
fn devices_mobile_long_snapshot() {
    run_snapshot_by_id("devices-mobile-long");
}

#[test]
fn devices_modal_snapshot() {
    run_snapshot_by_id("devices-modal");
}

#[test]
fn devices_edit_modal_snapshot() {
    run_snapshot_by_id("devices-edit-modal");
}

#[test]
fn devices_disconnect_snapshot() {
    run_snapshot_by_id("devices-disconnect");
}

#[test]
fn spawn_settings_modal_snapshot() {
    run_snapshot_by_id("spawn-settings-modal");
}

// Вкладка «Подключения» и её модалки (#2375).
// Вики-экраны (#2414) по инвентарю #2389.
#[test]
fn docs_read_snapshot() {
    run_snapshot_by_id("docs-read");
}
#[test]
fn docs_edit_snapshot() {
    run_snapshot_by_id("docs-edit");
}
#[test]
fn docs_new_snapshot() {
    run_snapshot_by_id("docs-new");
}
#[test]
fn docs_empty_snapshot() {
    run_snapshot_by_id("docs-empty");
}
#[test]
fn docs_error_snapshot() {
    run_snapshot_by_id("docs-error");
}
#[test]
fn docs_mobile_snapshot() {
    run_snapshot_by_id("docs-mobile");
}
#[test]
fn experience_read_snapshot() {
    run_snapshot_by_id("experience-read");
}
#[test]
fn experience_mobile_snapshot() {
    run_snapshot_by_id("experience-mobile");
}
#[test]
fn experience_edit_snapshot() {
    run_snapshot_by_id("experience-edit");
}
#[test]
fn experience_new_snapshot() {
    run_snapshot_by_id("experience-new");
}
// Публичная документация гостя (#2446) по инвентарю.
#[test]
fn public_list_snapshot() {
    run_snapshot_by_id("public-list");
}
#[test]
fn public_read_snapshot() {
    run_snapshot_by_id("public-read");
}
#[test]
fn public_image_snapshot() {
    run_snapshot_by_id("public-image");
}
#[test]
fn public_search_snapshot() {
    run_snapshot_by_id("public-search");
}
#[test]
fn public_error_snapshot() {
    run_snapshot_by_id("public-error");
}
#[test]
fn public_mobile_snapshot() {
    run_snapshot_by_id("public-mobile");
}

// Вкладка «Секреты» (#2507): список, пусто, загрузка, ошибка,
// мобильная ширина, показанное значение, диалоги и объём.
#[test]
fn secrets_desktop_snapshot() {
    run_snapshot_by_id("secrets-desktop");
}
#[test]
fn secrets_empty_snapshot() {
    run_snapshot_by_id("secrets-empty");
}
#[test]
fn secrets_loading_snapshot() {
    run_snapshot_by_id("secrets-loading");
}
#[test]
fn secrets_error_snapshot() {
    run_snapshot_by_id("secrets-error");
}
#[test]
fn secrets_mobile_snapshot() {
    run_snapshot_by_id("secrets-mobile");
}
#[test]
fn secrets_revealed_snapshot() {
    run_snapshot_by_id("secrets-revealed");
}
#[test]
fn secrets_modal_create_snapshot() {
    run_snapshot_by_id("secrets-modal-create");
}
#[test]
fn secrets_modal_edit_snapshot() {
    run_snapshot_by_id("secrets-modal-edit");
}
#[test]
fn secrets_delete_snapshot() {
    run_snapshot_by_id("secrets-delete");
}
#[test]
fn secrets_volume_snapshot() {
    run_snapshot_by_id("secrets-volume");
}
