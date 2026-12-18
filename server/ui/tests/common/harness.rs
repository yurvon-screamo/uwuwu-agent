use super::factories::{comment_row, task_card};
use super::inventory::seed_for_screen;
use egui::accesskit::Role;
use egui_kittest::{
    kittest::{NodeT, Queryable},
    Harness, SnapshotOptions,
};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, MutexGuard};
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

    /// Клик по точке вьюпорта, а не по центру узла с меткой (#2416):
    /// площадь карточки проекта справа от подписи обязана брать клик
    /// целиком, живой сценарий кликает только по тексту подписи.
    pub fn click_at(&mut self, pos: egui::Pos2) {
        self.harness.hover_at(pos);
        for pressed in [true, false] {
            self.harness.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            });
        }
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

    /// Документационный снимок текущего состояния в единый каталог
    /// `tests/snapshots/` (#2391, S1): один производитель на имя —
    /// общий `assert_snapshot` для cucumber-захвата и регрессионной
    /// матрицы; без адаптера — скип только вне CI (NFT-1).
    pub fn doc_snapshot(&mut self, name: &str) {
        assert_snapshot(&mut self.harness, name);
    }

    /// Шаг ввода текста (S4): фокус на поле по доступному имени, затем
    /// `type_text` (Node egui_kittest шлёт Event Text) — образец foilcap.
    pub fn type_into(&mut self, label: &str, text: &str) {
        // Подписи полей модалок — обычный регистр эталона (#2551 S6):
        // лейбл поля (Label-узел) и само поле (labelled_by) несут одно
        // имя, поэтому комбинированные get_by_label падали на дубле.
        // Поле в дереве идёт после своего лейбла — берём последний узел.
        let key = if self.harness.query_all_by_label(label).next().is_some() {
            label.to_string()
        } else {
            label.to_uppercase()
        };
        // Узел держит заимствование дерева харнеса: фокус, run() и
        // печатание — отдельными блоками с повторным запросом.
        {
            let field = self
                .harness
                .query_all_by_label(&key)
                .last()
                .unwrap_or_else(|| panic!("поле «{label}» не найдено"));
            field.focus();
        }
        self.harness.run();
        {
            let field = self
                .harness
                .query_all_by_label(&key)
                .last()
                .unwrap_or_else(|| panic!("поле «{label}» не найдено"));
            field.type_text(text);
        }
        self.settle();
        if !self.has_value(text) {
            // Fallback плана (#2391, S4): тот же узел, доступностное действие.
            if let Some(node) = self.harness.query_all_by_label(&key).last() {
                node.set_text_value_accesskit(text);
            }
            self.settle();
        }
        assert!(
            self.has_value(text),
            "ввод «{text}» не дошёл до поля «{label}» ни type_text, ни set_text_value_accesskit"
        );
    }
}

// Иголки из текста ошибок wgpu (создание адаптера/устройства на CI
// без GPU) и egui_kittest вокруг рендера: «No adapter found» и т.п.
fn is_no_adapter(msg: &str) -> bool {
    let msg = msg.to_lowercase();
    msg.contains("adapter") || msg.contains("wgpu")
}

fn snapshot_attempt(harness: &mut Harness<'static, App>, name: &str) {
    let options = SnapshotOptions::new().output_path("tests/snapshots");
    let name_owned = name.to_string();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        harness.try_snapshot_options(name_owned.clone(), &options)
    }));
    match result {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            let text = format!("{e}");
            if is_no_adapter(&text) && !ci_env() {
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
            if is_no_adapter(&text) && !ci_env() {
                eprintln!("snapshot пропущен: нет GPU-адаптера wgpu ({text})");
            } else {
                std::panic::resume_unwind(payload);
            }
        }
    }
}

/// В CI отсутствие адаптера — красный снимок, не скип (#2391, S1):
/// джоба ui ставит софтверный Vulkan (lavapipe), поэтому скип в CI
/// означал бы ложную зелень.
fn ci_env() -> bool {
    std::env::var_os("CI").is_some()
}

/// Единый производитель снимка на имя (#2391, S1): курсор убран,
/// кадр досетлен десятью шагами (markdown с длинными URL из #2397
/// доезжает по layout не с первого кадра, а число кадров до снимка
/// у cucumber-пути и регрессионной матрицы разное — без запаса
/// пиксели одного имени расходятся между путями), запись и
/// сравнение — в `tests/snapshots/`; сид перед вызовом ставит
/// вызывающий путь (захват — фикстура сценария, матрица — запись
/// инвентаря).
pub fn assert_snapshot(harness: &mut Harness<'static, App>, name: &str) {
    harness.remove_cursor();
    harness.run_steps(10);
    snapshot_attempt(harness, name);
}

static SNAPSHOT_SERIAL_LOCK: Mutex<()> = Mutex::new(());

/// Сериализация создания wgpu-устройств (#2470): параллельные потоки
/// снимковых бинарей каждый строят собственный harness, а стоковый
/// lavapipe под параллельным созданием устройств падает SIGSEGV
/// (documentation-контур последователен и зелён). Захват толерантен
/// к отравлению: красный пиксель одного теста не красит остальные
/// каскадом.
pub fn snapshot_serial_lock() -> MutexGuard<'static, ()> {
    match SNAPSHOT_SERIAL_LOCK.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Регрессионный снимок по записи инвентаря (#2391, S2): имя, размер
/// и сид — из `inventory.toml`, собственного сидирования в тестах
/// не остаётся.
pub fn run_snapshot_by_id(id: &str) {
    let _serial_guard = snapshot_serial_lock();
    let entry = super::inventory_entries()
        .into_iter()
        .find(|e| e.id == id)
        .unwrap_or_else(|| panic!("запись инвентаря не найдена: {id}"));
    let seed = entry
        .seed
        .clone()
        .unwrap_or_else(|| panic!("у записи {id} нет поля seed"));
    let (w, h) = entry
        .viewport
        .split_once('x')
        .unwrap_or_else(|| panic!("viewport записи {id} не WIDTHxHEIGHT"));
    let size = egui::vec2(
        w.parse().expect("ширина viewport"),
        h.parse().expect("высота viewport"),
    );
    let (mut harness, _inject, _mock) = build(size);
    seed_for_screen(harness.state_mut(), &seed);
    harness.check_accessibility();
    let stem = entry
        .screenshot
        .as_deref()
        .and_then(|s| s.strip_suffix(".png"))
        .unwrap_or_else(|| panic!("у записи {id} нет снимка"));
    assert_snapshot(&mut harness, stem);
}

/// Карточка с заданными постановкой и опциональным комментарием
/// (#2744, #2774): общий сид-сидер для рендер-пинов markdown в
/// `markdown_render.rs` и `soft_breaks_reference.rs` — локальные
/// копии были дословным дублем (qlty similar-code).
pub fn card_with(number: i64, title: &str, statement: &str, comment: Option<&str>) -> UiTest {
    let mut ui = UiTest::new(egui::vec2(1440.0, 1400.0));
    let s = statement.to_string();
    let c = comment.map(str::to_string);
    let title = title.to_string();
    ui.seed(move |app| {
        let mut card = task_card(number, &title);
        card.statement = s;
        card.result = "Итог.".into();
        if let Some(body) = c {
            card.comments = vec![comment_row(1, "owner", &body)];
        }
        app.debug_seed_card(card);
        app.debug_set_comment_filter("user");
    });
    ui.harness.run_steps(30);
    ui.settle();
    ui
}

/// Лейблы узлов-ссылок, содержащих `needle` (#2774): собранное
/// парсером определение даёт Link-узел с видимым текстом; общий
/// хелпер рендер-пинов markdown вместо локальных копий.
pub fn link_labels(ui: &UiTest, needle: &str) -> Vec<String> {
    ui.harness
        .query_all_by_label_contains(needle)
        .filter(|n| n.accesskit_node().role() == Role::Link)
        .filter_map(|n| n.accesskit_node().label().map(|s| s.to_string()))
        .collect()
}
