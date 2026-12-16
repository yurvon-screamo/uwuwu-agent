//! Пин токенов макета (аудит лэйаута, P0-1/P0-2 и типографика): в `src/`
//! нет сырых чисел в носителях отступов, радиусов, кеглей и зазоров
//! стека — только ступени `theme::scale`. Число — аргумент носителя,
//! начинающийся с цифры (ноль — выключенный зазор, не ступень).
//! Внесеточное значение в сканируемом носителе проходит пин только
//! поименованной константой роли у места применения; позиции вне
//! списка носителей (например clamp-пороги) пин не сканирует.
//! Комментарии и строковые литералы не
//! сканируются; аргумент читается до парной скобки, а не по строке —
//! перенос rustfmt пин не ломает.

#[path = "common/source.rs"]
mod source;
use source::{call_args, code_only, is_number, line_of, rs_files, src_dir};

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
