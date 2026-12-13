//! Фоновая атмосфера Precision Dark (#2370): слои макета Stitch поверх
//! базового BG — radial glows (mint слева сверху, sky справа сверху),
//! dot-matrix grid 24px и тонкие scanlines. Панели поверх рисуются
//! полупрозрачными, поэтому точки и свечения просвечивают сквозь них,
//! как `backdrop-blur`-слои в CSS-оригинале (самого blur у egui для
//! уже нарисованного канваса нет — слоистость даёт ту же глубину).

use crate::theme;
use egui::{Color32, CornerRadius, Painter, Pos2, Rect, Stroke};

const DOT_STEP: f32 = 24.0;

/// Радиальное свечение одним mesh-веером: пиковая альфа 64/255 (около
/// 25%) в центре, линейный спад к нулю на радиусе — без ступенчатых колец.
/// Уровень макета: пятна свечения читаются на доске, но не спорят с текстом.
fn glow(painter: &Painter, center: Pos2, radius: f32, color: Color32, peak: u8) {
    const SEG: usize = 40;
    let peak = peak;
    let mut mesh = egui::epaint::Mesh::default();
    mesh.vertices.push(egui::epaint::Vertex {
        pos: center,
        color: theme::alpha(color, peak),
        uv: Pos2::ZERO,
    });
    for i in 0..SEG {
        let a = i as f32 / SEG as f32 * std::f32::consts::TAU;
        mesh.vertices.push(egui::epaint::Vertex {
            pos: center + egui::vec2(a.cos() * radius, a.sin() * radius),
            color: theme::alpha(color, 0),
            uv: Pos2::ZERO,
        });
    }
    for i in 0..SEG {
        let a = (1 + i) as u32;
        let b = (1 + (i + 1) % SEG) as u32;
        mesh.indices.extend([0, a, b]);
    }
    painter.add(mesh);
}

pub fn paint(painter: &Painter, rect: Rect) {
    painter.rect_filled(rect, CornerRadius::ZERO, theme::BG);
    // Центры у верхних углов экрана (как пятна в макете): верх доски
    // в зоне заметного свечения, спад — к середине экрана.
    let tl = Pos2::new(
        rect.left() + rect.width() * 0.10,
        rect.top() + rect.height() * 0.04,
    );
    let tr = Pos2::new(
        rect.right() - rect.width() * 0.08,
        rect.top() + rect.height() * 0.02,
    );
    glow(painter, tl, rect.width() * 0.52, theme::MINT, 82);
    glow(painter, tr, rect.width() * 0.40, theme::SKY, 56);
    // Средние пятна эталона (A1 #2421): приглушённые круги в глубине
    // доски — без блюра egui слои градиента дают то же свечение.
    let ml = Pos2::new(
        rect.left() + rect.width() * 0.20,
        rect.top() + rect.height() * 0.68,
    );
    let mr = Pos2::new(
        rect.right() - rect.width() * 0.16,
        rect.top() + rect.height() * 0.75,
    );
    glow(painter, ml, rect.width() * 0.34, theme::MINT, 42);
    glow(painter, mr, rect.width() * 0.30, theme::LAVENDER, 34);

    // Dot-matrix: точки 1px каждые 24px, полупрозрачно — видны сквозь
    // полупрозрачные панели, как в макете.
    let dot = theme::alpha(theme::BORDER, 165);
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
