//! Фоновая атмосфера Precision Dark (#2370, #2441): шесть радиальных
//! свечений макета Stitch (стопы и геометрия из CSS — `data`), dot-grid
//! 24px и scanlines поверх BG. Блюра нарисованного кадра у egui нет.

use crate::theme;
mod data;

use data::{orb_specs, Stop};
use egui::{Color32, CornerRadius, Mesh, Painter, Pos2, Rect, Stroke};

const DOT_STEP: f32 = 24.0;
/// Сегментов на кольцо и шаг колец долей радиуса (ступень не видна).
const SEGMENTS: usize = 48;
const RING_STEP: f32 = 1.0 / 16.0;
/// Шаг колец стеклянных орб мельче: на открытом фоне фасетки колец
/// диска читаются глазом раньше, бюджета вершин NFT-1 хватает (#2441).
const GLASS_RING_STEP: f32 = 1.0 / 24.0;
const GLASS_SEGMENTS: usize = 40;

/// Профиль в доле радиуса: гауссово сглаживание по стопам
/// (премультипликация) — C1 без изломов; линейная/Smoothstep дают
/// кольца на стопках (эффект Маха) (#2441, ревью результата).
fn stop_color(stops: &[Stop], frac: f32) -> Color32 {
    if frac <= stops[0].0 {
        return stops[0].1;
    }
    if frac >= stops[stops.len() - 1].0 {
        return stops[stops.len() - 1].1;
    }
    const SIGMA: f32 = 0.09;
    let mut acc = [0.0f32; 4];
    let mut wsum = 0.0f32;
    for &(f, c) in stops {
        let u = c.to_srgba_unmultiplied();
        let a = u[3] as f32;
        let w = (-((frac - f) * (frac - f)) / (2.0 * SIGMA * SIGMA)).exp();
        wsum += w;
        for i in 0..3 {
            acc[i] += w * u[i] as f32 * a / 255.0;
        }
        acc[3] += w * a;
    }
    if wsum <= 0.0 {
        return Color32::TRANSPARENT;
    }
    let alpha = (acc[3] / wsum).round().clamp(0.0, 255.0);
    if alpha <= 0.0 {
        return Color32::TRANSPARENT;
    }
    let un = |i: usize| ((acc[i] / wsum) * 255.0 / alpha).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgba_unmultiplied(un(0), un(1), un(2), alpha as u8)
}

/// Радиальный меш орба: центр и кольца по стопам; интервал стопов
/// делится на кольца шагом не крупнее RING_STEP. Чистый билдер —
/// вершины считаются без GPU (гейты NFT-1).
fn orb_mesh(center: Pos2, radius: f32, stops: &[Stop], ring_step: f32, segments: usize) -> Mesh {
    let mut fractions: Vec<f32> = Vec::new();
    for pair in stops.windows(2) {
        let (f0, f1) = (pair[0].0, pair[1].0);
        let n = ((f1 - f0) / ring_step).ceil().max(1.0) as usize;
        for i in 1..=n {
            fractions.push(f0 + (f1 - f0) * (i as f32 / n as f32));
        }
    }
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, stops[0].1);
    let ring_start = |ring: usize| -> u32 { 1 + (ring * segments) as u32 };
    for (ring, frac) in fractions.iter().enumerate() {
        let color = stop_color(stops, *frac);
        let r = radius * frac;
        for seg in 0..segments {
            let a = (seg as f32 / segments as f32) * std::f32::consts::TAU;
            mesh.colored_vertex(
                Pos2::new(center.x + r * a.cos(), center.y + r * a.sin()),
                color,
            );
        }
        if ring == 0 {
            for seg in 0..segments {
                let next = (seg + 1) % segments;
                mesh.add_triangle(0, ring_start(0) + seg as u32, ring_start(0) + next as u32);
            }
        } else {
            let (inner, outer) = (ring_start(ring - 1), ring_start(ring));
            for seg in 0..segments {
                let next = (seg + 1) % segments;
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
    for (fx, fy, radius, stops, glass) in orb_specs(w, h) {
        let center = Pos2::new(rect.left() + w * fx, rect.top() + h * fy);
        let (step, segs) = if glass {
            (GLASS_RING_STEP, GLASS_SEGMENTS)
        } else {
            (RING_STEP, SEGMENTS)
        };
        painter.add(orb_mesh(center, radius, &stops, step, segs));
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

    /// NFT-1 + профили: вершины/овердроу/монотонность без GPU (#2441).
    #[test]
    fn orb_budget_and_disc_profile() {
        let viewports = [
            (1440.0, 900.0),
            (461.0, 998.0),
            (300.0, 700.0),
            (380.0, 800.0),
            (700.0, 900.0),
            (1200.0, 900.0),
            (2560.0, 1440.0),
        ];
        for (w, h) in viewports {
            let (mut vertices, mut area) = (0usize, 0.0f32);
            for (_, _, radius, stops, glass) in orb_specs(w, h) {
                let (step, segs) = if glass {
                    (GLASS_RING_STEP, GLASS_SEGMENTS)
                } else {
                    (RING_STEP, SEGMENTS)
                };
                vertices += orb_mesh(Pos2::ZERO, radius, &stops, step, segs)
                    .vertices
                    .len();
                area += std::f32::consts::PI * radius * radius;
            }
            assert!(vertices <= 6000, "{w}x{h}: {vertices} вершин");
            assert!(area <= 4.0 * w * h, "{w}x{h}: овердроу");
        }
        let stops = data::disc_stops(theme::MINT);
        let alphas: Vec<u8> = (0..=20)
            .map(|i| stop_color(&stops, i as f32 / 20.0).a())
            .collect();
        assert!(alphas.windows(2).all(|p| p[0] >= p[1]), "{alphas:?}");
        assert_eq!(*alphas.last().unwrap(), 0);
        assert!(alphas[10] > 0, "плато до 0.55: {alphas:?}");
        // Стеклянные: альфа после пика не растёт — класс колец ревью (#2441).
        for (i, (_, _, _, stops, glass)) in orb_specs(1440.0, 900.0).iter().enumerate() {
            if !glass {
                continue;
            }
            let prof: Vec<u8> = (0..=100)
                .map(|k| stop_color(stops, k as f32 / 100.0).a())
                .collect();
            let peak = prof
                .iter()
                .position(|&a| a == *prof.iter().max().unwrap())
                .unwrap();
            assert!(
                prof[peak..].windows(2).all(|w| w[0] >= w[1]),
                "орб {i}: альфа после пика не монотонна: {:?}",
                &prof[peak..peak + 8]
            );
            assert_eq!(*prof.last().unwrap(), 0, "орб {i}: хвост не гаснет");
        }
    }
}
