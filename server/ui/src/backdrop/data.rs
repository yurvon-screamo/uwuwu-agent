//! Данные атмосферы (#2441): стопы и геометрия орб из CSS эталонов
//! Stitch. Вынесено из backdrop.rs под размерный канон 200 строк.

use crate::theme::{alpha as al, LAVENDER, MINT, SKY, TEXT};
use egui::Color32;

/// Референс композиции эталона (PNG доски 1280x1024).
const REF_SIDE: f32 = 1280.0;
/// Нижняя граница радиуса стеклянных орб на узких вьюпортах (#2441).
const GLASS_MIN_RADIUS: f32 = 64.0;

/// Стоп градиента: доля радиуса + цвет (альфа включает opacity элемента).
pub(super) type Stop = (f32, Color32);

/// Профиль диска эталона (#2551 S1): мягкий спад без плато —
/// прежнее плато 26 до 0.55 давало видимую кромку-кольцо на
/// снимках; пик у центра тот же (26 байт, пин тестов).
pub(super) fn disc_stops(color: Color32) -> [Stop; 5] {
    [
        (0.0, al(color, 26)),
        (0.40, al(color, 24)),
        (0.62, al(color, 15)),
        (0.85, al(color, 5)),
        (1.0, al(color, 0)),
    ]
}

/// Стеклянные орбы: альфа стопов CSS × opacity элемента (50/45/45%).
pub(super) fn glass_stops(which: u8) -> [Stop; 4] {
    match which {
        1 => [
            (0.0, al(TEXT, 20)),
            (0.36, al(MINT, 26)),
            (0.70, al(SKY, 8)),
            (1.0, al(SKY, 0)),
        ],
        2 => [
            (0.0, al(TEXT, 16)),
            (0.38, al(SKY, 23)),
            (0.72, al(LAVENDER, 9)),
            (1.0, al(LAVENDER, 0)),
        ],
        3 => [
            (0.0, al(TEXT, 14)),
            (0.40, al(LAVENDER, 21)),
            (0.74, al(MINT, 7)),
            (1.0, al(MINT, 0)),
        ],
        other => unreachable!("glass_stops: индекс орба 1..=3, получен {other}"),
    }
}

/// Хвост стеклянного орба: градиент эталона сжат в радиус 1/1.4, за
/// его краем — гало box-shadow эталона (blur 70-90px, цвет сечения
/// орба). У кромки элемента (доля 1/1.4 меша) — inset-тень эталона
/// (`inset 0 0 64px rgba(...,0.20)`): светлый ободок внутри сферы,
/// без него орб читался бесформенным пятном (#2654 S1; rim-подъём
/// профиля поименован в тестах backdrop). Далее спад к 0 к краю
/// меша (внешнее свечение). Подбор по паре факт↔эталон (#2441).
const GLASS_TAIL: f32 = 1.4;
/// Доля радиуса меша чуть внутри кромки элемента (пик обода;
/// кромка — 1/1.4 ≈ 0.714, последний стоп градиента).
const GLASS_RIM: f32 = 0.64;
/// Прибавки альфы обода/кромки к предпоследнему стопу градиента
/// (база доски, до login-масштаба): inset 0.20 против градиента 0.08
/// в CSS-переводе на opacity элемента.
const RIM_BOOST: u8 = 10;
const EDGE_BOOST: u8 = 6;

fn glass_tail(stops: [Stop; 4], mid: Color32) -> Vec<Stop> {
    let mut out: Vec<Stop> = stops.iter().map(|&(f, c)| (f / GLASS_TAIL, c)).collect();
    let last = out.len() - 1;
    let prev_alpha = stops[stops.len() - 2].1.a();
    out[last] = (out[last].0, al(mid, prev_alpha + EDGE_BOOST));
    out.insert(last, (GLASS_RIM, al(mid, prev_alpha + RIM_BOOST)));
    out.push((1.0, al(mid, 0)));
    out
}

/// Геометрия шести орб (fx, fy, css_r): диски, затем стеклянные.
pub(super) const ORB_GEOM: [(f32, f32, f32); 6] = [
    (0.283, 0.129, 260.0),
    (0.745, 0.524, 250.0),
    (0.488, 0.891, 240.0),
    (0.712, 0.285, 190.0),
    (0.245, 0.576, 160.0),
    (0.659, 0.793, 130.0),
];

/// Орбы вьюпорта (fx, fy, радиус, стопы, стеклянный): радиус
/// css_r * max(w,h)/1280, стеклянным пол 64pt и хвост ×1.4. Флаг
/// семейства — единый источник для paint и юнит-гейтов (#2441).
pub(super) fn orb_specs(w: f32, h: f32) -> Vec<(f32, f32, f32, Vec<Stop>, bool)> {
    let s = w.max(h) / REF_SIDE;
    ORB_GEOM
        .iter()
        .enumerate()
        .map(|(i, &(fx, fy, css_r))| {
            let (stops, glass) = match i {
                0 => (disc_stops(MINT).to_vec(), false),
                1 => (disc_stops(SKY).to_vec(), false),
                2 => (disc_stops(LAVENDER).to_vec(), false),
                3 => (glass_tail(glass_stops(1), MINT), true),
                4 => (glass_tail(glass_stops(2), SKY), true),
                5 => (glass_tail(glass_stops(3), LAVENDER), true),
                other => unreachable!("orb_specs: индекс орба 0..=5, получен {other}"),
            };
            let r = css_r * s;
            let r = if glass {
                r.max(GLASS_MIN_RADIUS) * GLASS_TAIL
            } else {
                r
            };
            (fx, fy, r, stops, glass)
        })
        .collect()
}
