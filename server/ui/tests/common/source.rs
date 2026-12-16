//! Обходник исходников пакета для пинов структуры (токены макета,
//! тестовые швы): лёгкий, без харнесса — подключается точечно через
//! `#[path = "common/source.rs"] mod source;`. Каждый бинарь берёт
//! своё подмножество хелперов (test_seams — 2 из 6, layout_pins —
//! 4 из 6), поэтому #[allow(dead_code)] здесь несущий, а не запасной.
#![allow(dead_code)]
use std::path::{Path, PathBuf};

/// Каталог `src` пакета; `UWUWU_TOKENS_SRC` переопределяет его — только
/// для доказательства «красный до правки» на дереве другой ветки, в CI
/// всегда src этого пакета.
pub fn src_dir() -> PathBuf {
    match std::env::var_os("UWUWU_TOKENS_SRC") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src"),
    }
}

/// Все `.rs` под каталогом (рекурсивно), в порядке имён.
pub fn rs_files(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read_dir {}: {e}", dir.display()))
        .map(|e| e.expect("запись каталога").path())
        .collect();
    entries.sort();
    let mut out = Vec::new();
    for p in entries {
        if p.is_dir() {
            out.extend(rs_files(&p));
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
    out
}

/// Исходник без комментариев и содержимого строковых и символьных
/// литералов: та же длина и те же переводы строк — номера строк
/// сохраняются.
pub fn code_only(src: &str) -> Vec<char> {
    let c: Vec<char> = src.chars().collect();
    let mut out = c.clone();
    let mut at = 0;
    while at < c.len() {
        let end = (at + token_len(&c, at)).min(c.len());
        let blankable = end > at + 1 && matches!(c[at], '/' | '"' | '\'');
        if blankable {
            for slot in out.iter_mut().take(end).skip(at) {
                if *slot != '\n' {
                    *slot = ' ';
                }
            }
        }
        at = end;
    }
    out
}

/// Длина конструкции, начинающейся в `at`: комментарий, строковый или
/// символьный литерал — до его конца; иначе один знак.
fn token_len(c: &[char], at: usize) -> usize {
    comment_len(c, at)
        .or_else(|| quoted_len(c, at))
        .unwrap_or(1)
}

/// Комментарий `//…` или `/*…*/` (с вложенными блоками).
fn comment_len(c: &[char], at: usize) -> Option<usize> {
    let pair = |i: usize, a: char, b: char| c.get(i) == Some(&a) && c.get(i + 1) == Some(&b);
    if pair(at, '/', '/') {
        Some(
            c[at..]
                .iter()
                .position(|ch| *ch == '\n')
                .unwrap_or(c.len() - at),
        )
    } else if pair(at, '/', '*') {
        let (mut i, mut depth) = (at + 2, 1);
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
        Some(i - at)
    } else {
        None
    }
}

/// Строковый `"…"` или символьный `'…'` литерал; время жизни `'a` —
/// не литерал.
fn quoted_len(c: &[char], at: usize) -> Option<usize> {
    if c[at] == '"' {
        let mut i = at + 1;
        while i < c.len() && c[i] != '"' {
            i += if c[i] == '\\' { 2 } else { 1 };
        }
        return Some((i + 1 - at).min(c.len() - at));
    }
    let escaped = c.get(at + 1) == Some(&'\\');
    if c[at] != '\'' || !(escaped || c.get(at + 2) == Some(&'\'')) {
        return None;
    }
    let mut i = at + 3;
    while i < c.len() && c[i - 1] != '\'' {
        i += 1;
    }
    Some(i - at)
}

/// Диапазоны аргументов вызова, открывающегося на `open` (позиция `(`),
/// до парной закрывающей скобки; запятые верхнего уровня — разделители.
pub fn call_args(code: &[char], open: usize) -> Vec<(usize, usize)> {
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

/// Выражение — числовой литерал (ноль — выключенный зазор, не ступень).
pub fn is_number(code: &[char], span: (usize, usize)) -> bool {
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

/// Номер строки (с единицы) позиции в коде.
pub fn line_of(code: &[char], at: usize) -> usize {
    code[..at].iter().filter(|c| **c == '\n').count() + 1
}
