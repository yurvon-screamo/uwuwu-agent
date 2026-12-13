//! Фоновая атмосфера Precision Dark (#2370, #2441): шесть радиальных
//! свечений макета Stitch (3 диска + 3 стеклянных орба, стопы и
//! геометрия из CSS), dot-grid 24px и scanlines поверх базового BG.
//! Настоящего блюра нарисованного кадра у egui нет: меш повторяет
//! картинку орб по стопам, глубину под модалкой даёт её дим.

use crate::theme;
mod data;

use data::{orb_specs, Stop};
use egui::{Color32, CornerRadius, Mesh, Painter, Pos2, Rect, Stroke};

const DOT_STEP: f32 = 24.0;
/// Сегментов на кольцо и шаг колец долей радиуса (ступень не видна).
const SEGMENTS: usize = 48;
const RING_STEP: f32 = 1.0 / 16.0;

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let (ca, cb) = (a.to_srgba_unmultiplied(), b.to_srgba_unmultiplied());
    let m = |x: u8, y: u8| {
        ((x as f32) + (y as f32 - x as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgba_unmultiplied(
        m(ca[0], cb[0]),
        m(ca[1], cb[1]),
        m(ca[2], cb[2]),
        m(ca[3], cb[3]),
    )
}

fn stop_color(stops: &[Stop], frac: f32) -> Color32 {
    if frac <= stops[0].0 {
        return stops[0].1;
    }
    for pair in stops.windows(2) {
        let (f0, c0) = pair[0];
        let (f1, c1) = pair[1];
        if frac <= f1 {
            let t = (frac - f0) / (f1 - f0);
            return lerp_color(c0, c1, t);
        }
    }
    stops[stops.len() - 1].1
}

/// Радиальный меш орба: центр и кольца по стопам; интервал стопов
/// делится на кольца шагом не крупнее RING_STEP. Чистый билдер —
/// вершины считаются без GPU (гейты NFT-1).
fn orb_mesh(center: Pos2, radius: f32, stops: &[Stop]) -> Mesh {
    let mut fractions: Vec<f32> = Vec::new();
    for pair in stops.windows(2) {
        let (f0, f1) = (pair[0].0, pair[1].0);
        let n = ((f1 - f0) / RING_STEP).ceil().max(1.0) as usize;
        for i in 1..=n {
            fractions.push(f0 + (f1 - f0) * (i as f32 / n as f32));
        }
    }
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, stops[0].1);
    let ring_start = |ring: usize| -> u32 { 1 + (ring * SEGMENTS) as u32 };
    for (ring, frac) in fractions.iter().enumerate() {
        let color = stop_color(stops, *frac);
        let r = radius * frac;
        for seg in 0..SEGMENTS {
            let a = (seg as f32 / SEGMENTS as f32) * std::f32::consts::TAU;
            mesh.colored_vertex(
                Pos2::new(center.x + r * a.cos(), center.y + r * a.sin()),
                color,
            );
        }
        if ring == 0 {
            for seg in 0..SEGMENTS {
                let next = (seg + 1) % SEGMENTS;
                mesh.add_triangle(0, ring_start(0) + seg as u32, ring_start(0) + next as u32);
            }
        } else {
            let (inner, outer) = (ring_start(ring - 1), ring_start(ring));
            for seg in 0..SEGMENTS {
                let next = (seg + 1) % SEGMENTS;
                let (a, b) = (inner + seg as u32, inner + next as u32);
                let (c, d) = (outer + seg as u32, outer + next as u32);
                mesh.add_triangle(a, c, b);
                mesh.add_triangle(b, c, d);
            }
        }
    }
    mesh
}

pub fn paint(painter: &Painter, rect: Rect) {
    painter.rect_filled(rect, CornerRadius::ZERO, theme::BG);
    let w = rect.width();
    let h = rect.height();
    for (fx, fy, radius, stops) in orb_specs(w, h) {
        let center = Pos2::new(rect.left() + w * fx, rect.top() + h * fy);
        painter.add(orb_mesh(center, radius, &stops));
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    /// NFT-1 + профиль диска: вершины/овердроу числами без GPU (#2441).
    #[test]
    fn orb_budget_and_disc_profile() {
        let viewports = [
            (1440.0, 900.0),
            (461.0, 998.0),
            (300.0, 700.0),
            (2560.0, 1440.0),
        ];
        for (w, h) in viewports {
            let (mut vertices, mut area) = (0usize, 0.0f32);
            for (_, _, radius, stops) in orb_specs(w, h) {
                vertices += orb_mesh(Pos2::ZERO, radius, &stops).vertices.len();
                area += std::f32::consts::PI * radius * radius;
            }
            assert!(vertices <= 6000, "{w}x{h}: {vertices} вершин");
            assert!(
                area <= 4.0 * w * h,
                "{w}x{h}: овердроу {:.2}",
                area / (w * h)
            );
        }
        let stops = data::disc_stops(theme::MINT);
        let alphas: Vec<u8> = (0..=20)
            .map(|i| stop_color(&stops, i as f32 / 20.0).a())
            .collect();
        assert!(alphas.windows(2).all(|p| p[0] >= p[1]), "{alphas:?}");
        assert_eq!(*alphas.last().unwrap(), 0);
        assert!(alphas[10] > 0, "плато до 0.55: {alphas:?}");
    }
}
