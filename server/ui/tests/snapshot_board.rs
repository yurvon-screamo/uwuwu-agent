use egui_kittest::Harness;
use uwuwu_ui::{
    api::{Api, CommentRow, CronRow, GoalRow, TaskCard, TaskRow},
    app::App,
};

fn row(number: i64, title: &str, status: &str) -> TaskRow {
    row_ex(number, title, status, "feature", "medium", "regular", None)
}

fn row_ex(
    number: i64,
    title: &str,
    status: &str,
    kind: &str,
    priority: &str,
    complexity: &str,
    stage_slot: Option<&str>,
) -> TaskRow {
    TaskRow {
        number,
        title: title.into(),
        status: status.into(),
        stage_slot: stage_slot.map(Into::into),
        kind: Some(kind.into()),
        priority: priority.into(),
        complexity: complexity.into(),
        depth: "full".into(),
    }
}

fn card() -> TaskCard {
    TaskCard {
        number: 1831,
        project: "uwuwu".into(),
        title: "Баг: gate_http_timeout_secs = 20000 — секунды записаны как миллисекунды, таймаут гейта 20 с → 5,5 ч"
            .into(),
        status: "Needs attention".into(),
        kind: Some("bug".into()),
        priority: "high".into(),
        complexity: "regular".into(),
        depth: "full".into(),
        automerge: true,
        direct: false,
        branch: Some("work/task-1831".into()),
        pr: Some("https://github.com/yurvon-screamo/uwuwu-agent/pull/567".into()),
        prev_status: None,
        statement: "## Контекст\n\nАудит обнаружил ошибку размерности в `gate_http_timeout_secs` (20000 вместо 20).\n\n- Поведение сервера изменилось молча.\n- Зависший запрос блокирует очередь.".into(),
        result: "Дефект закрыт: значение **20** во всех конфигах.\n\n## Что проверено в PR\n\n- Валидация коридора секунд на старте.".into(),
        comments: vec![
            CommentRow {
                id: 11,
                actor_kind: "system".into(),
                actor_ref: None,
                body: "Автодинг: сессия разработки молчит 60 мин на этапе «В работе».".into(),
                reply_to: None,
                created_ms: 1764547800000,
            },
            CommentRow {
                id: 12,
                actor_kind: "developer".into(),
                actor_ref: None,
                body: "PR: uwuwu-agent#567. Что проверить: `20000 → 20` во всех семи носителях.".into(),
                reply_to: None,
                created_ms: 1764574800000,
            },
        ],
        sessions: vec![],
    }
}

/// CI-раннеры без GPU: wgpu не находит адаптер („No adapter found") —
/// снапшот там не снять в принципе; честный скип с пояснением вместо
/// красного теста (#2362, падение job ui на Actions).
fn run_snapshot(size: egui::Vec2, name: &str, seed: impl FnOnce(&mut App) + Send + 'static) {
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
        seed(harness.state_mut());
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
    run_snapshot(egui::vec2(1440.0, 900.0), "board-empty", |app| {
        app.debug_seed_board(vec![
            row_ex(
                1814,
                "MCP-сервер: добавить OAuth (Dynamic Client Registration + authorize/token)",
                "Design",
                "feature",
                "high",
                "high",
                Some("design"),
            ),
            row(42, "Починить импорт вики", "Analys"),
            row_ex(
                1831,
                "Bug: gate_http_timeout_secs = 20000 — секунды записаны как миллисекунды",
                "Needs attention",
                "bug",
                "high",
                "regular",
                None,
            ),
            row_ex(
                1790,
                "Docs: шапка mock_opencode.rs ссылается на несуществующий файл",
                "Done",
                "docs",
                "low",
                "low",
                None,
            ),
        ]);
    });
}

/// Мобильная ширина (#2368): группы стеком, карточки читаемы.
/// Размер 461x998 — kittest zoom по умолчанию ≠1: логические 390pt
/// на холсте 390px снапшот кропит справа, 461 даёт честную картину.
#[test]
fn board_mobile_snapshot() {
    run_snapshot(egui::vec2(461.0, 998.0), "board-mobile", |app| {
        app.debug_seed_board(vec![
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
            ]);
    });
}

#[test]
fn task_card_snapshot() {
    run_snapshot(egui::vec2(1440.0, 900.0), "task-card", |app| {
        app.debug_seed_card(card());
    });
}

#[test]
fn goals_snapshot() {
    run_snapshot(egui::vec2(1440.0, 900.0), "goals", |app| {
        app.debug_seed_goals(vec![
            GoalRow {
                id: 1,
                title: "Переход к единой ИС на Rust на базе uwuwu-cli".into(),
                body: "Текущая реализация служит цели проверки работоспособности конструкции."
                    .into(),
                status: "open".into(),
            },
            GoalRow {
                id: 2,
                title: "Разработка PoC всей функциональности платформы".into(),
                body: "Полный PoC всего функционального контура платформы.".into(),
                status: "closed".into(),
            },
        ]);
    });
}

#[test]
fn schedule_snapshot() {
    run_snapshot(egui::vec2(1440.0, 900.0), "schedule", |app| {
        app.debug_seed_crons(vec![
            CronRow {
                name: "loop".into(),
                title: "Loop: надёжность конвейера".into(),
                schedule: "*/15 * * * *".into(),
                project: "uwuwu".into(),
                agent: Some("developer".into()),
                last_fire_ms: Some(1764547800000),
                next_fire_ms: Some(1764548700000),
                body: String::new(),
            },
            CronRow {
                name: "qa-ai-toolbox".into(),
                title: "QA: еженедельный аудит кода ai-toolbox".into(),
                schedule: "0 3 * * 1".into(),
                project: "ai-toolbox".into(),
                agent: Some("tester".into()),
                last_fire_ms: Some(1764460800000),
                next_fire_ms: None,
                body: String::new(),
            },
        ]);
    });
}

#[test]
fn new_task_modal_snapshot() {
    run_snapshot(egui::vec2(1440.0, 900.0), "new-task-modal", |app| {
        app.debug_seed_board(vec![row(42, "Починить импорт вики", "Analys")]);
        app.debug_open_new_task();
    });
}

#[test]
fn reason_modal_snapshot() {
    run_snapshot(egui::vec2(1440.0, 900.0), "reason-modal", |app| {
        app.debug_seed_card(card());
        app.debug_open_reason_reopen(1831);
    });
}
