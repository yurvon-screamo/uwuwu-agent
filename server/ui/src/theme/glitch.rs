//! Глитч-фаза заголовка входа: чистая функция времени, ключи
//! кинематографики эталона login/index.html.

/// Одна глитч-копия заголовка: прозрачность, сдвиг и clip-полосы
/// (inset сверху/снизу в процентах высоты, как CSS clip-path).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlitchCopy {
    pub opacity: f32,
    pub dx: f32,
    pub dy: f32,
    pub clip_top: f32,
    pub clip_bottom: f32,
}

/// Фаза глитч-заголовка (#2531 S1): мятная и голубая копии.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlitchPhase {
    pub mint: Option<GlitchCopy>,
    pub sky: Option<GlitchCopy>,
}

/// Кинематографические ключи эталона (login/index.html, период 5.5s):
/// (доля периода, opacity, dx, dy, clip_top%, clip_bottom%).
type GlitchKey = (f32, f32, f32, f32, f32, f32);
const GLITCH_MINT_KEYS: [GlitchKey; 4] = [
    (0.91, 0.0, 0.0, 0.0, 0.0, 0.0),
    (0.92, 0.8, -2.0, 1.0, 12.0, 58.0),
    (0.94, 0.8, 2.0, -1.0, 62.0, 10.0),
    (0.96, 0.0, 0.0, 0.0, 0.0, 0.0),
];
const GLITCH_SKY_KEYS: [GlitchKey; 4] = [
    (0.92, 0.0, 0.0, 0.0, 0.0, 0.0),
    (0.93, 0.75, 2.0, -1.0, 40.0, 30.0),
    (0.95, 0.75, -2.0, 1.0, 8.0, 70.0),
    (0.97, 0.0, 0.0, 0.0, 0.0, 0.0),
];

fn glitch_at(keys: &[GlitchKey], frac: f32) -> Option<GlitchCopy> {
    let lerp = |i: usize, j: usize, t: f32, pick: fn(&GlitchKey) -> f32| {
        pick(&keys[i]) + (pick(&keys[j]) - pick(&keys[i])) * t
    };
    let i = keys
        .windows(2)
        .position(|w| frac >= w[0].0 && frac <= w[1].0)?;
    let span = keys[i + 1].0 - keys[i].0;
    let t = if span > 0.0 {
        (frac - keys[i].0) / span
    } else {
        0.0
    };
    let copy = GlitchCopy {
        opacity: lerp(i, i + 1, t, |k| k.1),
        dx: lerp(i, i + 1, t, |k| k.2),
        dy: lerp(i, i + 1, t, |k| k.3),
        clip_top: lerp(i, i + 1, t, |k| k.4),
        clip_bottom: lerp(i, i + 1, t, |k| k.5),
    };
    (copy.opacity > 0.001).then_some(copy)
}

/// Фаза глитч-заголовка по времени анимации (чистая функция, пин —
/// тест audit_2531): вне всплеск-окон копий нет; при hover обе
/// копии opacity 0.75 (CSS :hover эталона).
pub fn glitch_phase(t_secs: f32, hovered: bool) -> GlitchPhase {
    let frac = (t_secs / 5.5).rem_euclid(1.0);
    let mint = glitch_at(&GLITCH_MINT_KEYS, frac);
    let sky = glitch_at(&GLITCH_SKY_KEYS, frac);
    if !hovered {
        return GlitchPhase { mint, sky };
    }
    let with_hover = |copy: Option<GlitchCopy>, key: (f32, f32, f32, f32)| {
        let (dx, dy, top, bottom) = key;
        Some(copy.unwrap_or(GlitchCopy {
            opacity: 0.75,
            dx,
            dy,
            clip_top: top,
            clip_bottom: bottom,
        }))
        .map(|c| GlitchCopy { opacity: 0.75, ..c })
    };
    GlitchPhase {
        mint: with_hover(mint, (-2.0, 1.0, 12.0, 58.0)),
        sky: with_hover(sky, (2.0, -1.0, 40.0, 30.0)),
    }
}
