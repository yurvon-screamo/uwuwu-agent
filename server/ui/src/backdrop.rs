//! Фоновая атмосфера Precision Dark (#2370, #2441): шесть радиальных
//! свечений макета Stitch мешами по CSS-стопам (`data`) поверх BG.
//! Dot-grid и scanlines удалены в #2443 (DESIGN.md их запрещает).
//! Блюра нарисованного кадра у egui нет:.mesh повторяет картинку орб.

use crate::theme;
mod data;

use data::{orb_specs, Stop};
use egui::{Color32, CornerRadius, Mesh, Painter, Pos2, Rect};

/// Сегментов на кольцо и шаг колец долей радиуса: кольца мельче
/// (#2551 S1 — ступени альфы читались концентрическими кольцами
/// на тёмном фоне), сегменты уже ради бюджета вершин NFT-1.
/// Диски — широкое гало эталона (blur 120px, без кромки): кольца
/// крупнее допустимы, бюджет отдан стеклянным орбитам (#2654 S1).
const SEGMENTS: usize = 26;
const RING_STEP: f32 = 1.0 / 24.0;
/// Шаг колец стеклянных орб мельче по той же причине (#2441/#2551);
/// #2654 S1: шаг 1/40 при сигме шире — ступени между кольцами
/// ниже порога эффекта Маха на снимках входа.
const GLASS_RING_STEP: f32 = 1.0 / 40.0;
const GLASS_SEGMENTS: usize = 30;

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
    // Сигма шире (#2654 S1): узкое окно 0.09 держало плато у
    // стопов — на снимках читались кольца-мишени; CSS-градиент
    // эталона сглажен браузером на всю ширину интервала стопов.
    const SIGMA: f32 = 0.15;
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
    paint_scaled(painter, rect, 1.0, 1.0);
}

/// Фон с масштабом альф стопов (#2531 S1-ревью, Common 3): экран
/// входа в эталоне выводит стеклянные орбы без понижающей opacity
/// доски (45–50%), поэтому login рисует усиленные стопы; остальные
/// экраны — базовые (масштаб 1).
pub fn paint_scaled(painter: &Painter, rect: Rect, glass_scale: f32, disc_scale: f32) {
    painter.rect_filled(rect, CornerRadius::ZERO, theme::BG);
    let w = rect.width();
    let h = rect.height();
    for (fx, fy, radius, stops, glass) in orb_specs(w, h) {
        let scale = if glass { glass_scale } else { disc_scale };
        let center = Pos2::new(rect.left() + w * fx, rect.top() + h * fy);
        // Усиленные стопы делятся мельче (Low 3 ревью раунда 2):
        // шаг альфы между кольцами при масштабе больше — ступени
        // меша («бычий глаз») пропорционально меньше.
        let sub_div = scale.clamp(1.0, 3.0);
        let (step, segs) = if glass {
            (GLASS_RING_STEP / sub_div, GLASS_SEGMENTS)
        } else {
            (RING_STEP / sub_div, SEGMENTS)
        };
        // Колец-ободков нет (#2531 S1): жёсткие circle_stroke поверх
        // меша читались концентрическими кольцами на снимках — край
        // орба даёт сам гауссов профиль стопов, как blur эталона.
        let stops: Vec<Stop> = stops
            .iter()
            .map(|&(f, c)| {
                // Компоненты — unmultiplied (Color32 хранит premultiplied:
                // c.r() уже умножен на альфу, повторное умножение гасило орб).
                let u = c.to_srgba_unmultiplied();
                let a = ((u[3] as f32 * scale).clamp(0.0, 255.0)) as u8;
                (f, Color32::from_rgba_unmultiplied(u[0], u[1], u[2], a))
            })
            .collect();
        painter.add(orb_mesh(center, radius, &stops, step, segs));
    }
}
#[cfg(test)]
mod tests;
