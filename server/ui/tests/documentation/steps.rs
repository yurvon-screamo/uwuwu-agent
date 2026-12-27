//! Шаги-проверки (Then) cucumber-контура #2389.

use super::world::UiWorld;
use egui_kittest::kittest::Queryable;

fn rect_first(world: &mut UiWorld, text: &str) -> egui::Rect {
    // query_all берёт первое совпадение: заголовок цели дублируется
    // лейблом кнопки «Редактировать цель», get_by_* на этом паникует.
    world
        .ui()
        .harness
        .query_all_by_label_contains(text)
        .next()
        .unwrap_or_else(|| panic!("не видно: {text}"))
        .rect()
}

#[cucumber::then(expr = "на экране видно {string}")]
async fn visible(world: &mut UiWorld, text: String) {
    let rect = rect_first(world, &text);
    let viewport = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), world.viewport);
    let inside = rect.intersect(viewport);
    assert!(
        inside.width() > 0.0 && inside.height() > 0.0,
        "{text} вне вьюпорта"
    );
}

/// Прокрутка ленты карточки к тексту (комментарии/постановка ниже
/// фолда в дизайне #2370): сценарий сначала снимает снимок верха.
#[cucumber::when(expr = "прокрутить к тексту {string}")]
async fn scroll_to_text(world: &mut UiWorld, text: String) {
    let node = world
        .ui()
        .harness
        .query_all_by_label_contains(&text)
        .next()
        .unwrap_or_else(|| panic!("не видно: {text}"));
    node.scroll_to_me();
    // Плавная прокрутка ScrollArea доезжает за несколько кадров.
    world.ui().harness.run_steps(60);
    world.ui().settle();
}

#[cucumber::then(expr = "на экране не видно {string}")]
async fn not_visible(world: &mut UiWorld, text: String) {
    assert!(
        !world.ui().has_label_contains(&text),
        "видно то, чего быть не должно: {text}"
    );
}

#[cucumber::then(expr = "на экране нет точной метки {string}")]
async fn not_exact_label(world: &mut UiWorld, text: String) {
    assert!(
        !world.ui().has_label(&text),
        "есть точная метка, которой быть не должно: {text}"
    );
}

/// Ввод текста в поле по доступному имени (#2391, S4): фокус, затем
/// `type_text` (Node egui_kittest шлёт Event Text) — образец foilcap.
#[cucumber::when(expr = "пользователь вводит {string} в поле {string}")]
async fn type_into_field(world: &mut UiWorld, text: String, label: String) {
    world.ui().type_into(&label, &text);
}

#[cucumber::then(expr = "сервер получил запрос {string} {string} с полем {string} равным {string}")]
async fn request_field_equals(
    world: &mut UiWorld,
    method: String,
    path: String,
    key: String,
    value: String,
) {
    let req = world
        .ui()
        .requests()
        .into_iter()
        .find(|r| r.method == method && r.path == path)
        .unwrap_or_else(|| panic!("запрос {method} {path} не записан моком"));
    let got = req.body.get(&key);
    let ok = got.and_then(|v| v.as_str()).is_some_and(|s| s == value)
        || got.is_some_and(|v| matches!(v, serde_json::Value::Bool(b) if b.to_string() == value));
    assert!(
        ok,
        "поле {key} запроса {method} {path}: {got:?} != {value:?}"
    );
}

/// Paste файла из буфера (#2374): тот же канал Msg, что боевой
/// paste-слушатель wasm-транспорта.
#[cucumber::when(expr = "пользователь вставляет файл {string} из буфера")]
async fn paste_file(world: &mut UiWorld, name: String) {
    world.ui().inject(uwuwu_ui::api::Msg::AttachFile {
        name,
        bytes: vec![0x89, b'P', b'N', b'G'],
    });
    world.ui().settle();
}

/// Ответ сервера на загрузку вложения (#2374): квитанция, которую
/// боевой upload-fetch кладёт в AttachDone.
#[cucumber::when(
    expr = "сервер отвечает на загрузку вложения {string} с именем {string} для поля {string}"
)]
async fn attach_done(world: &mut UiWorld, id: String, name: String, field: String) {
    let field_key: &'static str = match field.as_str() {
        "comment" => "comment",
        "new_statement" => "new_statement",
        "new_result" => "new_result",
        "goal_body" => "goal_body",
        "cron_body" => "cron_body",
        "reason" => "reason",
        other => panic!("неизвестное attach-поле {other}"),
    };
    // Токен 1: paste-шаг сценария — первая загрузка свежего App.
    world.ui().inject(uwuwu_ui::api::Msg::AttachDone {
        token: 1,
        field: field_key,
        name: name.clone(),
        result: Ok(uwuwu_ui::api::AttachReceipt {
            url: format!("https://example.test/attachments/{id}"),
            id,
            filename: name,
        }),
    });
    world.ui().settle();
}

#[cucumber::then(
    expr = "сервер получил запрос {string} {string} с полем {string} содержащим {string}"
)]
async fn request_field_contains(
    world: &mut UiWorld,
    method: String,
    path: String,
    key: String,
    value: String,
) {
    let req = world
        .ui()
        .requests()
        .into_iter()
        .find(|r| r.method == method && r.path == path)
        .unwrap_or_else(|| panic!("запрос {method} {path} не записан моком"));
    let got = req.body.get(&key);
    let ok = got
        .and_then(|v| v.as_str())
        .is_some_and(|s| s.contains(&value))
        || got
            .and_then(|v| v.as_array())
            .is_some_and(|a| a.iter().any(|v| v.as_str().is_some_and(|s| s == value)));
    assert!(
        ok,
        "поле {key} запроса {method} {path}: {got:?} не содержит {value:?}"
    );
}

#[cucumber::then(expr = "сервер получил запрос {string} {string}")]
async fn request_method_path(world: &mut UiWorld, method: String, path: String) {
    let needle = format!("{method} {path}");
    let paths = world.ui().request_paths();
    assert!(
        paths.iter().any(|p| p == &needle),
        "нет запроса {needle}: {paths:?}"
    );
}

#[cucumber::then(expr = "значение поля равно {string}")]
async fn value_equals(world: &mut UiWorld, text: String) {
    assert!(world.ui().has_value(&text), "нет значения поля: {text}");
}

#[cucumber::then(expr = "на экране нет поля ввода")]
async fn no_text_input(world: &mut UiWorld) {
    assert!(
        !world.ui().has_role(egui::accesskit::Role::TextInput),
        "текстового ввода быть не должно"
    );
}

#[cucumber::then(expr = "сделан снимок {string}")]
async fn snapshot(world: &mut UiWorld, name: String) {
    crate::capture::capture(world, &name);
}

#[cucumber::then(expr = "сервер получил запрос {string}")]
async fn request_seen(world: &mut UiWorld, path: String) {
    let paths = world.ui().request_paths();
    assert!(
        paths.iter().any(|p| p == &path),
        "нет запроса {path}: {paths:?}"
    );
}

#[cucumber::then(expr = "сервер получил ровно один запрос {string}")]
async fn request_exactly_one(world: &mut UiWorld, path: String) {
    assert_eq!(world.ui().request_paths(), vec![path]);
}

#[cucumber::then(expr = "сервер не получил запросов")]
async fn no_requests(world: &mut UiWorld) {
    assert!(
        world.ui().request_paths().is_empty(),
        "запросы ушли: {:?}",
        world.ui().request_paths()
    );
}

#[cucumber::then(expr = "сервер получил запросы обновления")]
async fn request_refresh(world: &mut UiWorld) {
    assert_eq!(
        world.ui().request_paths(),
        vec![
            "GET /api/projects/uwuwu/board".to_string(),
            "GET /api/projects/uwuwu/goals".to_string(),
            "GET /api/crons?project=uwuwu".to_string(),
            "GET /api/tasks/2371".to_string(),
        ]
    );
}

#[cucumber::then(expr = "запрос создания задачи с названием {string}")]
async fn create_request(world: &mut UiWorld, title: String) {
    let post = world
        .ui()
        .requests()
        .into_iter()
        .find(|r| r.method == "POST" && r.path == "/api/projects/uwuwu/tasks")
        .expect("POST создания задачи записан моком");
    assert_eq!(post.body["title"], title);
}

#[cucumber::then("запрос закрытия отправлен без причины")]
async fn close_without_reason(world: &mut UiWorld) {
    let post = world
        .ui()
        .requests()
        .into_iter()
        .find(|r| r.method == "POST" && r.path == "/api/tasks/2371/close")
        .expect("POST закрытия записан моком");
    assert_eq!(post.body["reason"], "", "причина пустая, модалки нет");
}

#[cucumber::then(expr = "заголовок {string} внутри вьюпорта")]
async fn title_inside_viewport(world: &mut UiWorld, text: String) {
    let rect = rect_first(world, &text);
    assert!(
        rect.right() <= world.viewport.x + 1.0 && rect.left() >= -1.0,
        "«{text}» вне вьюпорта: right={} width={}",
        rect.right(),
        world.viewport.x
    );
}

#[cucumber::then("заголовки групп идут сверху вниз")]
async fn groups_top_down(world: &mut UiWorld) {
    let headers = [
        "Черновики",
        "Аналитика",
        "На паузе",
        "К выполнению",
        "В работе",
        // Точка опасности — пейтер-кружок 6px (#2531 S3), не глиф в тексте.
        "Требует внимания",
        "Готово",
    ];
    let tops: Vec<f32> = headers
        .iter()
        .map(|h| world.ui().rect_label(h).top())
        .collect();
    for w in tops.windows(2) {
        assert!(w[1] > w[0], "заголовки групп сверху вниз: {tops:?}");
    }
}

#[cucumber::then("длинный заголовок внутри своей колонки")]
async fn long_title_inside_column(world: &mut UiWorld) {
    let ui = world.ui();
    let titles: Vec<egui::Rect> = ui
        .harness
        .query_all_by_label_contains("окружения закрытых строк")
        .map(|n| n.rect())
        .collect();
    assert_eq!(titles.len(), 2, "обе длинные карточки в дереве");
    let next_left = ui.rect_label("На паузе").left();
    let first = titles
        .iter()
        .min_by(|a, b| a.left().total_cmp(&b.left()))
        .unwrap();
    assert!(
        first.right() <= next_left + 1.0,
        "заголовок правее следующей колонки"
    );
    let last = titles
        .iter()
        .max_by(|a, b| a.left().total_cmp(&b.left()))
        .unwrap();
    assert!(
        last.right() <= world.viewport.x + 1.0,
        "последняя колонка вне вьюпорта"
    );
}
