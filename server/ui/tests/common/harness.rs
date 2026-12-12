use super::inventory::{seed_for_screen, DocScreen};
use egui_kittest::{kittest::Queryable, Harness, SnapshotOptions};
use std::sync::mpsc::{channel, Sender};
use uwuwu_ui::{
    api::{Api, MockHandle, Msg},
    app::App,
};

fn build(size: egui::Vec2) -> (Harness<'static, App>, Sender<Msg>, MockHandle) {
    let (api, mock) = Api::debug_mock();
    let (tx, rx) = channel::<Msg>();
    let inject = tx.clone();
    let harness = Harness::builder()
        .with_accessibility_check(true)
        .allow_missing_glyphs()
        .with_size(size)
        .build_eframe(move |cc| App::new(api, tx, rx, cc));
    (harness, inject, mock)
}

/// Логический харнесс (#2371): без рендера и снапшота.
pub struct UiTest {
    pub harness: Harness<'static, App>,
    inject: Sender<Msg>,
    mock: MockHandle,
}

impl UiTest {
    pub fn new(size: egui::Vec2) -> Self {
        let (harness, inject, mock) = build(size);
        Self {
            harness,
            inject,
            mock,
        }
    }

    /// Сид состояния; запись мока после сидирования чистится, чтобы
    /// ассертить только действие пользователя.
    pub fn seed(&mut self, f: impl FnOnce(&mut App)) {
        f(self.harness.state_mut());
        self.mock.clear();
    }

    /// Несколько кадров + accessibility-чек (включён политикой плана).
    pub fn settle(&mut self) {
        self.harness.run_steps(2);
        self.harness.check_accessibility();
    }

    /// Инъекция серверного ответа в канал `Msg` (серверная половина мока).
    pub fn inject(&self, msg: Msg) {
        self.inject.send(msg).expect("канал жив");
    }

    pub fn click_label(&mut self, label: &str) {
        self.harness.get_by_label(label).click();
        self.settle();
    }

    pub fn click_label_contains(&mut self, label: &str) {
        self.harness.get_by_label_contains(label).click();
        self.settle();
    }

    // query_by_* у kittest паникует при нескольких совпадениях —
    // запросы наличия идут через query_all и берут только первое.
    pub fn has_label(&self, label: &str) -> bool {
        self.harness.query_all_by_label(label).next().is_some()
    }

    pub fn has_label_contains(&self, label: &str) -> bool {
        self.harness
            .query_all_by_label_contains(label)
            .next()
            .is_some()
    }

    pub fn has_role(&self, role: egui::accesskit::Role) -> bool {
        self.harness.query_all_by_role(role).next().is_some()
    }

    pub fn has_value(&self, value: &str) -> bool {
        self.harness.query_all_by_value(value).next().is_some()
    }

    pub fn rect_label(&self, label: &str) -> egui::Rect {
        self.harness.get_by_label(label).rect()
    }

    pub fn rect_contains(&self, label: &str) -> egui::Rect {
        self.harness.get_by_label_contains(label).rect()
    }

    /// Записанные запросы мока как «METHOD path».
    pub fn request_paths(&self) -> Vec<String> {
        self.mock
            .requests()
            .iter()
            .map(|r| format!("{} {}", r.method, r.path))
            .collect()
    }

    pub fn requests(&self) -> Vec<uwuwu_ui::api::MockRequest> {
        self.mock.requests()
    }

    pub fn clear_requests(&self) {
        self.mock.clear();
    }

    /// Документационный снимок текущего состояния в `tests/doc_screenshots/`
    /// (cucumber-контур #2389): курсор убран, кадр досетлен, без адаптера —
    /// честный скип вокруг вызова снапшота (NFT-1).
    pub fn doc_snapshot(&mut self, name: &str) {
        self.harness.remove_cursor();
        self.harness.run_steps(2);
        let options = SnapshotOptions::new().output_path("tests/doc_screenshots");
        snapshot_attempt(&mut self.harness, name, Some(&options));
    }
}

// Иголки из текста ошибок wgpu (создание адаптера/устройства на CI
// без GPU) и egui_kittest вокруг рендера: «No adapter found» и т.п.
fn is_no_adapter(msg: &str) -> bool {
    let msg = msg.to_lowercase();
    msg.contains("adapter") || msg.contains("wgpu")
}

fn snapshot_attempt(
    harness: &mut Harness<'static, App>,
    name: &str,
    options: Option<&SnapshotOptions>,
) {
    let name_owned = name.to_string();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match options {
        Some(opts) => harness.try_snapshot_options(name_owned.clone(), opts),
        None => harness.try_snapshot(name_owned.clone()),
    }));
    match result {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            let text = format!("{e}");
            if is_no_adapter(&text) {
                eprintln!("snapshot пропущен: нет GPU-адаптера wgpu ({text})");
            } else {
                panic!("snapshot {name} failed: {e}");
            }
        }
        Err(payload) => {
            let text = payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            if is_no_adapter(&text) {
                eprintln!("snapshot пропущен: нет GPU-адаптера wgpu ({text})");
            } else {
                std::panic::resume_unwind(payload);
            }
        }
    }
}

/// Снапшот матрицы: скип без адаптера — только вокруг вызова снапшота;
/// сидирование и шаги выполняются всегда.
pub fn run_snapshot(size: egui::Vec2, seed: impl FnOnce(&mut App), name: &str) {
    let (mut harness, _inject, _mock) = build(size);
    seed(harness.state_mut());
    harness.run_steps(3);
    snapshot_attempt(&mut harness, name, None);
}

/// Захват документационного PNG экрана из инвентаря в `tests/doc_screenshots/`.
pub fn capture_doc(screen: &DocScreen) {
    let (mut harness, _inject, _mock) = build(screen.size);
    seed_for_screen(harness.state_mut(), screen.screen);
    harness.run_steps(3);
    harness.check_accessibility();
    let options = SnapshotOptions::new().output_path("tests/doc_screenshots");
    snapshot_attempt(&mut harness, screen.name, Some(&options));
}
