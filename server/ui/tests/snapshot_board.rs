use egui_kittest::Harness;
use uwuwu_ui::{api::Api, api::TaskCard, api::TaskRow, app::App};

fn row(number: i64, title: &str, status: &str) -> TaskRow {
    TaskRow {
        number,
        title: title.into(),
        status: status.into(),
        stage_slot: None,
        kind: Some("feature".into()),
        priority: "medium".into(),
        complexity: "regular".into(),
        depth: "full".into(),
    }
}

/// CI-раннеры без GPU: wgpu не находит адаптер („No adapter found") —
/// снапшот там не снять в принципе; честный скип с пояснением вместо
/// красного теста (#2362, падение job ui на Actions).
fn run_snapshot(size: egui::Vec2, rows: Vec<TaskRow>, name: &str, card: Option<TaskCard>) {
    let name = name.to_string();
    let run = std::panic::AssertUnwindSafe(|| {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut harness = Harness::builder()
            // Подпись «Проект» убрана по слову владельца (#2368) — у
            // комбобокса нет доступного имени, чек харнесса не нужен.
            .with_accessibility_check(false)
            .allow_missing_glyphs()
            .with_size(size)
            .build_eframe(move |cc| {
                let api = Api::new("http://127.0.0.1:1".into());
                App::new(api, tx, rx, cc)
            });
        harness.state_mut().debug_seed_board(rows);
        if let Some(card) = card {
            harness.state_mut().debug_seed_card(card);
        }
        harness.run_steps(3);
        harness.snapshot(&name);
    });
    match std::panic::catch_unwind(run) {
        Ok(()) => {}
        Err(e) => {
            let msg = e
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            if msg.contains("No adapter") {
                eprintln!("snapshot пропущен: нет GPU-адаптера wgpu ({msg})");
            } else {
                std::panic::resume_unwind(e);
            }
        }
    }
}

#[test]
fn board_empty_state_snapshot() {
    run_snapshot(
        egui::vec2(1440.0, 900.0),
        vec![
            row(1531, "Уход с GitHub-хаба: своя БД", "In Progress"),
            row(42, "Починить импорт вики", "Analys"),
        ],
        "board-empty",
        None,
    );
}

/// Мобильная ширина (#2368): группы стеком, карточки читаемы.
/// Размер 461x998 — kittest zoom по умолчанию ≠1: логические 390pt
/// на холсте 390px снапшот кропит справа, 461 даёт честную картину.
#[test]
fn board_mobile_snapshot() {
    run_snapshot(
        egui::vec2(461.0, 998.0),
        vec![
            row(
                1606,
                "Будильник фабрики: повторная доставка при умершем ходе + событийное направление (MCP Events)",
                "Analys",
            ),
            row(
                1695,
                "Постмержная проба алиасов моделей #1684: свежие сессии и каталог redmi",
                "Todo",
            ),
            row(
                2359,
                "env-gc: окружения закрытых строк с untracked-грязью молча копятся до ENOSPC хоста (инстанс #2355) — эскалация DIRTY/FOREIGN-остатков и страж диска",
                "Needs attention",
            ),
        ],
        "board-mobile",
        None,
    );
}

/// Карточка задачи (#2373): итог слева от параметров двумя столбцами,
/// постановка ниже — без дублей и пустоты.
#[test]
fn board_card_snapshot() {
    run_snapshot(
        egui::vec2(1440.0, 900.0),
        vec![],
        "board-card",
        Some(TaskCard {
            number: 2359,
            project: "uwuwu".into(),
            title:
                "env-gc: окружения закрытых строк с untracked-грязью молча копятся до ENOSPC хоста"
                    .into(),
            status: "Needs attention".into(),
            kind: Some("infrastructure".into()),
            priority: "high".into(),
            complexity: "regular".into(),
            depth: "full".into(),
            automerge: true,
            direct: false,
            branch: None,
            pr: None,
            prev_status: None,
            statement: "## Постановка\n\nПолный текст постановки задачи здесь.".into(),
            result: "Итог коротко: причина найдена, фикс описан.".into(),
            comments: vec![],
            sessions: vec![],
        }),
    );
}
