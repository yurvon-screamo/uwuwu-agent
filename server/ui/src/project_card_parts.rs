//! Части карточки проекта: метрики, шапка, усечение (#2937).

use crate::theme;
use egui::RichText;

/// Полная ширина рамки сверх тела: поля 2×16 и обводка 2×1.
pub(crate) const FRAME_CHROME: f32 = theme::SPACE_16 * 2.0 + 2.0;

pub(crate) fn metric_items(
    p: &crate::api::ProjectRow,
    dot_before_time: bool,
) -> Vec<(String, egui::Color32)> {
    let mut v: Vec<(String, egui::Color32)> = Vec::new();
    if p.needs_attention_count > 0 {
        v.push((
            crate::widgets::plural(
                p.needs_attention_count.max(0) as usize,
                "требует внимания",
                "требуют внимания",
                "требуют внимания",
            ),
            theme::ERROR,
        ));
    }
    v.push((format!("{} в работе", p.in_work_count), theme::SKY));
    v.push((
        crate::widgets::plural(p.total_count.max(0) as usize, "задача", "задачи", "задач"),
        theme::TEXT_DIM,
    ));
    if let Some(rel) = p
        .last_activity_ms
        .and_then(|ms| crate::api::relative_ru(ms, crate::api::now_ms()))
    {
        if dot_before_time {
            v.push(("·".to_string(), theme::TEXT_DIM));
        }
        v.push((rel, theme::TEXT_DIM));
    }
    v
}

pub(crate) fn metric_labels(ui: &mut egui::Ui, items: &[(String, egui::Color32)]) {
    for (text, color) in items {
        ui.label(
            RichText::new(text.as_str())
                .monospace()
                .size(theme::TEXT_11)
                .color(*color),
        );
    }
}

pub(crate) fn measure_metrics(
    ui: &egui::Ui,
    items: &[(String, egui::Color32)],
) -> (Vec<egui::Vec2>, f32) {
    let sizes = ui.ctx().fonts_mut(|f| {
        items
            .iter()
            .map(|(t, _)| {
                f.layout_no_wrap(
                    t.clone(),
                    egui::FontId::monospace(theme::TEXT_11),
                    egui::Color32::WHITE,
                )
                .size()
            })
            .collect::<Vec<_>>()
    });
    let line_h = sizes.iter().map(|s| s.y).fold(0.0_f32, f32::max);
    (sizes, line_h)
}

pub(crate) fn wrapped_height(sizes: &[egui::Vec2], line_h: f32, width: f32) -> f32 {
    let (mut lines, mut line_w) = (1.0_f32, 0.0_f32);
    for s in sizes {
        let need = if line_w <= 0.0 {
            s.x
        } else {
            line_w + 8.0 + s.x
        };
        if need > width && line_w > 0.0 {
            lines += 1.0;
            line_w = s.x;
        } else {
            line_w = need;
        }
    }
    lines * line_h
}

pub(crate) fn header_height(ui: &egui::Ui, p: &crate::api::ProjectRow) -> f32 {
    let body_font = egui::TextStyle::Body.resolve(ui.style());
    ui.ctx().fonts_mut(|f| {
        let name_h = f
            .layout_no_wrap(
                p.name.clone(),
                egui::FontId::new(
                    theme::TEXT_18,
                    egui::FontFamily::Name(theme::MEDIUM_FAMILY.into()),
                ),
                egui::Color32::WHITE,
            )
            .size()
            .y;
        let glyph_h = f
            .layout_no_wrap(
                "◈".to_string(),
                egui::FontId::new(body_font.size, egui::FontFamily::Monospace),
                egui::Color32::WHITE,
            )
            .size()
            .y;
        name_h.max(glyph_h).max(16.0)
    })
}

pub(crate) fn arrow(ui: &mut egui::Ui) {
    ui.label(
        RichText::new("→")
            .size(theme::TEXT_12)
            .color(theme::TEXT_DIM),
    );
}

pub(crate) fn arrow_width(ui: &egui::Ui) -> f32 {
    ui.ctx().fonts_mut(|f| {
        f.layout_no_wrap(
            "→".to_string(),
            egui::FontId::proportional(theme::TEXT_12),
            egui::Color32::WHITE,
        )
        .size()
        .x
    })
}

fn text_width(ui: &egui::Ui, text: &str, font: egui::FontId) -> f32 {
    ui.ctx().fonts_mut(|f| {
        f.layout_no_wrap(text.to_string(), font, egui::Color32::WHITE)
            .size()
            .x
    })
}

fn trunc_label(ui: &mut egui::Ui, rich: RichText, w: f32) {
    ui.allocate_ui_with_layout(
        egui::vec2(w, 0.0),
        egui::Layout::left_to_right(egui::Align::Min),
        |ui| {
            ui.add(egui::Label::new(rich).truncate());
        },
    );
}

/// Шапка карточки: ширины из `width`, устройство урезается первым.
fn project_header(ui: &mut egui::Ui, p: &crate::api::ProjectRow, width: f32) {
    let sp = ui.spacing().item_spacing.x;
    let glyph_w = text_width(ui, "◈", egui::FontId::monospace(theme::TEXT_11));
    let (name_w, device_w) = match &p.device {
        Some(device) => {
            let dev_full = text_width(ui, device, egui::FontId::monospace(theme::TEXT_11));
            let fixed = glyph_w + sp * 3.0 + 16.0;
            let dev_w = dev_full.min((width - fixed - 40.0).max(24.0));
            ((width - fixed - dev_w).max(40.0), dev_w)
        }
        None => ((width - glyph_w - sp).max(40.0), 0.0),
    };
    ui.label(
        RichText::new("◈")
            .monospace()
            .size(theme::TEXT_11)
            .color(theme::MINT),
    );
    trunc_label(
        ui,
        theme::medium(&p.name, theme::TEXT_18, theme::TEXT),
        name_w,
    );
    if let Some(device) = &p.device {
        crate::icons::monitor_icon(ui, 16.0);
        trunc_label(
            ui,
            RichText::new(device.clone())
                .monospace()
                .size(theme::TEXT_11)
                .color(theme::SKY),
            device_w,
        );
    }
}

pub(crate) fn header_row(ui: &mut egui::Ui, p: &crate::api::ProjectRow, width: f32, header_h: f32) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, header_h),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| project_header(ui, p, width),
    );
}
