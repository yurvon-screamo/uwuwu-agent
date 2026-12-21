//! Пины каркаса лэйаута (аудит «однотипные дыры вокруг лэйаута»):
//! пороги ширины — именованные ступени `page`, карточка — только
//! `page_frame::card_frame`, текстовая кнопка — только штатный
//! `egui::Button` (`crate::button`). Исходник читается тем же
//! обходчиком, что и пины токенов (`common/source.rs`): аргумент — до
//! парной скобки, комментарии и строки не сканируются.

#[path = "common/source.rs"]
mod source;
use source::{code_only, line_of, rs_files, src_dir};

/// Пороги ширины — только именованные ступени `page` (`BP_*`, `MIN_*`):
/// сравнение ширины с числом вне модуля страницы — красное (аудит
/// P1-7). Ловит прямые формы `available_width() < 620.0`; локальная
/// переменная с чужим именем — вне поля зрения пина.
#[test]
fn width_thresholds_live_in_page() {
    const WIDTH_WORDS: [&str; 6] = ["width", "avail", "total", "inner", "viewport", "max_w"];
    let mut found = Vec::new();
    for path in rs_files(&src_dir()) {
        if path.ends_with("page.rs") || path.ends_with("page_frame.rs") {
            continue;
        }
        let code = code_only(&std::fs::read_to_string(&path).expect("исходник читается"));
        let text: String = code.iter().collect();
        for (i, line) in text.lines().enumerate() {
            let width_like = WIDTH_WORDS.iter().any(|w| line.contains(w));
            let literal = literal_after_cmp(line).is_some_and(|v| v >= 100.0);
            if width_like && literal {
                found.push(format!("{}:{}: {}", path.display(), i + 1, line.trim()));
            }
        }
    }
    assert!(
        found.is_empty(),
        "порог ширины литералом — именовать ступенью в page::\n{}",
        found.join("\n")
    );
}

/// Наибольший числовой литерал сразу после оператора сравнения в строке.
fn literal_after_cmp(line: &str) -> Option<f32> {
    let mut best: Option<f32> = None;
    for op in ["<=", ">=", "<", ">"] {
        let mut from = 0;
        while let Some(rel) = line[from..].find(op) {
            let at = from + rel + op.len();
            let token: String = line[at..]
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if let Ok(v) = token.parse::<f32>() {
                best = Some(best.map_or(v, |b| b.max(v)));
            }
            from = at;
        }
    }
    best
}

/// Ручная сборка карточки (заливка SURFACE_LOW + радиус контейнера) вне
/// `page_frame::card_frame` — рамки и поля расходятся; карточка — одна
/// точка (аудит P0-3: три одинаковых хелпера и 20 ручных фреймов).
#[test]
fn cards_go_through_card_frame() {
    let mut found = Vec::new();
    for path in rs_files(&src_dir()) {
        // card_frame определён в page_frame.rs; после разреза S9
        // тело — в page_frame/panels.rs (тот же вайтлист по месту).
        if path.ends_with("page_frame.rs") || path.ends_with("page_frame/panels.rs") {
            continue;
        }
        let code = code_only(&std::fs::read_to_string(&path).expect("исходник читается"));
        let text: String = code.iter().collect();
        let mut from = 0;
        while let Some(rel) = text[from..].find("Frame::new()") {
            let at = from + rel;
            let end = text[at..].find(".show(").map_or(text.len(), |e| at + e);
            let chain = &text[at..end];
            let container =
                chain.contains("RADIUS_CONTAINER") || chain.contains("CornerRadius::same(4)");
            if chain.contains("SURFACE_LOW") && container {
                found.push(format!(
                    "{}:{}: карточка собрана вручную",
                    path.display(),
                    line_of(&code, at)
                ));
            }
            from = at + "Frame::new()".len();
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// Кнопка — штатный `egui::Button` ([`crate::button`]): пейтер с ручным
/// хит-эреалом (`Sense::click()` + `.text(`) для текстовой кнопки
/// запрещён (аудит P1-9). Известные остатки — встроенные контролы с
/// собственной высотой 22–26 и кастомный селект экшен-блока;
/// список может только сокращаться.
#[test]
fn text_buttons_are_native() {
    let leftovers: Vec<String> = rs_files(&src_dir())
        .iter()
        .filter_map(|path| painter_text_buttons(path))
        .flatten()
        .collect();
    assert!(
        leftovers.is_empty(),
        "новая пейтерная кнопка с текстом:\n{}",
        leftovers.join("\n")
    );
}

/// Функции файла, где клик — `Sense::click()`, а текст рисует пейтер;
/// четыре поименованных остатка пропускаются.
fn painter_text_buttons(path: &std::path::Path) -> Option<Vec<String>> {
    const KNOWN: [&str; 4] = [
        "reveal_toggle_button",
        "copy_text_button",
        "logout_button",
        "reason_picker",
    ];
    let text = std::fs::read_to_string(path).ok()?;
    let (mut name, mut click, mut text_drawn) = (String::new(), false, false);
    let mut found = Vec::new();
    let judge = |name: &str, click: bool, text_drawn: bool, found: &mut Vec<String>| {
        if click && text_drawn && !KNOWN.contains(&name) {
            found.push(format!("{}: {name}", path.display()));
        }
    };
    for line in text.lines() {
        let head = line.trim_start();
        let is_fn = head.starts_with("fn ")
            || head.starts_with("pub fn ")
            || head.starts_with("pub(crate) fn ");
        if is_fn {
            judge(&name, click, text_drawn, &mut found);
            name = head
                .trim_start_matches("pub(crate) ")
                .trim_start_matches("pub ")
                .split('(')
                .next()
                .unwrap_or("")
                .trim()
                .trim_start_matches("fn ")
                .to_string();
            click = false;
            text_drawn = false;
        }
        click |= line.contains("Sense::click()");
        text_drawn |= line.contains(".text(");
    }
    judge(&name, click, text_drawn, &mut found);
    Some(found)
}
