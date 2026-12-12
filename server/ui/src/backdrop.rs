//! Фоновая атмосфера Precision Dark (#2370): слои макета Stitch поверх
//! базового BG — radial glows (mint слева сверху, sky справа сверху),
//! dot-matrix grid 24px и тонкие scanlines. Панели поверх рисуются
//! полупрозрачными, поэтому точки и свечения просвечивают сквозь них,
//! как `backdrop-blur`-слои в CSS-оригинале (самого blur у egui для
//! уже нарисованного канваса нет — слоистость даёт ту же глубину).

use crate::theme;
use egui::{Color32, CornerRadius, Painter, Pos2, Rect, Stroke};

const DOT_STEP: f32 = 24.0;

/// Радиальное свечение концентрическими кругами: 16 слоёв с малой
/// альфой дают гладкую ступеньку, к центру суммарно около 8% акцента.
fn glow(painter: &Painter, center: Pos2, radius: f32, color: Color32) {
    const LAYERS: usize = 16;
    for i in (0..LAYERS).rev() {
        let t = i as f32 / LAYERS as f32;
        let r = radius * (0.25 + 0.75 * t);
        painter.circle_filled(center, r, theme::alpha(color, 3));
    }
}

pub fn paint(painter: &Painter, rect: Rect) {
    painter.rect_filled(rect, CornerRadius::ZERO, theme::BG);
    let tl = Pos2::new(
        rect.left() + rect.width() * 0.12,
        rect.top() - rect.height() * 0.25,
    );
    let tr = Pos2::new(
        rect.right() - rect.width() * 0.10,
        rect.top() - rect.height() * 0.30,
    );
    glow(painter, tl, rect.width() * 0.55, theme::MINT);
    glow(painter, tr, rect.width() * 0.50, theme::SKY);

    // Dot-matrix: точки 1px каждые 24px, полупрозрачно — видны сквозь
    // полупрозрачные панели, как в макете.
    let dot = theme::alpha(theme::BORDER, 130);
    let mut y = rect.top() + DOT_STEP * 0.5;
    while y < rect.bottom() {
        let mut x = rect.left() + DOT_STEP * 0.5;
        while x < rect.right() {
            painter.circle_filled(Pos2::new(x, y), 1.0, dot);
            x += DOT_STEP;
        }
        y += DOT_STEP;
    }

    // Scanlines: горизонтальная волосная линия каждые 3px, почти
    // прозрачная — фактура плёнки из DESIGN.md (`bg-scanlines`).
    let line = theme::alpha(Color32::WHITE, 5);
    let mut y = rect.top() + 1.5;
    while y < rect.bottom() {
        painter.line_segment(
            [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
            Stroke::new(1.0, line),
        );
        y += 3.0;
    }
}
