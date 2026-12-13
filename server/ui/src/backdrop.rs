//! Фоновая атмосфера Precision Dark (#2370): мягкие диски свечения
//! (орбы макета) поверх базового BG. Dot-grid и scanlines удалены
//! (#2443): DESIGN.md прямо запрещает («no scanlines or coordinate
//! grids») — на полупрозрачных панелях они давали рябь.

use crate::theme;
use egui::{Color32, CornerRadius, Painter, Pos2, Rect};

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
}
