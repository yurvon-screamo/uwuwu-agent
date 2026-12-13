use super::factories::{board_rows, comment_row, cron_row, goal_row, task_card, task_row};
use uwuwu_ui::app::App;

/// Сид экрана по имени из инвентаря — общий для снапшотов и захвата
/// (#2391, S2: константа DOC_SCREENS удалена, единственный источник —
/// `inventory.toml`; имя сида — поле `seed` записи).
pub fn seed_for_screen(app: &mut App, screen: &str) {
    match screen {
        "board" => app.debug_seed_board(board_rows()),
        "board-mobile" => app.debug_seed_board(vec![
            task_row(
                1606,
                "Будильник фабрики: повторная доставка при умершем ходе + событийное направление (MCP Events)",
                "Analys",
            ),
            task_row(
                1695,
                "Постмержная проба алиасов моделей #1684: свежие сессии и каталог redmi",
                "Todo",
            ),
            task_row(
                2359,
                "env-gc: окружения закрытых строк с untracked-грязью молча копятся до ENOSPC хоста (инстанс #2355) — эскалация DIRTY/FOREIGN-остатков и страж диска",
                "Needs attention",
            ),
        ]),
        "card" => {
            let mut card = task_card(2371, "Тестовая экосистема веб-UI по образцу foilcap");
            card.statement = "Собрать контур UI-тестов: снапшоты, клики, defect-batch.".into();
            card.result = "Контур собран и зелёный в CI.".into();
            card.comments = vec![comment_row(1, "developer", "Первый комментарий в карточке.")];
            app.debug_seed_card(card);
        }
        "board-card" => {
            let mut card = task_card(
                2359,
                "env-gc: окружения закрытых строк с untracked-грязью молча копятся до ENOSPC хоста",
            );
            card.status = "Needs attention".into();
            card.kind = Some("infrastructure".into());
            card.priority = "high".into();
            card.statement = "## Постановка\n\nПолный текст постановки задачи здесь.".into();
            card.result = "Итог коротко: причина найдена, фикс описан.".into();
            app.debug_seed_card(card);
        }
        "new-task" => app.debug_open_new_task("Название новой задачи"),
        "goal-new" => app.debug_open_new_goal(),
        "cron-new" => app.debug_open_new_cron(),
        "reason-delete" => app.debug_open_reason(
            "delete",
            2371,
            "Дублирует закрытую строку, причина указана владельцем.",
        ),
        "goals" => app.debug_seed_goals(vec![
            goal_row(1, "Довести UI до тестового контура", "open"),
            goal_row(2, "Закрыть серию жалоб на мобильный стек", "closed"),
        ]),
        "schedule" => app.debug_seed_crons(vec![
            cron_row("night-check", "Ночная проверка", "daily 03:00"),
            cron_row("hourly-sync", "Часовой синк", "60m"),
        ]),
        "board-detail" => app.debug_seed_detail(board_rows(), true),
        other => panic!("неизвестный экран инвентаря: {other}"),
    }
}
