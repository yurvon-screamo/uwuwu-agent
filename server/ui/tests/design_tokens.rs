//! Пин токенов макета (аудит лэйаута, P0-1/P0-2 и типографика): в `src/`
//! нет сырых чисел в носителях отступов, радиусов, кеглей и зазоров
//! стека — только ступени `theme::scale`. Число — аргумент носителя,
//! начинающийся с цифры (ноль — выключенный зазор, не ступень).
//! Внесеточное значение проходит пин только поименованной константой
//! роли у места применения. Комментарии и строковые литералы не
//! сканируются; аргумент читается до парной скобки, а не по строке —
//! перенос rustfmt пин не ломает.

use std::path::{Path, PathBuf};

fn src_dir() -> PathBuf {
    // Переопределение — только для доказательства «красный до правки»
    // на дереве другой ветки; в CI всегда src этого пакета.
    match std::env::var_os("UWUWU_TOKENS_SRC") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src"),
    }
}

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("src читается")
        .map(|e| e.expect("запись src").path())
        .collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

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

fn offenders(path: &Path, needles: &[(&str, usize)]) -> Vec<String> {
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
    let mut files = Vec::new();
    rs_files(&src_dir(), &mut files);
    let mut found: Vec<String> = files.iter().flat_map(|p| offenders(p, SPACING)).collect();
    // Зазор стека: `item_spacing.x = <число>;` — определений в theme нет.
    for p in &files {
        let code = code_only(&std::fs::read_to_string(p).expect("исходник читается"));
        let text: String = code.iter().collect();
        for axis in ["item_spacing.x =", "item_spacing.y ="] {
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
    let mut files = Vec::new();
    rs_files(&src_dir(), &mut files);
    let mut found: Vec<String> = files.iter().flat_map(|p| offenders(p, TYPE)).collect();
    found.sort();
    assert!(
        found.is_empty(),
        "сырые кегли — только ступени theme::TEXT_*:\n{}",
        found.join("\n")
    );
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
