//! Пин токенов макета (аудит лэйаута, P0-1/P0-2 и типографика): в `src/`
//! нет сырых чисел в носителях отступов, радиусов, кеглей и зазоров
//! стека — только ступени `theme::scale`. Число — аргумент носителя,
//! начинающийся с цифры (ноль — выключенный зазор, не ступень).
//! Внесеточное значение проходит пин только поименованной константой
//! роли у места применения. Комментарии и строковые литералы не
//! сканируются; аргумент читается до парной скобки, а не по строке —
//! перенос rustfmt пин не ломает.

#[path = "common/source.rs"]
mod source;
use source::{rs_files, src_dir};

/// Исходник без комментариев и содержимого строковых и символьных
/// литералов: та же длина и те же переводы строк — номера строк
/// сохраняются.
fn code_only(src: &str) -> Vec<char> {
    let c: Vec<char> = src.chars().collect();
    let mut out = c.clone();
    let mut i = 0;
    while i < c.len() {
        let start = i;
        let pair = |i: usize, a: char, b: char| c.get(i) == Some(&a) && c.get(i + 1) == Some(&b);
        if pair(i, '/', '/') {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
        } else if pair(i, '/', '*') {
            i += 2;
            let mut depth = 1;
            while i < c.len() && depth > 0 {
                if pair(i, '/', '*') {
                    depth += 1;
                    i += 2;
                } else if pair(i, '*', '/') {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
        } else if c[i] == '"' {
            i += 1;
            while i < c.len() && c[i] != '"' {
                i += if c[i] == '\\' { 2 } else { 1 };
            }
            i += 1;
        } else if c[i] == '\'' && (c.get(i + 1) == Some(&'\\') || c.get(i + 2) == Some(&'\'')) {
            i += 3;
            while i < c.len() && c[i - 1] != '\'' {
                i += 1;
            }
        } else {
            i += 1;
            continue;
        }
        for slot in out.iter_mut().take(i).skip(start) {
            if *slot != '\n' {
                *slot = ' ';
            }
        }
    }
    out
}

fn is_number(code: &[char], span: (usize, usize)) -> bool {
    let text: String = code[span.0..span.1]
        .iter()
        .filter(|c| !c.is_whitespace())
        .collect();
    let digits = text
        .strip_prefix('-')
        .or_else(|| text.strip_prefix('+'))
        .unwrap_or(&text);
    let Some(first) = digits.chars().next() else {
        return false;
    };
    first.is_ascii_digit() && digits != "0.0" && digits != "0"
}

/// Диапазоны аргументов вызова, открывающегося на `open` (позиция `(`),
/// до парной закрывающей скобки; запятые верхнего уровня — разделители.
fn call_args(code: &[char], open: usize) -> Vec<(usize, usize)> {
    let (mut depth, mut from) = (1usize, open + 1);
    let mut args = Vec::new();
    for (i, ch) in code.iter().enumerate().skip(open + 1) {
        match *ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    args.push((from, i));
                    return args;
                }
            }
            ',' if depth == 1 => {
                args.push((from, i));
                from = i + 1;
            }
            _ => {}
        }
    }
    args
}

fn line_of(code: &[char], at: usize) -> usize {
    code[..at].iter().filter(|c| **c == '\n').count() + 1
}

fn offenders(path: &std::path::Path, needles: &[(&str, usize)]) -> Vec<String> {
    let code = code_only(&std::fs::read_to_string(path).expect("исходник читается"));
    let text: String = code.iter().collect();
    let mut found = Vec::new();
    for (needle, arg) in needles {
        let mut from = 0;
        while let Some(rel) = text[from..].find(needle) {
            let open = from + rel + needle.len() - 1;
            let args = call_args(&code, open);
            if args.get(*arg).is_some_and(|span| is_number(&code, *span)) {
                let at = from + rel;
                found.push(format!(
                    "{}:{}: {}",
                    path.display(),
                    line_of(&code, at),
                    needle.trim_end_matches('(')
                ));
            }
            from = open;
        }
    }
    found
}

/// Носители с числовым аргументом: (needle, индекс аргумента).
const SPACING: &[(&str, usize)] = &[
    ("add_space(", 0),
    ("CornerRadius::same(", 0),
    ("Margin::same(", 0),
    ("Margin::symmetric(", 0),
    ("Margin::symmetric(", 1),
];
const TYPE: &[(&str, usize)] = &[
    (".size(", 0),
    ("FontId::proportional(", 0),
    ("FontId::monospace(", 0),
    ("FontId::new(", 0),
    ("heading(", 1),
    ("glitch_title(", 1),
];

fn raw_spacing_sites() -> Vec<String> {
    let files = rs_files(&src_dir());
    let mut found: Vec<String> = files.iter().flat_map(|p| offenders(p, SPACING)).collect();
    // Зазор стека и толщина полосы скролла: `item_spacing.x = <число>;`
    // — определений в theme нет.
    for p in &files {
        let code = code_only(&std::fs::read_to_string(p).expect("исходник читается"));
        let text: String = code.iter().collect();
        for axis in ["item_spacing.x =", "item_spacing.y =", "scroll.bar_width ="] {
            let mut from = 0;
            while let Some(rel) = text[from..].find(axis) {
                let at = from + rel + axis.len();
                let end = text[at..].find(';').map_or(code.len(), |e| at + e);
                if is_number(&code, (at, end)) {
                    found.push(format!("{}:{}: {axis}", p.display(), line_of(&code, at)));
                }
                from = at;
            }
        }
    }
    found.sort();
    found
}

#[test]
fn spacing_and_radius_come_from_the_scale() {
    let found = raw_spacing_sites();
    assert!(
        found.is_empty(),
        "сырые числа в отступах/радиусах/полях — только ступени theme::SPACE_*/RADIUS_*:\n{}",
        found.join("\n")
    );
}

#[test]
fn type_sizes_come_from_the_scale() {
    let files = rs_files(&src_dir());
    let mut found: Vec<String> = files.iter().flat_map(|p| offenders(p, TYPE)).collect();
    found.sort();
    assert!(
        found.is_empty(),
        "сырые кегли — только ступени theme::TEXT_*:\n{}",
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

/// Ручная сборка карточки (заливка SURFACE_LOW + радиус контейнера) вне
/// `page_frame::card_frame` — рамки и поля расходятся; карточка — одна
/// точка (аудит P0-3: три одинаковых хелпера и 20 ручных фреймов).
#[test]
fn cards_go_through_card_frame() {
    let mut found = Vec::new();
    for path in rs_files(&src_dir()) {
        if path.ends_with("page_frame.rs") {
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
/// собственной высотой 22–26 и кастомный селект модалки причины;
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
        "pub fn reveal_toggle_button",
        "pub fn copy_text_button",
        "pub fn logout_button",
        "fn reason_picker",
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
            name = head.split('(').next().unwrap_or("").trim().to_string();
            click = false;
            text_drawn = false;
        }
        click |= line.contains("Sense::click()");
        text_drawn |= line.contains(".text(");
    }
    judge(&name, click, text_drawn, &mut found);
    Some(found)
}

/// Имя ступени обещает её точки: `SPACE_8` — ровно 8.0. Дрейф значения
/// или имени ловится здесь, а не глазами на снимках.
#[test]
fn ladder_names_promise_their_points() {
    let scale = std::fs::read_to_string(src_dir().join("theme/scale.rs")).expect("scale.rs");
    let mut checked = 0;
    for line in scale.lines().filter(|l| l.starts_with("pub const ")) {
        let name = line
            .split_whitespace()
            .nth(2)
            .unwrap_or("")
            .trim_end_matches(':');
        let value: f32 = line
            .split('=')
            .nth(1)
            .and_then(|v| v.trim().trim_end_matches(';').trim().parse().ok())
            .unwrap_or(f32::NAN);
        for prefix in ["SPACE_", "TEXT_"] {
            if let Some(points) = name.strip_prefix(prefix) {
                checked += 1;
                assert_eq!(
                    points.parse::<f32>().ok(),
                    Some(value),
                    "ступень {name} обязана равняться своим точкам"
                );
            }
        }
    }
    assert!(
        checked >= 20,
        "шкала в scale.rs не читается: проверено {checked} ступеней"
    );
}
