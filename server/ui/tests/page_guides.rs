//! Направляющие базового лэйаута страниц: левый край колонки, верх
//! заголовка и правый край действия страницы — одни для всех экранов
//! на любой ширине. Замер — по прямоугольникам дерева доступности
//! (логические точки, не пиксели), поэтому контракт не зависит от GPU.
//! `page_guides_report` (ignored) печатает таблицу замеров markdown-ом.

mod common;

use common::{cron_row, goal_row, seed_for_screen, UiTest};
use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT, Queryable};
use uwuwu_ui::api::Msg;
use uwuwu_ui::app::App;

/// Телефон, планшет, граница десктопа, десктоп, широкий монитор.
const WIDTHS: [f32; 5] = [390.0, 700.0, 1024.0, 1440.0, 1920.0];
const HEIGHT: f32 = 900.0;
/// Допуск направляющих: округление раскладки до пикселя, не больше.
const TOL: f32 = 0.6;

struct Page {
    id: &'static str,
    title: &'static str,
    /// Доступное имя первичного действия шапки страницы.
    action: Option<&'static str>,
    seed: fn(&mut App),
}

fn seed_goals(app: &mut App) {
    app.debug_seed_goals(vec![goal_row(1, "Стабильный UI контура", "open")]);
}

fn seed_schedule(app: &mut App) {
    app.debug_seed_crons(vec![cron_row("nightly", "Ночной запуск", "0 3 * * *")]);
}

const PAGES: [Page; 10] = [
    Page {
        id: "projects",
        title: "Проекты",
        action: None,
        seed: |app| seed_for_screen(app, "projects"),
    },
    Page {
        id: "devices",
        title: "Устройства",
        action: Some("Подключить устройство"),
        seed: |app| seed_for_screen(app, "devices"),
    },
    Page {
        id: "connections",
        title: "OAuth клиенты",
        action: Some("＋ OAuth клиент"),
        seed: |app| seed_for_screen(app, "connections"),
    },
    Page {
        id: "experience",
        title: "Опыт",
        action: None,
        seed: |app| seed_for_screen(app, "experience-read"),
    },
    Page {
        id: "goals",
        title: "Цели",
        action: Some("＋ Цель"),
        seed: seed_goals,
    },
    Page {
        id: "schedule",
        title: "Расписание",
        action: Some("＋ Расписание"),
        seed: seed_schedule,
    },
    Page {
        id: "docs",
        title: "Документация",
        action: None,
        seed: |app| seed_for_screen(app, "docs-read"),
    },
    Page {
        id: "secrets",
        title: "Секреты",
        action: Some("Новый секрет"),
        seed: |app| seed_for_screen(app, "secrets"),
    },
    Page {
        id: "public",
        title: "Работа в uwuwu",
        action: None,
        seed: |app| seed_for_screen(app, "public-read"),
    },
    // Заголовок карточки — имя задачи (Role::Label), колонка и шапка те же.
    Page {
        id: "card",
        title: "Тестовая экосистема веб-UI по образцу foilcap",
        action: None,
        seed: |app| seed_for_screen(app, "card"),
    },
];

/// Где верх заголовка экрана обязан совпасть с остальными (левый край
/// колонки и правый край действия — на любой ширине). Осознанные
/// исключения эталонов:
/// * шапка гостя — одна строка на любой ширине (`public_docs`: h-12),
///   остальные шапки на телефоне двухстрочные (88);
/// * шапка карточки раскладывает действия по строкам, сколько бы их ни
///   было (число зависит от статуса задачи) — её высота гарантирована
///   только там, где действия влезают в одну строку (поле шапки от 700,
///   `card_top_controls`).
fn shares_top(id: &str, w: f32) -> bool {
    let mobile = w < uwuwu_ui::page::BP_MOBILE;
    match id {
        "public" => !mobile,
        "card" => !mobile && w - 2.0 * uwuwu_ui::page::gutter(w) >= 700.0,
        _ => true,
    }
}

/// Прямоугольники шапки страницы: заголовок и действие.
#[derive(Debug, Clone, Copy)]
struct Guides {
    title: egui::Rect,
    action: Option<egui::Rect>,
}

/// Прямоугольник текста-заголовка: узел роли Label — не кнопка
/// навигации или вкладка с тем же именем.
fn title_rect(t: &UiTest, text: &str) -> egui::Rect {
    t.harness
        .query_all_by_label(text)
        .find(|n| n.accesskit_node().role() == Role::Label)
        .unwrap_or_else(|| panic!("заголовок «{text}» не найден"))
        .rect()
}

impl Page {
    fn measure(&self, w: f32) -> Guides {
        let mut t = UiTest::new(egui::vec2(w, HEIGHT));
        (self.seed)(t.harness.state_mut());
        t.harness.run_steps(4);
        t.harness.check_accessibility();
        Guides {
            title: title_rect(&t, self.title),
            action: self.action.map(|a| t.harness.get_by_label(a).rect()),
        }
    }
}

fn guides_at(w: f32) -> Vec<(&'static str, Guides)> {
    PAGES.iter().map(|p| (p.id, p.measure(w))).collect()
}

fn near(w: f32, id: &'static str, what: &str, got: f32, want: f32) {
    assert!(
        (got - want).abs() <= TOL,
        "ширина {w}, экран «{id}»: {what} = {got:.2}, у остальных {want:.2}"
    );
}

/// Одни направляющие для всех экранов: колонка (левый край заголовка)
/// и верх заголовка; на десктопе действие прижато к правому краю той же
/// колонки, на телефоне стоит под заголовком у её левого края
/// (цели — исключение эталона goals_mobile: действие в строке
/// заголовка справа, #2654 S5).
#[test]
fn page_guides_are_shared_across_screens() {
    for w in WIDTHS {
        let all = guides_at(w);
        let (reference_id, reference) = all[0];
        assert!(shares_top(reference_id, w));
        for (id, g) in &all[1..] {
            // Публичный экран: контейнер от полей шапки, не общая
            // колонка (#2654 S6 по эталону public_docs) — левый край
            // заголовка у него поле шапки, не направляющая колонки.
            if *id != "public" {
                near(
                    w,
                    id,
                    "левый край заголовка",
                    g.title.left(),
                    reference.title.left(),
                );
            }
            if shares_top(id, w) {
                near(
                    w,
                    id,
                    "верх заголовка",
                    g.title.top(),
                    reference.title.top(),
                );
            }
        }
        let stacked = w < uwuwu_ui::page::BP_MOBILE;
        // Правый край действия — по странице-образцу с действием (цели).
        let goals = all
            .iter()
            .find(|(id, _)| *id == "goals")
            .expect("страница-образец «цели» в наборе")
            .1
            .action
            .unwrap_or_else(|| panic!("ширина {w}: у страницы-образца нет действия"));
        for (id, g) in &all {
            let Some(action) = g.action else { continue };
            if stacked && *id == "secrets" {
                // Секреты на мобильной: действие живёт в топбаре
                // приложения («+ Новый», #2654 S8) — правый край
                // у колонки, над заголовком страницы.
                near(w, id, "правый край действия", action.right(), goals.right());
                assert!(
                    action.bottom() <= g.title.top(),
                    "ширина {w}, экран «{id}»: действие топбара ниже заголовка страницы"
                );
            } else if stacked && *id == "goals" {
                // Цели на мобильной: действие в строке заголовка
                // справа (эталон goals_mobile, #2654 S5) — правый
                // край у колонки, верх — на линии заголовка.
                near(w, id, "правый край действия", action.right(), goals.right());
                assert!(
                    action.top() < g.title.bottom(),
                    "ширина {w}, экран «{id}»: действие уехало под заголовок"
                );
            } else if stacked {
                near(
                    w,
                    id,
                    "левый край действия",
                    action.left(),
                    reference.title.left(),
                );
                assert!(
                    action.top() >= g.title.bottom(),
                    "ширина {w}, экран «{id}»: действие наезжает на заголовок"
                );
            } else {
                near(w, id, "правый край действия", action.right(), goals.right());
            }
        }
    }
}

/// Колонка никогда не липнет к краям окна и не выходит за него:
/// левый край не уже телефонного поля, правый — внутри окна на всём
/// диапазоне ширин, для страницы каждого типа шапки.
#[test]
fn page_column_keeps_gutters_at_every_width() {
    let min_gutter = uwuwu_ui::page::gutter(0.0);
    let mut w = 280.0;
    while w <= 2600.0 {
        for p in PAGES
            .iter()
            .filter(|p| matches!(p.id, "projects" | "goals" | "public"))
        {
            let g = p.measure(w);
            assert!(
                g.title.left() >= min_gutter - TOL,
                "ширина {w:.0}, экран «{}»: колонка липнет к левому краю ({:.2})",
                p.id,
                g.title.left()
            );
            let right = g.action.map_or(g.title.right(), |a| a.right());
            assert!(
                right <= w - min_gutter + TOL,
                "ширина {w:.0}, экран «{}»: колонка выходит за правый край ({right:.2})",
                p.id
            );
        }
        w += 37.0;
    }
}

/// Таблица замеров markdown-ом (до/после для отчёта):
/// `cargo test --test page_guides page_guides_report -- --ignored --nocapture`.
#[test]
#[ignore]
fn page_guides_report() {
    println!("\n| экран | ширина | заголовок left | заголовок top | действие right |");
    println!("| --- | --- | --- | --- | --- |");
    for w in WIDTHS {
        for (id, g) in guides_at(w) {
            let action = g
                .action
                .map_or("—".to_string(), |a| format!("{:.1}", a.right()));
            println!(
                "| {id} | {w:.0} | {:.1} | {:.1} | {action} |",
                g.title.left(),
                g.title.top()
            );
        }
    }
}

/// Матрица снимков направляющих (ignored): каждая страница на пяти
/// ширинах при 1 и 2 пикселях на точку — доказательство «до/после»
/// для отчёта. Каталог выдачи — `UWUWU_GUIDES_OUT`; без него скип.
/// Запуск (только этот тест: режим записи перезаписал бы снимки
/// остальных): `UWUWU_GUIDES_OUT=<dir> UPDATE_SNAPSHOTS=1 cargo test
/// --test page_guides page_guides_matrix -- --ignored --nocapture`.
#[test]
#[ignore]
fn page_guides_matrix() {
    let Ok(out) = std::env::var("UWUWU_GUIDES_OUT") else {
        eprintln!("UWUWU_GUIDES_OUT не задан — матрица не снята");
        return;
    };
    let _serial = common::snapshot_serial_lock();
    let mut shots = Vec::new();
    for p in &PAGES {
        shots.push((p.id, p.seed));
    }
    shots.push(("board", |app: &mut App| seed_for_screen(app, "board")));
    shots.push(("card", |app: &mut App| seed_for_screen(app, "card")));
    for dpr in [1.0, 2.0] {
        for w in WIDTHS {
            for (id, seed) in &shots {
                let mut harness = build_dpr(egui::vec2(w, HEIGHT), dpr);
                seed(harness.state_mut());
                harness.check_accessibility();
                harness.remove_cursor();
                harness.run_steps(10);
                let options = egui_kittest::SnapshotOptions::new().output_path(&out);
                let name = format!("{id}-{}@{dpr}x", w as u32);
                harness
                    .try_snapshot_options(name.clone(), &options)
                    .unwrap_or_else(|e| panic!("снимок {name}: {e}"));
            }
        }
    }
}

/// Харнесс с заданными пикселями на точку (логическая раскладка от
/// DPR не зависит — матрица это и проверяет глазами).
fn build_dpr(size: egui::Vec2, dpr: f32) -> egui_kittest::Harness<'static, App> {
    let (api, _mock) = uwuwu_ui::api::Api::debug_mock();
    let (tx, rx) = std::sync::mpsc::channel::<Msg>();
    egui_kittest::Harness::builder()
        .with_accessibility_check(true)
        .allow_missing_glyphs()
        .with_size(size)
        .with_pixels_per_point(dpr)
        .build_eframe(move |cc| App::new(api, tx, rx, cc))
}
