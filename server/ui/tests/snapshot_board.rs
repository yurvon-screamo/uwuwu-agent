//! Снапшоты доски (#1531, матрица #2371): десктоп и мобильная ширина.
mod common;
use common::{board_rows, run_snapshot, seed_for_screen, task_card, task_row, DESKTOP, MOBILE};

#[test]
fn board_empty_state_snapshot() {
    run_snapshot(
        DESKTOP,
        |app| app.debug_seed_board(board_rows()),
        "board-empty",
    );
}

/// Мобильная ширина (#2368): группы стеком, карточки читаемы.
/// Размер 461x998 — kittest zoom по умолчанию ≠1: логические 390pt
/// на холсте 390px снапшот кропит справа, 461 даёт честную картину.
#[test]
fn board_mobile_snapshot() {
    run_snapshot(
        MOBILE,
        |app| seed_for_screen(app, "board-mobile"),
        "board-mobile",
    );
}

/// Длинный токен без пробелов в заголовке (#2397-overflow, скрин
/// владельца): рвётся внутри карточки, за рамку не уезжает.
#[test]
fn board_long_token_snapshot() {
    run_snapshot(
        DESKTOP,
        |app| {
            app.debug_seed_board(vec![task_row(
                2399,
                "board/repo_write2w_patch_cells: DIRTY/FOREIGN-остатков-и-мусора",
                "Needs attention",
            )]);
        },
        "board-long-token",
    );
}

/// Карточка задачи (#2373): итог слева от параметров двумя столбцами,
/// постановка ниже — без дублей и пустоты.
#[test]
fn board_card_snapshot() {
    run_snapshot(
        DESKTOP,
        |app| {
            let mut card = task_card(
                2359,
                "env-gc: окружения закрытых строк с untracked-грязью молча копятся до ENOSPC хоста",
            );
            card.status = "Needs attention".into();
            card.kind = Some("infrastructure".into());
            card.priority = "high".into();
            card.branch = Some("work/task-2396-long-branch-name-bez-probelov".into());
            card.pr = Some("https://agent.uwuwu.net/wiki/Experience/cli/Stitch%20MCP%20v2%20%D0%B8%20design-%D1%81%D0%B8%D0%BD%D0%BA%20%D1%8D%D1%82%D0%B0%D0%BB%D0%BE%D0%BD%D0%BE%D0%B2%20(DESIGN_V2,%20%D0%BE%D0%B4%D0%B8%D0%BD%20Chromium)".into());
            card.statement = "## Постановка\n\nПолный текст постановки задачи здесь.".into();
            card.result = "Итог коротко: причина найдена, фикс описан.\n\n<https://example.com/wiki/Experience/cli/Stitch%20MCP%20v2%20и%20design-синк%20%D0%B4%D0%B5%D0%B7%D0%B0%D0%B9%D0%BD%D0%B0-Chromium>\n\n[https://example.com/wiki/Experience/cli/Stitch%20MCP%20v2%20и%20design-синк%20%D0%B4%D0%B5%D0%B7%D0%B0%D0%B9%D0%BD%D0%B0-Chromium](https://example.com/wiki/Experience/cli/Stitch%20MCP%20v2%20и%20design-синк%20%D0%B4%D0%B5%D0%B7%D0%B0%D0%B9%D0%BD%D0%B0-Chromium)".into();
            app.debug_seed_card(card);
        },
        "board-card",
    );
}

/// Точные заголовки со скринов владельца (#2397-overflow-4): длинные
/// токены в узких групповых колонках (~170px при окне 1200) не должны
/// уезжать за рамку карточки.
#[test]
fn board_narrow_long_titles_snapshot() {
    run_snapshot(
        egui::vec2(1200.0, 900.0),
        |app| {
            app.debug_seed_board(vec![
                task_row(
                    2359,
                    "env-gc: окружения закрытых строк с untracked-грязью молча копятся до ENOSPC хоста (инстанс #2355) — эскалация DIRTY/FOREIGN-остатков и страж диска",
                    "Needs attention",
                ),
                task_row(
                    2265,
                    "RU-интерфейс смешивает термины и единицы: «ON»/«KUN» рядом с «[онъёми]/[кунъёми], «10 МВ» рядом с «150 МБ», переводы в примерах счётных выведены одной строкой через дефисы (uwuwu#2247)",
                    "In Progress",
                ),
            ]);
        },
        "board-narrow-long-titles",
    );
}

/// NA без prev_status (#2409, скрин владельца): шапка — одна кнопка
/// «В работу», выбор стадии живёт списком в модалке причины.
#[test]
fn board_card_na_picker_snapshot() {
    run_snapshot(
        DESKTOP,
        |app| {
            let mut card = task_card(
                2359,
                "env-gc: окружения закрытых строк с untracked-грязью молча копятся до ENOSPC хоста",
            );
            card.status = "Needs attention".into();
            card.prev_status = None;
            app.debug_seed_card(card);
            app.debug_open_reason("status:", 2359, "");
        },
        "card-na-picker",
    );
}

/// Широкий экран (#2400, скрин владельца): контентная колонка растёт
/// с окном, а не островом 1024px по центру пустого пространства.
#[test]
fn board_card_wide_snapshot() {
    run_snapshot(
        egui::vec2(2560.0, 1440.0),
        |app| {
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
        },
        "board-card-wide",
    );
}
