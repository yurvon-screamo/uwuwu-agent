use egui_kittest::Harness;
use uwuwu_ui::{api::Api, app::App};

#[test]
fn board_empty_state_snapshot() {
    // CI-раннеры без GPU: wgpu не находит адаптер („No adapter found") —
    // снапшот там не снять в принципе; честный скип с пояснением вместо
    // красного теста (#2362, падение job ui на Actions).
    let run = std::panic::AssertUnwindSafe(|| {
        // API смотрит в никуда: проекты/доска пусты — проверяем empty-состояние и тему.
        let (tx, rx) = std::sync::mpsc::channel();
        let mut harness = Harness::builder()
            .allow_missing_glyphs()
            .with_size(egui::vec2(1440.0, 900.0))
            .build_eframe(move |cc| {
                let api = Api::new("http://127.0.0.1:1".into(), "test".into());
                App::new(api, tx, rx, cc)
            });
        harness.state_mut().debug_seed_board(vec![
            uwuwu_ui::api::TaskRow {
                number: 1531,
                title: "Уход с GitHub-хаба: своя БД".into(),
                status: "In Progress".into(),
                stage_slot: Some("dev".into()),
                kind: Some("feature".into()),
                priority: "medium".into(),
                complexity: "high".into(),
                depth: "full".into(),
            },
            uwuwu_ui::api::TaskRow {
                number: 42,
                title: "Починить импорт вики".into(),
                status: "Analys".into(),
                stage_slot: None,
                kind: Some("bug".into()),
                priority: "high".into(),
                complexity: "regular".into(),
                depth: "full".into(),
            },
        ]);
        harness.run_steps(3);
        harness.snapshot("board-empty");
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
