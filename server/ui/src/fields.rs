//! Примитивы полей модалок (#2425 ревью кода): подпись над вводом,
//! комбобоксы и чекбокс-панели единым местом для всех модалок.

use super::app::{enum_combo_w, ComboCfg};
use crate::widgets;

/// Заголовок модалки создания/редактирования одним местом: обе формы
/// (цель, расписание) называют пары «новая/редактировать» одинаково.
pub(crate) fn modal_title(editing: bool, new: &'static str, edit: &'static str) -> &'static str {
    if editing {
        edit
    } else {
        new
    }
}

/// Поле модалки одним блоком: подпись сверху, ввод — от вызывающего;
/// id подписи пробрасывается в контрол (`labelled_by`, #2371).
pub(crate) fn field(ui: &mut egui::Ui, label: &str, value: impl FnOnce(&mut egui::Ui, egui::Id)) {
    let lab = widgets::field_label(ui, label);
    ui.add_space(crate::theme::SPACE_4);
    let lab_id = lab.id;
    value(ui, lab_id);
    ui.add_space(crate::theme::SPACE_12);
}

/// То же поле с подписью обычным регистром (модалка секрета, #2551 S6).
pub(crate) fn field_plain(
    ui: &mut egui::Ui,
    label: &str,
    value: impl FnOnce(&mut egui::Ui, egui::Id),
) {
    let lab = widgets::field_label_plain(ui, label);
    ui.add_space(crate::theme::SPACE_4);
    let lab_id = lab.id;
    value(ui, lab_id);
    ui.add_space(crate::theme::SPACE_12);
}

/// Комбобокс со списком известных значений (E3 #2421: проект/агент
/// расписания — выбор, а не свободный текст); текущее значение вне
/// списка подмешивается первым, чтобы поле не теряло смысл.
pub(crate) fn text_combo(
    ui: &mut egui::Ui,
    cfg: ComboCfg,
    value: &mut String,
    mut options: Vec<String>,
) {
    if !options.contains(value) {
        options.insert(0, value.clone());
    }
    // Значение гарантировано в списке: отсутствующее вставлено первым
    // выше, поэтому поиск с fallback здесь был бы мёртвой веткой.
    let selected = value.clone();
    let resp = egui::ComboBox::from_id_salt(cfg.id)
        .selected_text(selected)
        .width(cfg.width)
        .show_ui(ui, |ui| {
            for opt in &options {
                ui.selectable_value(value, opt.clone(), opt.clone());
            }
        })
        .response;
    // Тонкий шеврон пейтером, как у enum-селектов модалок.
    crate::widgets::combo_chevron(ui, resp.rect);
    if let Some(lab) = cfg.label_id {
        resp.labelled_by(lab);
    }
}

/// Однострочное текстовое поле модалки: подпись + ввод на всю ширину,
/// опционально моноширинно и/или задизейблено (имя крона при правке).
/// Подсказка (#2443) — явным приглушённым RichText: строковый hint
/// красился override-цветом TEXT и не отличался от введённого текста.
/// Конфигурация однострочного поля модалки (прецедент AttachFieldCfg).
pub(crate) struct TextFieldCfg<'a> {
    pub label: &'a str,
    pub mono: bool,
    pub enabled: bool,
    pub hint: &'a str,
}

/// Однострочное поле с подписью обычным регистром (секрет, #2551 S6).
pub(crate) fn text_field_plain(ui: &mut egui::Ui, cfg: TextFieldCfg, value: &mut String) {
    field_plain(ui, cfg.label, |ui, lab| {
        ui.add_enabled_ui(cfg.enabled, |ui| {
            let mut edit = egui::TextEdit::singleline(value)
                .hint_text(egui::RichText::new(cfg.hint.to_string()).color(crate::theme::TEXT_DIM))
                .desired_width(f32::INFINITY);
            if cfg.mono {
                edit = edit.font(egui::FontId::monospace(crate::theme::TEXT_13));
            }
            ui.add(edit).labelled_by(lab);
        });
    });
}

pub(crate) fn text_field(ui: &mut egui::Ui, cfg: TextFieldCfg, value: &mut String) {
    field(ui, cfg.label, |ui, lab| {
        ui.add_enabled_ui(cfg.enabled, |ui| {
            let mut edit = egui::TextEdit::singleline(value)
                .hint_text(egui::RichText::new(cfg.hint.to_string()).color(crate::theme::TEXT_DIM))
                .desired_width(f32::INFINITY);
            if cfg.mono {
                edit = edit.font(egui::FontId::monospace(crate::theme::TEXT_13));
            }
            ui.add(edit).labelled_by(lab);
        });
    });
}

/// Конфигурация enum-поля модалки (`enum_field`).
pub(crate) struct EnumFieldCfg<'a> {
    pub label: &'a str,
    pub id: &'a str,
    pub opts: &'a [(&'a str, &'a str)],
    /// Глубина при direct/draft задизейблена (#2372).
    pub enabled: bool,
}

/// Enum-комбобокс полем модалки на всю ширину колонки.
pub(crate) fn enum_field(ui: &mut egui::Ui, cfg: EnumFieldCfg, value: &mut String) {
    field(ui, cfg.label, |ui, lab| {
        ui.add_enabled_ui(cfg.enabled, |ui| {
            let w = ui.available_width();
            enum_combo_w(
                ui,
                ComboCfg {
                    id: cfg.id,
                    width: w,
                    label_id: Some(lab),
                },
                value,
                cfg.opts,
            );
        });
    });
}
