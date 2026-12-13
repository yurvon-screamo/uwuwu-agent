use super::factories::{board_rows, comment_row, cron_row, goal_row, task_card, task_row};
use super::DESKTOP;
use super::MOBILE;
use uwuwu_ui::app::App;

pub struct DocScreen {
    pub name: &'static str,
    pub caption: &'static str,
    pub size: egui::Vec2,
    pub screen: &'static str,
}

pub const DOC_SCREENS: &[DocScreen] = &[
    DocScreen {
        name: "board-empty",
        caption: "Доска проекта: группы задач и счётчики",
        size: DESKTOP,
        screen: "board",
    },
    DocScreen {
        name: "board-mobile",
        caption: "Доска на мобильной ширине: группы стеком",
        size: MOBILE,
        screen: "board-mobile",
    },
    DocScreen {
        name: "card-desktop",
        caption: "Карточка задачи: параметры, постановка и комментарии",
        size: DESKTOP,
        screen: "card",
    },
    DocScreen {
        name: "card-mobile",
        caption: "Карточка задачи на мобильной ширине",
        size: MOBILE,
        screen: "card",
    },
    DocScreen {
        name: "new-task-modal",
        caption: "Модалка новой задачи",
        size: DESKTOP,
        screen: "new-task",
    },
    DocScreen {
        name: "goals-desktop",
        caption: "Вкладка «Цели»: открытая и достигнутая цели",
        size: DESKTOP,
        screen: "goals",
    },
    DocScreen {
        name: "schedule-desktop",
        caption: "Вкладка «Расписание»: кроны проекта",
        size: DESKTOP,
        screen: "schedule",
    },
    DocScreen {
        name: "board-detail",
        caption: "Детальный вид: «В работе» подколонками по статусам",
        size: DESKTOP,
        screen: "board-detail",
    },
];

/// Сид экрана по имени из инвентаря — общий для снапшотов и захвата.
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
        "card-comments" => {
            // Каналы комментариев (#2399): юзерский отдельно, пара
            // разработчик+ревьюер кода — в одной вкладке «Разработка».
            let mut card = task_card(2399, "Комментарии задачи по каналам");
            card.statement = "Каналы: юзерский отдельно, пары исполнитель+ревьювер.".into();
            card.result = "Контур каналов собран.".into();
            card.comments = vec![
                comment_row(1, "owner", "Вопрос владельца по задаче."),
                comment_row(2, "developer", "Отчёт исполнителя владельцу."),
                comment_row(3, "code-quality-reviewer", "Вердикт ревьюера кода."),
                comment_row(4, "tester", "Отчёт тестировщика."),
            ];
            app.debug_seed_card(card);
        }
        "new-task" => app.debug_open_new_task("Название новой задачи"),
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
