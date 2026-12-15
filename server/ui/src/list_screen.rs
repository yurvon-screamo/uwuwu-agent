//! Экран-список (аудит лэйаута, P0-4): шапка страницы и тело по
//! состоянию чтения — один каркас для проектов, устройств, подключений
//! и секретов. Прежде каждый экран руками собирал «счётчик прочитанных
//! строк → действие → page_header → match по состоянию».

use crate::load::Load;
use crate::page::{page_header, PageHead};

/// Шапка экрана-списка.
pub(crate) struct ListHead<'a> {
    pub title: &'a str,
    pub glitch: bool,
    /// Счётчик строк («3 устройства»).
    pub count: fn(usize) -> String,
    /// Нулевой счётчик — плашкой пустого экрана эталона (проекты,
    /// устройства, OAuth; у секретов эталон держит plain).
    pub chip_zero: bool,
    /// Первичное действие шапки; скрыто, пока список пуст — кнопка
    /// живёт в карточке пустого состояния (#2551 S6).
    pub action: Option<(&'a str, &'a str)>,
}

/// Рисует шапку (заголовок, счётчик прочитанных строк, действие) и тело
/// по состоянию чтения; возвращает клик по действию шапки.
pub(crate) fn list_screen<T>(
    ui: &mut egui::Ui,
    head: ListHead<'_>,
    load: &Load<Vec<T>>,
    body: impl FnOnce(&mut egui::Ui, &[T]),
) -> bool {
    let rows = load.get();
    let count_text = rows.map(|rows| (head.count)(rows.len()));
    let action = match (rows.filter(|rows| !rows.is_empty()), head.action) {
        (Some(_), Some(action)) => Some(action),
        _ => None,
    };
    let clicked = page_header(
        ui,
        PageHead {
            title: head.title,
            glitch: head.glitch,
            count_text,
            count_chip_zero: head.chip_zero,
            action,
            eyebrow: None,
            separator: true,
            inline_action_mobile: false,
        },
    );
    crate::widgets::load_body(ui, load, |ui, rows: &Vec<T>| body(ui, rows));
    clicked
}
