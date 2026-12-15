//! Пилюли и акценты макета: теги статусов, типов и приоритетов
//! (цвета и `alpha` — из корня темы).

use super::{alpha, Color32, BORDER, ERROR, LAVENDER, MINT, SKY, SURFACE_HIGHEST, TEXT_DIM};

/// Пилюля макета: тёмный тонированный фон + рамка в цвет акцента,
/// текст тем же акцентом; форма — прямоугольный тег 3px.
#[derive(Clone, Copy)]
pub struct Pill {
    pub fg: Color32,
    pub bg: Color32,
    pub border: Color32,
}

pub fn pill(fg: Color32) -> Pill {
    Pill {
        fg,
        bg: alpha(fg, 26),
        border: alpha(fg, 150),
    }
}

/// Пилюля нейтрального ауры (сложность, счётчики): серый текст/рамка.
pub fn pill_dim() -> Pill {
    Pill {
        fg: TEXT_DIM,
        // Плотнее (#2598): прежние 120 на тёмном фоне растворяли
        // нейтральные чипы (счётчики, «Низкий» приоритет) в фон.
        bg: alpha(SURFACE_HIGHEST, 210),
        border: alpha(BORDER, 255),
    }
}

/// Подписи пилюль и селектов — одни слова (#2443 ревью C2): короткие
/// формы доски с заглавной буквы; те же строки живут в
/// KIND_OPTIONS/PRIORITY_OPTIONS/COMPLEXITY_OPTIONS (app.rs), пин —
/// тест options_match_pill_labels в app.rs.
pub fn priority_pill(priority: &str) -> (&'static str, Pill) {
    // Точка среднего приоритета доски — голубая #7eb6f7 эталона
    // (#2531 S3; прежний серый pill_dim расходился с макетом).
    match priority {
        "high" => ("Высокий", pill(ERROR)),
        "low" => ("Низкий", pill_dim()),
        _ => ("Средний", pill(SKY)),
    }
}

pub fn kind_pill(kind: &str) -> (String, Pill) {
    let (label, p): (&str, Pill) = match kind {
        "feature" => ("Фича", pill(MINT)),
        "bug" => ("Баг", pill(ERROR)),
        "infrastructure" => ("Инфра", pill(LAVENDER)),
        "docs" => ("Док", pill(SKY)),
        "refactoring" => ("Рефакторинг", pill(LAVENDER)),
        "spike" => ("Спайк", pill(SKY)),
        "qa" => ("Тесты", pill(MINT)),
        _ => ("Прочее", pill_dim()),
    };
    (label.to_string(), p)
}

pub fn complexity_pill(c: &str) -> (&'static str, Pill) {
    match c {
        "high" => ("Сложная", pill_dim()),
        "low" => ("Простая", pill_dim()),
        _ => ("Обычная", pill_dim()),
    }
}

/// Акцент статуса для пилюли/строки «Статус» в параметрах карточки.
pub fn status_accent(status: &str) -> Color32 {
    match status {
        "Needs attention" => ERROR,
        "Done" | "Review" => MINT,
        "In Progress" | "Testing" | "Testing review" | "Result review" => SKY,
        "Design" | "Plan review" => LAVENDER,
        _ => TEXT_DIM,
    }
}
