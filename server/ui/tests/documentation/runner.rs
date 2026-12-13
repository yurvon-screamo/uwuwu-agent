//! Русские Gherkin-сценарии поверх настоящего egui-приложения (#2389,
//! образец foilcap): шаги кликают по доступным именам, инъекции —
//! только ответы сервера, снимки — из сценариев в `doc_screenshots/`.

mod capture;
#[path = "../common/mod.rs"]
mod common;
mod fixtures;
mod inject;
mod steps;
mod world;

use cucumber::World as _;
use world::UiWorld;

#[tokio::main]
async fn main() {
    UiWorld::cucumber()
        .max_concurrent_scenarios(Some(1))
        .run_and_exit("tests/documentation/features")
        .await;
}

#[cucumber::given(expr = "вьюпорт {string}")]
async fn given_viewport(world: &mut UiWorld, size: String) {
    let (w, h) = size.split_once('x').expect("вьюпорт WIDTHxHEIGHT");
    world.viewport = egui::vec2(
        w.parse().expect("ширина вьюпорта"),
        h.parse().expect("высота вьюпорта"),
    );
}

#[cucumber::given(expr = "фикстура {string}")]
async fn given_fixture(world: &mut UiWorld, name: String) {
    let viewport = world.viewport;
    world.ui = Some(common::UiTest::new(viewport));
    fixtures::build(&name, world.ui());
    world.ui().settle();
    // Окно модалки сходится по высоте за несколько кадров (замер
    // натуральной высоты тела, #2370 раунд 3): клик по футеру на
    // втором кадре уходит мимо ещё плывущей кнопки.
    world.ui().harness.run_steps(8);
    world.ui().settle();
}

#[cucumber::given(expr = "состояние {string}")]
async fn given_state(world: &mut UiWorld, state: String) {
    if world.ui.is_none() {
        let viewport = world.viewport;
        world.ui = Some(common::UiTest::new(viewport));
        fixtures::build_default(world.ui());
    }
    inject::apply(&state, world.ui());
    world.ui().settle();
}

#[cucumber::when(expr = "пользователь нажимает {string}")]
async fn click_exact(world: &mut UiWorld, label: String) {
    world.ui().click_label(&label);
}

#[cucumber::when(expr = "пользователь нажимает по тексту {string}")]
async fn click_contains(world: &mut UiWorld, label: String) {
    world.ui().click_label_contains(&label);
}
