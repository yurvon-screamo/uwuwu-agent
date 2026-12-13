//! Фоновая атмосфера Precision Dark (#2370): слои макета Stitch поверх
//! базового BG — radial glows (mint слева сверху, sky справа сверху),
//! dot-matrix grid 24px и тонкие scanlines. Панели поверх рисуются
//! полупрозрачными, поэтому точки и свечения просвечивают сквозь них,
//! как `backdrop-blur`-слои в CSS-оригинале (самого blur у egui для
//! уже нарисованного канваса нет — слоистость даёт ту же глубину).

use crate::theme;
use egui::{Color32, CornerRadius, Painter, Pos2, Rect, Stroke};

const DOT_STEP: f32 = 24.0;

/// Диск свечения эталона (A1 #2425): слои концентрических кругов
/// спадающей альфой — мягкая кромка диска без веера треугольников:
/// центр плотнее, к краю альфа сходит на нет за 48 шагов (ступень
/// ~1/255 на слой, бандинг не виден).
fn glow(painter: &Painter, center: Pos2, radius: f32, color: Color32) {
    const LAYERS: usize = 48;
    for i in (0..LAYERS).rev() {
        let frac = (i + 1) as f32 / LAYERS as f32;
        painter.circle_filled(center, radius * frac, theme::alpha(color, 5));
    }
}

pub fn paint(painter: &Painter, rect: Rect) {
    painter.rect_filled(rect, CornerRadius::ZERO, theme::BG);
    // Орбы макета (A1/A4 #2425): дискретные приглушённые диски на
    // тёмном фоне — не широкая градиентная вуаль по верхнему краю.
    let w = rect.width();
    let h = rect.height();
    let at = |fx: f32, fy: f32| Pos2::new(rect.left() + w * fx, rect.top() + h * fy);
    let teal = Color32::from_rgb(34, 52, 50);
    let slate = Color32::from_rgb(40, 50, 62);
    let violet = Color32::from_rgb(50, 44, 62);
    glow(painter, at(0.74, 0.14), w * 0.27, slate);
    glow(painter, at(0.15, 0.74), w * 0.24, slate);
    glow(painter, at(0.56, 0.84), w * 0.22, violet);
    glow(painter, at(0.08, 0.08), w * 0.13, teal);

    // Dot-matrix: точки 1px каждые 24px, полупрозрачно — видны сквозь
    // полупрозрачные панели, как в макете.
    let dot = theme::alpha(theme::BORDER, 110);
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
    let line = theme::alpha(Color32::WHITE, 4);
    let mut y = rect.top() + 1.5;
    while y < rect.bottom() {
        painter.line_segment(
            [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
            Stroke::new(1.0, line),
        );
        y += 4.0;
    }
}
