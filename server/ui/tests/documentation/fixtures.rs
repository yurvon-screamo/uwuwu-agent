//! Фикстуры сценариев: сиды поверх готовых `debug_seed_*` и фабрик
//! common (#2371). Неизвестное имя — громкая паника: опечатка не должна
//! снимать другой экран под чужим именем (контракт foilcap).

use crate::common::{
    board_rows, comment_row, cron_row, goal_row, seed_for_screen, task_card, task_row, UiTest,
};
pub const LONG_TITLE: &str = "env-gc: окружения закрытых строк с untracked-грязью молча копятся \
до ENOSPC хоста (инстанс #2355) — эскалация DIRTY/FOREIGN-остатков и страж диска";

pub fn build(name: &str, ui: &mut UiTest) {
    match name {
        "board" => ui.seed(|app| app.debug_seed_board(board_rows())),
        "board-mobile" => ui.seed(|app| seed_for_screen(app, "board-mobile")),
        "card" => ui.seed(|app| seed_for_screen(app, "card")),
        "card-attachments" => ui.seed(|app| seed_for_screen(app, "card-attachments")),
        "card-inline-image" => ui.seed(|app| seed_for_screen(app, "card-inline-image")),
        "empty-card" => ui.seed(|app| app.debug_seed_card(task_card(42, "Пустая карточка"))),
        "card-params-empty" => ui.seed(|app| {
            let mut card = task_card(2371, "Карточка с пустыми параметрами");
            card.kind = None;
            card.priority = String::new();
            card.complexity = String::new();
            card.depth = String::new();
            app.debug_seed_card(card);
        }),
        "close-card" => ui.seed(|app| {
            let mut card = task_card(2371, "Тестовая экосистема веб-UI");
            card.status = "Todo".into();
            app.debug_seed_card(card);
        }),
        "card-wait" => ui.seed(|app| {
            let mut card = task_card(2371, "Тестовая экосистема веб-UI");
            card.status = "Wait".into();
            app.debug_seed_card(card);
        }),
        "card-comments" => ui.seed(|app| seed_for_screen(app, "card-comments")),
        "card-authors-user" => ui.seed(|app| seed_for_screen(app, "card-authors-user")),
        "card-authors-analys" => ui.seed(|app| seed_for_screen(app, "card-authors-analys")),
        "card-authors-system" => ui.seed(|app| seed_for_screen(app, "card-authors-system")),
        "board-card" => ui.seed(|app| seed_for_screen(app, "board-card")),
        "board-card-wide" => ui.seed(|app| seed_for_screen(app, "board-card-wide")),
        "board-narrow-long-titles" => {
            ui.seed(|app| seed_for_screen(app, "board-narrow-long-titles"))
        }
        "board-long-token" => ui.seed(|app| seed_for_screen(app, "board-long-token")),
        "board-card-na-picker" => ui.seed(|app| seed_for_screen(app, "card-na-picker")),
        "card-long-key" => ui.seed(|app| seed_for_screen(app, "card-long-key")),
        "goal-new" => ui.seed(|app| app.debug_open_new_goal()),
        "goal-edit" => ui.seed(|app| {
            app.debug_seed_goals(vec![goal_row(1, "Довести UI до тестового контура", "open")]);
            app.debug_open_goal(goal_row(1, "Довести UI до тестового контура", "open"));
        }),
        "cron-new" => ui.seed(|app| app.debug_open_new_cron()),
        "cron-edit" => ui.seed(|app| {
            app.debug_seed_crons(vec![cron_row(
                "night-check",
                "Ночная проверка",
                "daily 03:00",
            )]);
            app.debug_open_cron(cron_row("night-check", "Ночная проверка", "daily 03:00"));
        }),
        "reason-delete" => ui.seed(|app| {
            seed_for_screen(app, "card");
            app.debug_open_reason("delete", 2371, "Причина указана владельцем.");
        }),
        "reason-delete-empty" => ui.seed(|app| {
            seed_for_screen(app, "card");
            app.debug_open_reason("delete", 2371, "");
        }),
        "reason-delete-spaces" => ui.seed(|app| {
            seed_for_screen(app, "card");
            app.debug_open_reason("delete", 2371, "   ");
        }),
        "card-todo" => ui.seed(|app| {
            let mut card = task_card(2371, "Тестовая экосистема веб-UI");
            card.status = "Todo".into();
            app.debug_seed_card(card);
        }),
        "card-na" => ui.seed(|app| {
            let mut card = task_card(2403, "Требует слова владельца");
            card.status = "Needs attention".into();
            card.prev_status = Some("In Progress".into());
            card.comments = vec![comment_row(
                1,
                "developer",
                "Первый комментарий в карточке.",
            )];
            app.debug_seed_card(card);
        }),
        "card-done" => ui.seed(|app| {
            let mut card = task_card(2373, "Человеческие подписи статусов");
            card.status = "Done".into();
            app.debug_seed_card(card);
        }),
        "card-userreview" => ui.seed(|app| {
            let mut card = task_card(2407, "Ревью владельцем после разработки");
            card.status = "Review".into();
            app.debug_seed_card(card);
        }),
        "card-deleted" => ui.seed(|app| {
            let mut card = task_card(2371, "Тестовая экосистема веб-UI");
            card.status = "Deleted".into();
            app.debug_seed_card(card);
        }),
        "two-projects" => ui.seed(|app| {
            app.debug_seed_board(board_rows());
            app.debug_seed_projects(vec![
                uwuwu_ui::api::ProjectRow::new("uwuwu"),
                uwuwu_ui::api::ProjectRow::new("foilcap"),
            ]);
        }),
        "projects" => ui.seed(|app| seed_for_screen(app, "projects")),
        "docs-read" => ui.seed(|app| seed_for_screen(app, "docs-read")),
        "docs-edit" => ui.seed(|app| seed_for_screen(app, "docs-edit")),
        "docs-new" => ui.seed(|app| seed_for_screen(app, "docs-new")),
        "docs-empty" => ui.seed(|app| seed_for_screen(app, "docs-empty")),
        "docs-error" => ui.seed(|app| seed_for_screen(app, "docs-error")),
        "experience-read" => ui.seed(|app| seed_for_screen(app, "experience-read")),
        "experience-edit" => ui.seed(|app| seed_for_screen(app, "experience-edit")),
        "experience-new" => ui.seed(|app| seed_for_screen(app, "experience-new")),
        "public-list" => ui.seed(|app| seed_for_screen(app, "public-list")),
        "public-read" => ui.seed(|app| seed_for_screen(app, "public-read")),
        "public-image" => ui.seed(|app| seed_for_screen(app, "public-image")),
        "public-search" => ui.seed(|app| seed_for_screen(app, "public-search")),
        "public-error" => ui.seed(|app| seed_for_screen(app, "public-error")),
        "projects-empty" => ui.seed(|app| seed_for_screen(app, "projects-empty")),
        "projects-error" => ui.seed(|app| seed_for_screen(app, "projects-error")),
        "login" => ui.seed(|app| seed_for_screen(app, "login")),
        "login-filled" => ui.seed(|app| seed_for_screen(app, "login-filled")),
        "login-error" => ui.seed(|app| seed_for_screen(app, "login-error")),
        "project-selector" => ui.seed(|app| seed_for_screen(app, "project-selector")),
        "devices" => ui.seed(|app| seed_for_screen(app, "devices")),
        "devices-one" => ui.seed(|app| seed_for_screen(app, "devices-one")),
        "devices-five" => ui.seed(|app| seed_for_screen(app, "devices-five")),
        "devices-long" => ui.seed(|app| seed_for_screen(app, "devices-long")),
        "devices-empty" => ui.seed(|app| seed_for_screen(app, "devices-empty")),
        "devices-error" => ui.seed(|app| seed_for_screen(app, "devices-error")),
        "device-new" => ui.seed(|app| seed_for_screen(app, "device-new")),
        "device-edit" => ui.seed(|app| seed_for_screen(app, "device-edit")),
        "device-disconnect" => ui.seed(|app| seed_for_screen(app, "device-disconnect")),
        "spawn-settings" => ui.seed(|app| seed_for_screen(app, "spawn-settings")),
        "new-task" => ui.seed(|app| app.debug_open_new_task("Название новой задачи")),
        "new-task-empty" => ui.seed(|app| app.debug_open_new_task("")),
        "goals" => ui.seed(|app| seed_for_screen(app, "goals")),
        "goals-mobile" => ui.seed(|app| seed_for_screen(app, "goals")),
        "schedule" => ui.seed(|app| seed_for_screen(app, "schedule")),
        "schedule-mobile" => ui.seed(|app| seed_for_screen(app, "schedule")),
        "connections" => ui.seed(|app| seed_for_screen(app, "connections")),
        "connections-empty" => ui.seed(|app| seed_for_screen(app, "connections-empty")),
        "connections-error" => ui.seed(|app| seed_for_screen(app, "connections-error")),
        "connections-mobile" => ui.seed(|app| seed_for_screen(app, "connections")),
        "connection-register" => ui.seed(|app| seed_for_screen(app, "connection-register")),
        "connection-registered" => ui.seed(|app| seed_for_screen(app, "connection-registered")),
        "connection-delete" => ui.seed(|app| seed_for_screen(app, "connection-delete")),
        "board-detail" => ui.seed(|app| seed_for_screen(app, "board-detail")),
        "secrets" => ui.seed(|app| seed_for_screen(app, "secrets")),
        "secrets-empty" => ui.seed(|app| seed_for_screen(app, "secrets-empty")),
        "secrets-loading" => ui.seed(|app| seed_for_screen(app, "secrets-loading")),
        "secrets-error" => ui.seed(|app| seed_for_screen(app, "secrets-error")),
        "secrets-mobile" => ui.seed(|app| seed_for_screen(app, "secrets-mobile")),
        "secrets-revealed" => ui.seed(|app| seed_for_screen(app, "secrets-revealed")),
        "secrets-modal-create" => ui.seed(|app| seed_for_screen(app, "secrets-modal-create")),
        "secrets-modal-edit" => ui.seed(|app| seed_for_screen(app, "secrets-modal-edit")),
        "secrets-delete" => ui.seed(|app| seed_for_screen(app, "secrets-delete")),
        "secrets-volume" => ui.seed(|app| seed_for_screen(app, "secrets-volume")),
        "goals-board" => ui.seed(|app| {
            app.debug_seed_goals(vec![
                goal_row(1, "Довести UI до тестового контура", "open"),
                goal_row(2, "Закрыть серию жалоб на мобильный стек", "closed"),
            ]);
            app.debug_seed_board(board_rows());
        }),
        "schedule-board" => ui.seed(|app| {
            app.debug_seed_crons(vec![
                cron_row("night-check", "Ночная проверка", "daily 03:00"),
                cron_row("hourly-sync", "Часовой синк", "60m"),
            ]);
            app.debug_seed_board(board_rows());
        }),
        "long-titles" => ui.seed(|app| {
            app.debug_seed_board(vec![
                task_row(2359, LONG_TITLE, "Analys"),
                task_row(2400, LONG_TITLE, "Done"),
            ])
        }),
        other => panic!("неизвестная фикстура {other}"),
    }
}

/// Сид по умолчанию для состояния без фикстуры (`Дано состояние …`).
pub fn build_default(ui: &mut UiTest) {
    build("board", ui);
}
