//! Общие виджеты макета Stitch (#2370): пилюли, кнопки, eyebrow-строки,
//! счётчики, модальное окно (дим-подложка + шапка с × + футер).
//! Геометрия — только нативные примитивы egui (Frame/horizontal/Grid),
//! ручной раскладки по пикселям здесь нет, кроме самого окна модалки.

use crate::button::{Btn, Icon};
pub use crate::soft_breaks::soft_breaks;
use crate::soft_breaks::{percent_decode_display, soft_breaks_markdown};
use crate::theme::{self, Pill};
use egui::{
    Align2, Area, Color32, CornerRadius, Id, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke,
};
/// Лейбл с Wrap для текста после [`soft_breaks`]: перенос по пробелам
/// и мягким точкам, без разрыва обычных слов.
pub fn wrap_label(ui: &mut egui::Ui, text: RichText) -> egui::Response {
    ui.add(egui::Label::new(text).wrap_mode(egui::TextWrapMode::Wrap))
}

/// Тело markdown карточки/комментариев с кеглем макета: основной текст
/// 16pt (дефолтный Body у egui-коммонмарка мельче мокетного ~16px).
/// Текст проходит soft_breaks_markdown (#2397-overflow-2).
pub fn markdown(ui: &mut egui::Ui, state: &mut egui_commonmark::CommonMarkCache, md: &str) {
    // Известный предел egui_commonmark (#2654 S6, поименованное
    // отклонение): маркеры упорядоченного списка рисует
    // number_point бэкенда по центру аллокации высотой Body —
    // цифра садится выше базовой линии пункта (на снимке
    // public-read выглядит верхним индексом). Фикс — только
    // патч/замена зависимости, вне стека этой задачи.
    let md = soft_breaks_markdown(md);
    // Ширина панели на входе (#3148): Grid таблицы расширяет max_rect
    // Ui за пределы панели, и следующий prose берёт расширенную ширину
    // — текст переносился по ширине окна и уезжал за правый край
    // панели. Захваченную ширину переутверждаем перед каждым сегментом.
    let avail = ui.available_width();
    ui.scope(|ui| {
        if avail.is_finite() {
            ui.set_max_width(avail);
        }
        ui.style_mut().text_styles.insert(
            egui::TextStyle::Body,
            egui::FontId::proportional(theme::TEXT_16),
        );
        // Блочные картинки — своим виджетом с рамкой (#2443 ревью C2):
        // commonmark рисует голый прямоугольник без имени и аффорданса
        // открытия. Inline-embed в середине абзаца не режем.
        // (wrap_mode BreakAnywhere в egui нет — см. soft_breaks_markdown #2449.)
        for seg in split_md_blocks(&md) {
            if avail.is_finite() {
                ui.set_max_width(avail);
            }
            match seg {
                MdSeg::Text(text) => {
                    if !text.trim().is_empty() {
                        egui_commonmark::CommonMarkViewer::new().show(ui, state, &text);
                    }
                }
                MdSeg::Image { alt, url } => framed_image(ui, &alt, &url),
                MdSeg::Table { header, rows } => table_block(ui, state, &header, &rows),
            }
        }
    });
}

enum MdSeg {
    Text(String),
    Image {
        alt: String,
        url: String,
    },
    Table {
        header: Vec<String>,
        rows: Vec<Vec<String>>,
    },
}

/// Режет markdown на текст/картинки/таблицы: таблицы рендерит
/// [`table_block`] своим Grid'ом (ширины колонок — по самому широкому
/// слову каждой колонки), потому что egui_commonmark 0.26 определяет
/// ширину колонок по заголовку и длинные данные залезают под
/// следующую колонку (#3130). Внутри fenced-блоков и blockquote
/// таблицы не режутся — их путь прежний (commonmark).
fn split_md_blocks(md: &str) -> Vec<MdSeg> {
    // Смещения строк — префиксные суммы длин чанков split_inclusive:
    // резы по границам строк всегда на границах char (#3147: прежний
    // ручной счёт дважды учитывал заголовок таблицы и резал внутри
    // многобайтового символа — panic открытия карточки).
    let chunks: Vec<&str> = md.split_inclusive('\n').collect();
    let mut starts: Vec<usize> = Vec::with_capacity(chunks.len() + 1);
    let mut acc = 0usize;
    for chunk in &chunks {
        starts.push(acc);
        acc += chunk.len();
    }
    starts.push(acc);
    let lines: Vec<&str> = chunks
        .iter()
        .map(|c| {
            let c = c.strip_suffix('\n').unwrap_or(c);
            c.strip_suffix('\r').unwrap_or(c)
        })
        .collect();
    let mut segs: Vec<MdSeg> = Vec::new();
    let mut text_start = 0usize;
    let mut in_fence = false;
    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i];
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            i += 1;
            continue;
        }
        if !in_fence {
            if let Some((header, rows, consumed)) = parse_table_at(&lines, i) {
                let line_start = starts[i];
                if line_start > text_start {
                    segs.extend(split_block_images(&md[text_start..line_start]));
                }
                segs.push(MdSeg::Table { header, rows });
                text_start = *starts.get(i + consumed).unwrap_or(&md.len());
                i += consumed;
                continue;
            }
        }
        i += 1;
    }
    if text_start < md.len() {
        segs.extend(split_block_images(&md[text_start..]));
    }
    segs
}
fn split_row_cells(line: &str) -> Vec<String> {
    let t = line.trim().trim_start_matches('|').trim_end_matches('|');
    t.split('|').map(|c| c.trim().to_string()).collect()
}

fn is_delimiter_row(line: &str) -> bool {
    let cells = split_row_cells(line);
    !cells.is_empty()
        && cells.iter().all(|c| {
            let c = c.trim().trim_matches(':');
            !c.is_empty() && c.chars().all(|ch| ch == '-')
        })
}

/// Таблица с позиции `i` (заголовок + разделитель + строки `|…|`):
/// (header, rows, строкconsumed).null — не таблица.
fn parse_table_at(lines: &[&str], i: usize) -> Option<(Vec<String>, Vec<Vec<String>>, usize)> {
    let header_line = lines.get(i)?;
    if !header_line.trim_start().starts_with('|') {
        return None;
    }
    let delim = lines.get(i + 1)?;
    if !is_delimiter_row(delim) {
        return None;
    }
    let header = split_row_cells(header_line);
    if header.len() != split_row_cells(delim).len() {
        return None;
    }
    let mut rows = Vec::new();
    let mut consumed = 2usize;
    while let Some(row_line) = lines.get(i + consumed) {
        if !row_line.trim_start().starts_with('|') {
            break;
        }
        let mut cells = split_row_cells(row_line);
        cells.resize(header.len(), String::new());
        rows.push(cells);
        consumed += 1;
    }
    Some((header, rows, consumed))
}

/// Ширины колонок таблицы: самое широкое слово ячейки — минимум
/// (иначе слово не влезет и залезает под следующую колонку),
/// распределение полного желаемого — пропорционально доступной ширине.
fn table_column_widths(ui: &egui::Ui, header: &[String], rows: &[Vec<String>]) -> Vec<f32> {
    let cols = header.len();
    let font = egui::FontId::proportional(theme::TEXT_16);
    let mut widest_word = vec![0.0f32; cols];
    let mut widest_full = vec![0.0f32; cols];
    let cells: Vec<&String> = header
        .iter()
        .chain(rows.iter().flat_map(|r| r.iter()))
        .collect();
    ui.ctx().fonts_mut(|fonts| {
        for (idx, text) in cells.iter().enumerate() {
            let ci = idx % cols.max(1);
            if cols == 0 {
                break;
            }
            let full = fonts
                .layout_no_wrap(text.to_string(), font.clone(), Color32::TRANSPARENT)
                .size()
                .x;
            widest_full[ci] = widest_full[ci].max(full);
            for word in text.split_whitespace() {
                let w = fonts
                    .layout_no_wrap(word.to_string(), font.clone(), Color32::TRANSPARENT)
                    .size()
                    .x;
                widest_word[ci] = widest_word[ci].max(w);
            }
        }
    });
    const PAD: f32 = 12.0;
    // Минимум колонки — её самое широкое слово (+паддинг): слово обязано
    // влезать, пока сумма минимумов помещается в доступную ширину.
    let mins: Vec<f32> = widest_word.iter().map(|w| w + PAD).collect();
    // Жёсткий кап (#3148): сумма колонок не превышает доступную ширину
    // (минус межколоночные отступы Grid) — иначе Grid раздвигает панель
    // за вьюпорт, и prose после таблицы переносится по расширенной
    // ширине за правый край экрана. Минимум-слово здесь уступает капу:
    // длинные токены уже несут soft-breaks из soft_breaks_markdown.
    let spacing_reserve = 8.0 * cols.saturating_sub(1) as f32;
    let avail = (ui.available_width() - spacing_reserve).max(1.0);
    let fulls: Vec<f32> = widest_full.iter().map(|w| w + PAD).collect();
    let fits: Vec<f32> = fulls
        .into_iter()
        .zip(mins.clone())
        .map(|(f, m)| f.max(m))
        .collect();
    let sum: f32 = fits.iter().sum();
    if sum <= avail || sum == 0.0 {
        return fits;
    }
    // Water-filling: сначала минимум-слово каждой колонки, остаток
    // распределяется пропорционально (желаемое − минимум). Пропорциональное
    // сжатие целиком ломало короткие колонки посреди слова (#3148 снимок).
    let sum_min: f32 = mins.iter().sum();
    if sum_min >= avail {
        return mins.into_iter().map(|m| m * avail / sum_min).collect();
    }
    let extra_pool = avail - sum_min;
    let extra_want: Vec<f32> = fits
        .iter()
        .zip(mins.iter())
        .map(|(f, m)| (f - m).max(0.0))
        .collect();
    let sum_extra: f32 = extra_want.iter().sum();
    if sum_extra == 0.0 {
        return mins;
    }
    mins.into_iter()
        .zip(extra_want)
        .map(|(m, e)| m + extra_pool * e / sum_extra)
        .collect()
}

fn table_cell(
    ui: &mut egui::Ui,
    state: &mut egui_commonmark::CommonMarkCache,
    text: &str,
    width: f32,
) {
    // Вертикальная обёртка (#3176): viewer — блочный рендер; в horizontal
    // Ui аллокация высоты лейбла не учитывала перенос по ширине колонки
    // (вторая строка налезала на следующую строку Grid на широкой карточке).
    ui.vertical(|ui| {
        ui.set_width(width);
        ui.set_max_width(width);
        egui_commonmark::CommonMarkViewer::new().show(ui, state, text);
    });
}

/// Блочная таблица своим Grid'ом (#3130): ширины колонок заданы
/// заголовку явно (Grid берёт ширины по первой строке), данные
/// переносятся внутри отведённой ширины и не залезают под соседа.
fn table_block(
    ui: &mut egui::Ui,
    state: &mut egui_commonmark::CommonMarkCache,
    header: &[String],
    rows: &[Vec<String>],
) {
    use std::hash::Hasher as _;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash_slice(header, &mut hasher);
    std::hash::Hash::hash_slice(rows, &mut hasher);
    let id = ui.make_persistent_id(("_table3130", hasher.finish()));
    egui::Frame::group(ui.style()).show(ui, |ui| {
        // Ширины — от внутренней ширины Frame (уже минус его margin):
        // внешняя доступная ширина + margin рамки раздувала таблицу
        // и max_rect следующего prose за пределы панели (#3148).
        let inner_avail = ui.available_width();
        if inner_avail.is_finite() {
            ui.set_max_width(inner_avail);
        }
        let widths = table_column_widths(ui, header, rows);
        egui::Grid::new(id).striped(true).show(ui, |ui| {
            for (ci, cell) in header.iter().enumerate() {
                table_cell(ui, state, cell, widths[ci]);
            }
            ui.end_row();
            for row in rows {
                for (ci, w) in widths.iter().enumerate() {
                    let cell = row.get(ci).map(String::as_str).unwrap_or("");
                    table_cell(ui, state, cell, *w);
                }
                ui.end_row();
            }
        });
    });
}

/// Режет markdown по блочным `![alt](url)` (начало строки): текст —
/// обычному рендеру, картинки — [`framed_image`].
fn split_block_images(md: &str) -> Vec<MdSeg> {
    let mut segs = Vec::new();
    let mut rest = md;
    loop {
        let Some((alt, url, (total, bang))) = find_block_image(rest) else {
            if !rest.is_empty() {
                segs.push(MdSeg::Text(rest.to_string()));
            }
            return segs;
        };
        if bang > 0 {
            segs.push(MdSeg::Text(rest[..bang].to_string()));
        }
        segs.push(MdSeg::Image { alt, url });
        rest = &rest[total..];
    }
}

/// Внутри ли fenced code block позиция `pos` в начале строки:
/// состояние — чётность строк-заборов ``` перед позицией.
fn inside_fence(s: &str) -> impl Fn(usize) -> bool + '_ {
    move |pos: usize| {
        let mut in_fence = false;
        for line in s[..pos].lines() {
            if line.trim_start().starts_with("```") {
                in_fence = !in_fence;
            }
        }
        in_fence
    }
}

/// Разбор destination картинки после `](`: url (в <…> или голый, со
/// сбалансированными скобками) и опциональный заголовок в кавычках.
/// Возвращает (url, байт после закрывающей скобки embed).
fn parse_image_dest(dest: &str) -> Option<(String, usize)> {
    let mut i = 0usize;
    let bytes = dest.as_bytes();
    let skip_ws = |i: &mut usize| {
        while *i < bytes.len() && (bytes[*i] as char).is_whitespace() {
            *i += 1;
        }
    };
    skip_ws(&mut i);
    let url = if bytes.get(i) == Some(&b'<') {
        let end = dest[i..].find('>')? + i;
        let u = dest[i + 1..end].to_string();
        i = end + 1;
        u
    } else {
        let start = i;
        let mut depth = 0i32;
        while i < bytes.len() {
            match bytes[i] {
                b'(' => depth += 1,
                b')' => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                b if (b as char).is_whitespace() && depth == 0 => break,
                _ => {}
            }
            i += 1;
        }
        if depth != 0 {
            return None;
        }
        dest[start..i].to_string()
    };
    skip_ws(&mut i);
    // Опциональный заголовок: "…", '…' или (…) — до закрывающей скобки embed.
    match bytes.get(i) {
        Some(&b'"') | Some(&b'\'') => {
            let q = bytes[i];
            i += 1;
            while i < bytes.len() && bytes[i] != q {
                i += 1;
            }
            if i >= bytes.len() {
                return None;
            }
            i += 1;
            skip_ws(&mut i);
        }
        Some(&b'(') => {
            let end = dest[i..].find(')')? + i;
            i = end + 1;
            skip_ws(&mut i);
        }
        _ => {}
    }
    if bytes.get(i) != Some(&b')') {
        return None;
    }
    Some((url, i + 1))
}

/// Первый блочный embed вне fenced-блоков: (alt, url, (конец, начало)).
fn find_block_image(s: &str) -> Option<(String, String, (usize, usize))> {
    let mut from = 0;
    while let Some(rel) = s[from..].find("![") {
        let bang = from + rel;
        if (bang > 0 && !s[..bang].ends_with('\n')) || inside_fence(s)(bang) {
            from = bang + 2;
            continue;
        }
        let after_alt = &s[bang + 2..];
        let alt_end = after_alt.find("](")?;
        let alt = after_alt[..alt_end].to_string();
        let (url, consumed_dest) = parse_image_dest(&after_alt[alt_end + 2..])?;
        let total = bang + 2 + alt_end + 2 + consumed_dest;
        return Some((alt, url, (total, bang)));
    }
    None
}

/// Картинка markdown с рамкой, подписью имени и открытием по клику
/// (#2443): единый аффорданс у вложений в тексте. Крестика в
/// чтении нет (#2654 S6: в эталоне × только при редактировании;
/// прежняя кнопка-открывалка читалась как удаление).
pub(crate) fn framed_image(ui: &mut egui::Ui, alt: &str, url: &str) {
    let _ = framed_image_inner(ui, alt, url, false, None);
}

/// Та же карточка в режиме редактирования (#2654 S6): превью
/// во всю ширину высотой `preview_h` и крестик снятия вложения
/// в футере. Возвращает клик по крестику.
pub(crate) fn framed_image_editable(
    ui: &mut egui::Ui,
    alt: &str,
    url: &str,
    preview_h: f32,
) -> bool {
    framed_image_inner(ui, alt, url, true, Some(preview_h))
}

/// Подпись картинки эталона (#2692 разрез сложности
/// framed_image_inner): alt или имя файла из URL, percent-decoded.
fn framed_caption(alt: &str, url: &str) -> String {
    let raw = if alt.trim().is_empty() {
        url.rsplit('/').next().unwrap_or(url).to_string()
    } else {
        alt.to_string()
    };
    percent_decode_display(&raw)
}

/// Размер картинки по колонке (#2692 разрез сложности): превью —
/// во всю ширину заданной высоты, иначе натуральный размер с
/// клампом по ширине, без текстуры — во всю фракцию.
fn framed_sized_image(
    img: egui::Image<'_>,
    avail_w: f32,
    tex_size: Option<egui::Vec2>,
    preview_h: Option<f32>,
) -> egui::Image<'_> {
    match preview_h {
        Some(h) => img.fit_to_exact_size(egui::vec2(avail_w, h)),
        None => match tex_size {
            Some(s) if s.x > 0.0 && s.y > 0.0 => {
                let scale = (avail_w / s.x).min(1.0);
                img.fit_to_exact_size(egui::vec2(s.x * scale, s.y * scale))
            }
            _ => img.fit_to_fraction(egui::vec2(1.0, 1.0)),
        },
    }
}

fn framed_image_inner(
    ui: &mut egui::Ui,
    alt: &str,
    url: &str,
    editable: bool,
    preview_h: Option<f32>,
) -> bool {
    let caption = framed_caption(alt, url);
    let mut removed = false;
    crate::page::card_frame(theme::SURFACE_LOW)
        .inner_margin(theme::inset_all(theme::SPACE_8))
        .show(ui, |ui| {
            ui.vertical(|ui| {
                // Естественный размер картинки с клампом по ширине
                // колонки (#2551 S7): маленькая картинка не
                // растягивается на всю колонку (прежний
                // fit_to_fraction(1,1) — дефект аудита). В
                // редактировании превью — во всю ширину заданной
                // высоты (h-40 object-cover эталона, #2654 S6).
                let avail_w = ui.available_width();
                let img = egui::Image::from_uri(url).sense(Sense::click());
                let tex_size = img
                    .load_for_size(ui.ctx(), egui::vec2(avail_w, f32::INFINITY))
                    .ok()
                    .and_then(|poll| poll.size());
                let resolution = tex_size.map(|s| format!("{}×{}", s.x as u32, s.y as u32));
                let img = framed_sized_image(img, avail_w, tex_size, preview_h);
                let resp = ui.add(img);
                resp.clone()
                    .accessible_name(format!("Изображение: {caption}"));
                resp.clone().on_hover_text("Открыть изображение");
                resp.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
                if resp.clicked() {
                    ui.ctx().open_url(egui::OpenUrl {
                        url: url.to_string(),
                        new_tab: true,
                    });
                }
                ui.add_space(theme::SPACE_4);
                // Футер эталона: имя файла слева, разрешение справа;
                // крестик снятия — только в редактировании.
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(&caption)
                            .size(theme::TEXT_12)
                            .color(theme::TEXT_DIM),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if editable
                            && text_button_named(
                                ui,
                                RichText::new("×").color(theme::TEXT_DIM),
                                &format!("Снять вложение {caption}"),
                            )
                        {
                            removed = true;
                        }
                        if let Some(res) = &resolution {
                            ui.add_space(theme::SPACE_8);
                            ui.label(
                                RichText::new(res)
                                    .monospace()
                                    .size(theme::TEXT_12)
                                    .color(theme::MINT),
                            );
                        }
                    });
                });
            });
        });
    ui.add_space(theme::SPACE_8);
    removed
}

/// Пилюля свойства (rounded-full): фон/рамка/текст из `theme::Pill`.
pub fn pill(ui: &mut egui::Ui, text: &str, p: &Pill) -> egui::Response {
    pill_sized(ui, text, p, false)
}

/// Пилюля с вариантом размера: компакт (#2443 ревью L1) — кегль 11pt
/// и поля 6px для узких колонок доски.
fn pill_sized(ui: &mut egui::Ui, text: &str, p: &Pill, compact: bool) -> egui::Response {
    let (size, pad_x) = if compact {
        (theme::TEXT_11, theme::SPACE_6)
    } else {
        (theme::TEXT_12, theme::SPACE_8)
    };
    egui::Frame::new()
        .fill(p.bg)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(crate::theme::RADIUS_TAG))
        .inner_margin(theme::inset(pad_x, theme::SPACE_1))
        .show(ui, |ui| {
            // Extend: пилюля берёт естественную ширину текста, иначе в
            // horizontal_wrapped подпись ломается по буквам (#2370).
            // Доступное имя с префиксом: текст пилюли совпадает с
            // заголовками колонок («Аналитика») — дерево не должно
            // путать свойство карточки с заголовком группы.
            let resp = ui.add(
                egui::Label::new(RichText::new(text).size(size).color(p.fg))
                    .wrap_mode(egui::TextWrapMode::Extend),
            );
            resp.accessible_name(format!("Свойство: {text}"));
        })
        .response
}

/// Ряд пилюль с ручной упаковкой по измеренной ширине текста:
/// `horizontal_wrapped` внутри Frame+ScrollArea не переносит строки
/// (доступная ширина там не ограничена), а пилюли обязаны влезать
/// в карточку целиком (макет, #2370).
pub fn pill_pack(ui: &mut egui::Ui, max_w: f32, items: Vec<(String, Pill)>) {
    // Узкая колонка (#2443 ревью L1): компактный размер пилюль и кап в
    // два ряда — хвост сворачивается в «+N» с ховер-подсказкой списка.
    let compact = max_w < crate::page::MIN_PILL_ROW;
    let (size, pad) = if compact {
        (theme::TEXT_11, theme::SPACE_14)
    } else {
        (theme::TEXT_12, theme::SPACE_18)
    };
    let text_w = |t: &str| {
        ui.ctx().fonts_mut(|f| {
            f.layout_no_wrap(
                t.to_string(),
                egui::FontId::proportional(size),
                Color32::WHITE,
            )
            .size()
            .x
        }) + pad // поля пилюли ×2 + рамка
    };
    // Раскрытие «+N» по клику (#2443 L3): состояние — egui memory по
    // авто-id пака; доступно и с тача/клавиатуры, не только hover.
    let expand_id = ui.next_auto_id().with("pill_expand");
    let expanded = ui
        .ctx()
        .data_mut(|d| *d.get_temp_mut_or_default::<bool>(expand_id));
    let (items, hidden) = if expanded {
        (items, Vec::new())
    } else {
        pill_capped(items, max_w, &text_w, compact)
    };
    let overflow = if hidden.is_empty() {
        None
    } else {
        Some(format!("+{}", hidden.len()))
    };
    let rows = pill_rows(items, max_w, &text_w);
    for (i, row) in rows.iter().enumerate() {
        if row.is_empty() {
            continue;
        }
        if i > 0 {
            ui.add_space(theme::SPACE_4);
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = theme::SPACE_6;
            for (t, p, oversize) in row {
                if *oversize {
                    pill_wrapped(ui, t, p, max_w);
                } else {
                    let resp = pill_sized(ui, t, p, compact);
                    if overflow.as_deref() == Some(t.as_str()) {
                        resp.clone()
                            .on_hover_text(format!("Ещё свойства: {}", hidden.join(", ")));
                        let click = resp.clone().interact(Sense::click());
                        let was_clicked = click.clicked();
                        click.clone().accessible_name(format!(
                            "Ещё свойства: {}. Показать все",
                            hidden.join(", ")
                        ));
                        click.on_hover_cursor(egui::CursorIcon::PointingHand);
                        if was_clicked {
                            ui.ctx().data_mut(|d| {
                                *d.get_temp_mut_or_default::<bool>(expand_id) = true;
                            });
                        }
                    }
                }
            }
        });
    }
}

/// Кап пилюль в два ряда для узкой колонки (#2443 ревью L1): возвращает
/// (показываемые, скрытые подписи). Широкая колонка и влезающие в два
/// ряда наборы не трогаются.
fn pill_capped(
    items: Vec<(String, Pill)>,
    max_w: f32,
    text_w: &dyn Fn(&str) -> f32,
    compact: bool,
) -> (Vec<(String, Pill)>, Vec<String>) {
    if !compact {
        return (items, Vec::new());
    }
    let all_rows = pill_rows(items.clone(), max_w, text_w);
    if all_rows.iter().filter(|r| !r.is_empty()).count() <= 2 {
        return (items, Vec::new());
    }
    let mut kept: Vec<(String, Pill)> = Vec::new();
    let mut hidden: Vec<String> = Vec::new();
    let mut rows_used = 1usize;
    let mut row_w = 0.0f32;
    for (t, p) in items {
        let w = text_w(&t);
        let oversize = w > max_w;
        if oversize {
            if row_w > 0.0 {
                rows_used += 1;
                row_w = 0.0;
            }
            if rows_used > 2 {
                hidden.push(t);
                continue;
            }
            kept.push((t, p));
            rows_used += 1;
            continue;
        }
        if row_w > 0.0 && row_w + 6.0 + w > max_w {
            rows_used += 1;
            row_w = 0.0;
        }
        if rows_used > 2 {
            hidden.push(t);
            continue;
        }
        if row_w > 0.0 {
            row_w += 6.0;
        }
        row_w += w;
        kept.push((t, p));
    }
    if !hidden.is_empty() {
        kept.push((format!("+{}", hidden.len()), theme::pill_dim()));
    }
    (kept, hidden)
}

/// Упаковка пилюль в строки по измеренной ширине; длинная пилюля
/// шире строки — в собственную строку с флагом переноса текста.
fn pill_rows(
    items: Vec<(String, Pill)>,
    max_w: f32,
    text_w: &dyn Fn(&str) -> f32,
) -> Vec<Vec<(String, Pill, bool)>> {
    let mut rows: Vec<Vec<(String, Pill, bool)>> = vec![Vec::new()];
    let mut row_w = 0.0f32;
    for (t, p) in items {
        let w = text_w(&t);
        let oversize = w > max_w;
        if oversize {
            if row_w > 0.0 {
                rows.push(Vec::new());
            }
            rows.last_mut().expect("rows seeded").push((t, p, true));
            rows.push(Vec::new());
            row_w = 0.0;
            continue;
        }
        if row_w > 0.0 && row_w + 6.0 + w > max_w {
            rows.push(Vec::new());
            row_w = 0.0;
        }
        if row_w > 0.0 {
            row_w += 6.0;
        }
        row_w += w;
        rows.last_mut().expect("rows seeded").push((t, p, false));
    }
    rows
}

/// Пилюля, ограниченная шириной строки: текст переносится внутри неё.
fn pill_wrapped(ui: &mut egui::Ui, text: &str, p: &Pill, max_w: f32) {
    egui::Frame::new()
        .fill(p.bg)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(crate::theme::RADIUS_TAG))
        .inner_margin(theme::inset(theme::SPACE_8, theme::SPACE_2))
        .show(ui, |ui| {
            ui.set_width((max_w - 18.0).max(40.0));
            let resp = ui.add(
                egui::Label::new(RichText::new(text).size(theme::TEXT_12).color(p.fg))
                    .wrap_mode(egui::TextWrapMode::Wrap),
            );
            resp.accessible_name(format!("Свойство: {text}"));
        });
}

/// Квадратный счётчик макета (рамка, моноширинная цифра).
pub fn count_chip(ui: &mut egui::Ui, text: &str, fg: Color32) {
    egui::Frame::new()
        .fill(theme::SURFACE_HIGH)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(CornerRadius::same(theme::RADIUS_TAG))
        .inner_margin(theme::inset(theme::SPACE_6, theme::SPACE_1))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text)
                    .monospace()
                    .size(theme::TEXT_12)
                    .color(fg),
            );
        });
}

/// Шапка аккордеона модалки эталона (#2654 S5, общий хелпер
/// модалок новой задачи и расписания): плашка во всю ширину,
/// заголовок+сводка слева, шеврон-шеврон справа. Анимации нет
/// (CollapsingHeader не успевал за кадрами харнесса) — открытость
/// в памяти Ui по соли, возврат каллбэком ниже не нужен: вызывающий
/// рисует тело при возвращённом `true` тем же кадром клика.
/// Сброс при закрытии модалки — [`accordion_reset`].
/// Заголовок аккордеона эталона: «ПАРАМЕТРЫ» + сводка значений
/// приглушённым моно-текстом (LayoutJob — паттерн project_label).
pub fn accordion_title_job(title: &str, summary: &str) -> egui::text::LayoutJob {
    use egui::text::{ByteIndex, LayoutSection};
    let fmt = |color| egui::TextFormat {
        font_id: egui::FontId::monospace(theme::TEXT_11),
        color,
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::default();
    for (text, color) in [
        (format!("{title}  "), theme::TEXT_DIM),
        (summary.to_string(), theme::TEXT_DIM),
    ] {
        let start = job.text.len();
        job.text.push_str(&text);
        job.sections.push(LayoutSection {
            leading_space: 0.0,
            byte_range: ByteIndex(start)..ByteIndex(start + text.len()),
            format: fmt(color),
        });
    }
    job
}

/// Атом шеврона 13×13 для кнопок-аккордеонов/тогглов (#2654 S9 —
/// один пейтер вместо трёх дословных копий): `open` — вверх
/// (свернуть), иначе вниз (развернуть).
pub fn chevron_atom(open: bool) -> egui::Atom<'static> {
    egui::Atom::paint(egui::vec2(13.0, 13.0), move |ui, args| {
        let c = args.rect.center();
        let w = 4.0;
        let h = 2.6;
        let stroke = Stroke::new(1.2, args.fallback_text_color);
        let dir = if open { 1.0 } else { -1.0 };
        ui.painter().line_segment(
            [
                egui::pos2(c.x - w, c.y + dir * h),
                egui::pos2(c.x, c.y - dir * h),
            ],
            stroke,
        );
        ui.painter().line_segment(
            [
                egui::pos2(c.x, c.y - dir * h),
                egui::pos2(c.x + w, c.y + dir * h),
            ],
            stroke,
        );
    })
}

pub fn accordion_header(ui: &mut egui::Ui, salt: &str, job: egui::text::LayoutJob) -> bool {
    let id = egui::Id::unique(("accordion", salt));
    let mut open = ui
        .ctx()
        .data_mut(|d| *d.get_temp_mut_or_default::<bool>(id));
    let mut atoms = egui::Atoms::new(());
    atoms.push_right(job);
    atoms.push_right(chevron_atom(open));
    let btn = egui::Button::new(atoms)
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE);
    let clicked = crate::page::card_frame(theme::SURFACE_LOW)
        .inner_margin(theme::inset(theme::SPACE_14, theme::SPACE_10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(btn).clicked()
        })
        .inner;
    if clicked {
        open = !open;
        ui.ctx().data_mut(|d| d.insert_temp(id, open));
    }
    open
}

/// Сброс аккордеона (`salt` вызывающего) в свёрнутое состояние —
/// модалка при следующем открытии начинается закрытой, как
/// пересозданный `details` эталона.
pub fn accordion_reset(ctx: &egui::Context, salt: &str) {
    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::unique(("accordion", salt)), false);
    });
}

/// Вертикальный 1px-разделитель между иконками действий макета
/// (#2531 S2): часть единого хелпера порядка кнопок. Высота —
/// строка ряда целиком (#2654 S5: короткая 14px палка у целей
/// расходилась с border-l кнопки удаления эталона).
pub fn icon_separator(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(1.0, 20.0), egui::Sense::hover());
    ui.painter().line_segment(
        [
            egui::pos2(rect.center().x, rect.top()),
            egui::pos2(rect.center().x, rect.bottom()),
        ],
        Stroke::new(1.0, theme::BORDER),
    );
}

/// Единый ряд иконок действий (#2531 S2): редактирование СЛЕВА,
/// разделитель, удаление СПРАВА — порядок задан сигнатурой, а не
/// ручным right_to_left у вызывающего (инверсия была классом багов
/// аудита: docs-mobile, devices-mobile, шапка карточки).
/// Ряд выделяется точной аллокацией (57px) с внутренним LTR:
/// порядок визуален в любом родительском потоке, включая RTL
/// (прижатие к правому краю — забота вызывающего).
/// Возвращает (edit_clicked, delete_clicked).
pub fn icon_actions(
    ui: &mut egui::Ui,
    edit_name: &str,
    del_name: &str,
    separator: bool,
) -> (bool, bool) {
    let mut edit = false;
    let mut delete = false;
    let row_w = if separator { 57.0 } else { 52.0 };
    ui.allocate_ui_with_layout(
        egui::vec2(row_w, 20.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = theme::SPACE_4;
            if crate::icons::icon_button(ui, false, edit_name) {
                edit = true;
            }
            // Разделитель — по экрану эталона (#2654 S5): у целей
            // border-l кнопки удаления, у расписания его нет.
            if separator {
                icon_separator(ui);
            }
            if crate::icons::icon_button(ui, true, del_name) {
                delete = true;
            }
        },
    );
    (edit, delete)
}

/// Заголовок с микро-глитчем макета (#2531 S1): основная строка —
/// Geist SemiBold; мятная/голубая копии со сдвигом и clip-полосами
/// по кейфреймам CSS видны только во всплеск-окнах и при hover
/// (фаза — чистая `theme::glitch_phase`, пин в тестах).
pub fn glitch_title(ui: &mut egui::Ui, text: &str, size: f32, color: Color32) -> egui::Response {
    let resp = ui.label(theme::heading(text, size, color));
    let t = ui.ctx().input(|i| i.time) as f32;
    let phase = theme::glitch_phase(t, resp.hovered());
    let font = egui::FontId::new(size, egui::FontFamily::Name(theme::HEADING_FAMILY.into()));
    let r = resp.rect;
    for (copy, tint) in [(phase.mint, theme::MINT), (phase.sky, theme::SKY)] {
        let Some(c) = copy else { continue };
        let top = r.top() + r.height() * c.clip_top / 100.0;
        let bottom = r.bottom() - r.height() * c.clip_bottom / 100.0;
        let clip = egui::Rect::from_min_max(
            egui::pos2(r.left() - 4.0, top),
            egui::pos2(r.right() + 4.0, bottom),
        );
        ui.painter().with_clip_rect(clip).text(
            egui::pos2(r.left() + c.dx, r.center().y + c.dy),
            egui::Align2::LEFT_CENTER,
            text,
            font.clone(),
            theme::alpha(tint, (c.opacity * 255.0) as u8),
        );
    }
    resp
}

/// Полосы мягкого ореола (#2937 S1, NFT-1): одна таблица геометрии
/// на всю систему — `cyber_hover` карточек и свечение primary-кнопки
/// зовут её с разной пиковой альфой. Полосы выложены ТОЧНО смежно
/// наружу (expand 2/4/6…, ширина полосы равна шагу 2px, внутренний
/// край очередной полосы — внешний край предыдущей), альфа монотонно
/// убывает к внешнему краю квадратичной кривой. Прежние параметры
/// (expand 6/ширина 10 и expand 2/ширина 5 полупрозрачными
/// Inside-обводками) перекрывались (-4..+6 и -3..+2 от края) и
/// складывали альфу на стыке — визуальные «кольца».
pub fn halo_bands(peak_alpha: u8) -> Vec<(f32, f32, u8)> {
    // Полосы по 1px (#2937 ревью): ступени 2px у primary-кнопки на
    // DPR 1 видны; десять однопиксельных полос той же кривой мягче.
    const BANDS: usize = 10;
    (0..BANDS)
        .map(|i| {
            let f = (BANDS - i) as f32 / BANDS as f32;
            (
                i as f32 + 1.0,
                1.0,
                (peak_alpha as f32 * f * f).round() as u8,
            )
        })
        .collect()
}

/// Hover-ореол списковой карточки макета (#2531 S1, Common 4):
/// левая 2px-градиентная полоса mint→sky, рамка rgba(143,209,181,0.42)
/// и мягкая тень — единая точка для проектов, целей, расписания,
/// устройств, OAuth и карточек доски (прежде рельса жила только
/// в app_board). `id` — egui Id карточки (анимация hover).
pub fn cyber_hover(ui: &egui::Ui, rect: egui::Rect, id: egui::Id, hovered: bool) {
    let t = ui.ctx().animate_bool_with_time(id, hovered, 0.15);
    if t <= 0.01 {
        return;
    }
    let painter = ui.painter();
    // Один растушёванный ореол общими полосами (#2937 S1): смежные
    // полосы без перекрытий и без сдвига тени — прежняя пара
    // перекрывающихся обводок со сдвигом 6t складывала альфу
    // («двойная рамка» владельца).
    for (expand, width, alpha) in halo_bands((64.0 * t) as u8) {
        painter.rect_stroke(
            rect.expand(expand),
            CornerRadius::same(theme::RADIUS_CONTAINER + (expand / 2.0) as u8),
            Stroke::new(width, theme::alpha(theme::MINT, alpha)),
            egui::StrokeKind::Inside,
        );
    }
    painter.rect_stroke(
        rect,
        CornerRadius::same(theme::RADIUS_CONTAINER),
        Stroke::new(1.0, theme::alpha(theme::MINT, (107.0 * t) as u8)),
        egui::StrokeKind::Inside,
    );
    // Вертикальный градиент mint→sky у левого края (сегментами).
    let seg = 10;
    for i in 0..seg {
        let y0 = rect.top() + rect.height() * i as f32 / seg as f32;
        let y1 = rect.top() + rect.height() * (i + 1) as f32 / seg as f32;
        let c = lerp_mint_sky(i as f32 / (seg - 1) as f32);
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(rect.left() + 1.0, y0),
                egui::pos2(rect.left() + 3.0, y1),
            ),
            CornerRadius::ZERO,
            theme::alpha(c, (220.0 * t) as u8),
        );
    }
}

fn lerp_mint_sky(t: f32) -> Color32 {
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    Color32::from_rgb(
        mix(theme::MINT.r(), theme::SKY.r()),
        mix(theme::MINT.g(), theme::SKY.g()),
        mix(theme::MINT.b(), theme::SKY.b()),
    )
}

/// Тонкий шеврон комбобокса кастомной иконкой ComboBox (#2654 S1):
/// штатная залитая стрелка egui заменяется целиком (`.icon()`),
/// без пейтерного оверлея поверх неё — оверлей (#2551) давал
/// артефакт «··∨» слева от шеврона на всех селектах.
pub fn combo_icon(
    ui: &egui::Ui,
    rect: egui::Rect,
    visuals: &egui::style::WidgetVisuals,
    _open: bool,
) {
    let c = rect.center();
    let half_w = rect.width() * 0.32;
    let half_h = rect.height() * 0.18;
    let stroke = Stroke::new(1.3, visuals.fg_stroke.color);
    ui.painter().line_segment(
        [
            egui::pos2(c.x - half_w, c.y - half_h),
            egui::pos2(c.x, c.y + half_h),
        ],
        stroke,
    );
    ui.painter().line_segment(
        [
            egui::pos2(c.x, c.y + half_h),
            egui::pos2(c.x + half_w, c.y - half_h),
        ],
        stroke,
    );
}

/// Тело экрана по состоянию чтения ([`crate::load::Load`]): грузится —
/// строка «Загрузка…», сбой — пусто (ошибку рисует баннер под шапкой
/// приложения, повтор — его кнопка), прочитано — `add` с данными.
pub(crate) fn load_body<T, R>(
    ui: &mut egui::Ui,
    load: &crate::load::Load<T>,
    add: impl FnOnce(&mut egui::Ui, &T) -> R,
) -> Option<R> {
    match load {
        crate::load::Load::Loading => {
            ui.label(RichText::new("Загрузка…").color(theme::TEXT_DIM));
            None
        }
        crate::load::Load::Failed(_) => None,
        crate::load::Load::Done(data) => Some(add(ui, data)),
    }
}

/// Текстовая кнопка без рамки (назад, ответить, иконки строк).
pub fn text_button(ui: &mut egui::Ui, text: RichText) -> bool {
    ui.add(
        egui::Button::new(text)
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::NONE),
    )
    .clicked()
}

/// Текстовая кнопка с явным доступным именем (видимый текст — макетный).
pub fn text_button_named(ui: &mut egui::Ui, text: RichText, name: &str) -> bool {
    let resp = ui.add(
        egui::Button::new(text)
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::NONE),
    );
    let resp = resp.accessible_name(name);
    resp.clicked()
}

/// Моноширинная eyebrow-строка макета: глиф-акцент + текст + глиф.
pub fn eyebrow(ui: &mut egui::Ui, glyph: &str, text: &str) {
    // Ромбы eyebrow — пейтерные контурные с точкой (#2654 S5):
    // текстовый глиф ◈ фолбэком шрифта рисовался залитым (правый
    // на schedule/goals — сплошным синим), эталон — контурные ◈/⟐.
    ui.scope(|ui| {
        // Высота ряда — по кеглю текста (#2654 S9, пин page_guides):
        // interact_size темы (34) раздувал eyebrow против PAD_TOP.
        // Стиль ставится ДО horizontal: его placer берёт высоту
        // interact_size родителя при создании.
        ui.style_mut().spacing.interact_size.y = theme::TEXT_12;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = theme::SPACE_6;
            if glyph == "◈" {
                crate::icons::diamond_icon(ui, 10.0, theme::MINT);
            } else {
                ui.label(
                    RichText::new(glyph)
                        .monospace()
                        .size(theme::TEXT_11)
                        .color(theme::MINT),
                );
            }
            ui.label(
                RichText::new(text)
                    .monospace()
                    .size(theme::TEXT_11)
                    .color(theme::TEXT_DIM),
            );
            crate::icons::diamond_icon(ui, 10.0, theme::SKY);
        });
    });
}

/// Подпись поля модалки: верхний регистр малым приглушённым
/// кеглем — классы эталонов `uppercase tracking-wider`
/// (create_task/goal/schedule/devices/oauth, #2551 S0 по HTML).
/// Ответ — для `labelled_by` контрола поля (#2371).
pub fn field_label(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.label(
        RichText::new(text.to_uppercase())
            .monospace()
            .size(theme::TEXT_11)
            .color(theme::TEXT_DIM),
    )
}

/// Нативный чекбокс egui с пустой подписью: узел дерева несёт
/// checked-состояние и имя (#2551-ревью Common), квадрат красится
/// скоупом в мятный с тёмной галочкой эталона. Подпись рисует
/// вызывающий пейтером (painter_label) — атомный текст с тёмным
/// override нечитаем на тёмной строке.
fn native_checkbox(ui: &mut egui::Ui, value: &mut bool, name: &str) -> egui::Response {
    // Визуал по состоянию (#2551-ревью раунд 2): checked — мятный
    // квадрат с тёмной галочкой, unchecked — тёмный контурный.
    // Цвета ставим на все состояния виджета: hover не меняет вид.
    let (box_fill, box_stroke, check_color) = if *value {
        (theme::MINT, theme::MINT, theme::ON_MINT)
    } else {
        (theme::FIELD_BG, theme::TEXT_DIM, theme::TEXT)
    };
    ui.scope(|ui| {
        let st = ui.style_mut();
        // Единый квадрат обоих состояний (#2654 S7): без этого
        // отмеченный чекбокс (галочка) оказывался вдвое крупнее
        // неотмеченного на снимке модалки устройства.
        st.spacing.icon_width = 16.0;
        st.visuals.override_text_color = Some(check_color);
        st.visuals.selection.bg_fill = box_fill;
        for w in [
            &mut st.visuals.widgets.inactive,
            &mut st.visuals.widgets.hovered,
            &mut st.visuals.widgets.active,
            &mut st.visuals.widgets.open,
        ] {
            w.bg_fill = box_fill;
            w.weak_bg_fill = box_fill;
            w.bg_stroke = Stroke::new(1.0, box_stroke);
        }
        let resp = ui.add(egui::Checkbox::new(value, "")).accessible_name(name);
        // Галочка нативного виджета рисуется светлой даже под скоупом:
        // перекрываем квадрат целиком и рисуем тёмную галочку по центру
        // (состояние уже новое после клика: виджет переключает значение
        // до отрисовки).
        if *value {
            let r = resp.rect;
            let p = ui.painter();
            // Квадрат по центру виджета размером icon_width (#2654 S7):
            // заливка всего resp.rect делала отмеченный чекбокс
            // заметно крупнее неотмеченного.
            let square = egui::Rect::from_center_size(r.center(), egui::vec2(16.0, 16.0));
            p.rect_filled(square, CornerRadius::same(theme::RADIUS_TAG), theme::MINT);
            let c = r.center();
            let st = Stroke::new(2.0, theme::ON_MINT);
            p.line_segment(
                [
                    egui::pos2(c.x - 5.0, c.y + 0.5),
                    egui::pos2(c.x - 1.5, c.y + 4.0),
                ],
                st,
            );
            p.line_segment(
                [
                    egui::pos2(c.x - 1.5, c.y + 4.0),
                    egui::pos2(c.x + 5.5, c.y - 4.0),
                ],
                st,
            );
        }
        resp
    })
    .inner
}

/// Подпись чекбокса пейтером с обрезкой по доступной ширине:
/// текстовый узел не плодим (имя и состояние уже у чекбокса).
fn painter_label(ui: &mut egui::Ui, label: &str, color: Color32) {
    // Кегль подписи чекбокса — компактный (строка обязана влезать
    // в колонку эталона); не влезает — эллипсис, не обрезка слова.
    let font_id = egui::FontId::proportional(theme::TEXT_12);
    let avail = ui.available_width().max(0.0);
    let measure = |ui: &egui::Ui, s: &str| {
        ui.ctx()
            .fonts_mut(|f| f.layout_no_wrap(s.to_string(), font_id.clone(), Color32::WHITE))
            .size()
            .x
    };
    let text_owned;
    let mut text = label;
    if measure(ui, text) > avail {
        let mut cut = label.to_string();
        while !cut.is_empty() && measure(ui, &format!("{cut}…")) > avail {
            cut.pop();
        }
        text_owned = format!("{cut}…");
        text = &text_owned;
    }
    let w = measure(ui, text).min(avail);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 20.0), egui::Sense::hover());
    let clipped = ui.painter().with_clip_rect(rect.expand(2.0));
    clipped.text(
        rect.left_center(),
        egui::Align2::LEFT_CENTER,
        text,
        font_id,
        color,
    );
}

/// Чекбокс с подписью без контурной строки (модалка устройства,
/// #2551-ревью Common): тот же mint-квадрат, что у checkbox_row.
pub fn checkbox_inline(ui: &mut egui::Ui, value: &mut bool, label: &str) -> egui::Response {
    ui.horizontal(|ui| {
        let resp = native_checkbox(ui, value, label);
        ui.add_space(theme::SPACE_4);
        painter_label(ui, label, theme::TEXT);
        resp
    })
    .inner
}

/// Чекбокс в прямоугольном контейнере на всю ширину (#2551 S4):
/// тёмная строка эталона высотой 34 вровень с селектом-соседом
/// (Автомерж, ack секрета); квадрат и доступное состояние —
/// нативный чекбокс (native_checkbox).
pub fn checkbox_row(
    ui: &mut egui::Ui,
    value: &mut bool,
    label: &str,
    name: &str,
) -> egui::Response {
    let shown = egui::Frame::new()
        .fill(theme::SURFACE_LOW)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(CornerRadius::same(theme::RADIUS_TAG))
        .inner_margin(theme::inset(theme::SPACE_12, theme::SPACE_6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let resp = native_checkbox(ui, value, name);
                ui.add_space(theme::SPACE_4);
                painter_label(ui, label, theme::TEXT);
                resp
            })
            .inner
        });
    shown.inner
}

/// Русская плюрализация счётчика страницы («2 цели», «8 задач»).
pub fn plural(n: usize, one: &str, few: &str, many: &str) -> String {
    let (m10, m100) = (n % 10, n % 100);
    let word = if (11..=14).contains(&m100) {
        many
    } else if m10 == 1 {
        one
    } else if (2..=4).contains(&m10) {
        few
    } else {
        many
    };
    format!("{n} {word}")
}

// --- Дата/время из unix-ms (без chrono: wasm — локальная зона JS Date,
// native-тесты — UTC по алгоритму civil_from_days) ---

#[cfg(not(target_arch = "wasm32"))]
fn civil_from_days(z_in: i64) -> (i64, u32, u32) {
    let z = z_in + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(not(target_arch = "wasm32"))]
fn dt_parts(ms: i64) -> (i64, u32, u32, u32, u32) {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, mo, d) = civil_from_days(days);
    (y, mo, d, (rem / 3600) as u32, ((rem % 3600) / 60) as u32)
}

#[cfg(target_arch = "wasm32")]
fn dt_parts(ms: i64) -> (i64, u32, u32, u32, u32) {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from(ms as f64));
    (
        d.get_full_year() as i64,
        d.get_month() + 1,
        d.get_date(),
        d.get_hours(),
        d.get_minutes(),
    )
}

/// «2026-12-01 13:34» — формат штампов комментариев макета.
pub fn fmt_dt(ms: i64) -> String {
    let (y, mo, d, h, mi) = dt_parts(ms);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}")
}

/// «01.12 13:34» — короткий формат расписания; None → «никогда».
pub fn fmt_dt_short(ms: Option<i64>) -> String {
    match ms {
        None => "никогда".to_string(),
        Some(v) => {
            let (_y, mo, d, h, mi) = dt_parts(v);
            format!("{d:02}.{mo:02} {h:02}:{mi:02}")
        }
    }
}

// --- Модальное окно ---

#[derive(Default)]
pub struct ModalOutcome {
    pub primary: bool,
    pub cancel: bool,
}

/// Шапка окна: заголовок слева, × справа (закрытие = отмена).
/// Префикс «⚠ » рисуется красной пейтер-иконкой (#2531 S8 —
/// глифа ⚠ в Geist нет, текстовый вариант был тофу/белым).
fn modal_header(ui: &mut egui::Ui, title: &str, outcome: &mut ModalOutcome) {
    ui.horizontal(|ui| {
        // Заголовок модалки эталона — headline-md (18pt) font-medium
        // (#2654 S1; прежде SemiBold 19 — «bold вместо medium» аудита).
        if let Some(rest) = title.strip_prefix("⚠ ") {
            crate::icons::warning_icon(ui, 18.0);
            ui.label(theme::medium(rest, theme::TEXT_18, theme::TEXT));
        } else if title == "OAuth клиент создан" {
            // Экран секрета (#2531 S8): мятный щит перед заголовком.
            crate::icons::shield_check_icon(ui, 20.0, theme::MINT);
            ui.label(theme::medium(title, theme::TEXT_18, theme::TEXT));
        } else {
            ui.label(theme::medium(title, theme::TEXT_18, theme::TEXT));
        }
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            if text_button(
                ui,
                RichText::new("×")
                    .size(theme::TEXT_20)
                    .color(theme::TEXT_DIM),
            ) {
                outcome.cancel = true;
            }
        });
    });
}

/// Параметры футера модалки: текст и доступное имя главного действия.
pub struct FooterCfg<'a> {
    pub primary_text: &'a str,
    pub primary_name: Option<&'a str>,
    pub primary_enabled: bool,
    /// Красное опасное главное действие вместо mint (E4 #2425):
    /// сплошная заливка эталона («Отозвать»/«Отключить»).
    pub danger_primary: bool,
    /// Опасное действие удалением: outline-стиль эталона
    /// (`bg-error/15`, рамка `border-error/50`, корзина) вместо
    /// сплошной заливки (#2551 S4/S6). Приоритет над `danger_primary`.
    pub danger_outline: bool,
    /// Кнопка «Отмена» в футере; у экрана секрета её нет —
    /// закрытие только крестиком/Escape (S11 #2508).
    pub show_cancel: bool,
}

/// Футер модалки: слева — своя зона вызывающего (опасная кнопка),
/// справа — Отмена и первичная кнопка подтверждения.
pub fn modal_footer(
    ui: &mut egui::Ui,
    outcome: &mut ModalOutcome,
    cfg: FooterCfg,
    left: impl FnOnce(&mut egui::Ui),
) {
    ui.separator();
    ui.horizontal(|ui| {
        left(ui);
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            let btn = Btn::new(cfg.primary_text)
                .enabled(cfg.primary_enabled)
                .name_opt(cfg.primary_name);
            let danger_hit = match (cfg.danger_outline, cfg.danger_primary) {
                (true, _) => btn.danger_outline().icon(Icon::Trash).show(ui),
                (_, true) => btn.danger().show(ui),
                _ => btn.show(ui),
            };
            if danger_hit {
                outcome.primary = true;
            }
            if cfg.show_cancel && Btn::new("Отмена").ghost().show(ui) {
                outcome.cancel = true;
            }
        });
    });
}

/// Модалка макета: затемнение-подложка на весь экран + окно по центру
/// (заголовок с ×, тело, футер ставит вызывающий через `modal_footer`).
/// Первичное действие окно не закрывает само: закрытие — по ответу
/// сервера (`save_pending`, #2368); отмена/×/Escape закрывают сразу.
/// Ширина модалки (E5 #2425): заявленная вызывающим ширина есть ширина
/// модалки — адаптивный рост #2400 модалок не касается; кламп по
/// viewport (экран минус поля) — финальный.
pub(crate) fn modal_width(requested: f32, screen_w: f32) -> f32 {
    requested.min((screen_w - 24.0).max(280.0))
}

pub fn modal_window(
    ctx: &egui::Context,
    title: &str,
    open: &mut bool,
    width: f32,
    body: impl FnOnce(&mut egui::Ui, &mut ModalOutcome),
    footer: impl FnOnce(&mut egui::Ui, &mut ModalOutcome),
) -> ModalOutcome {
    let mut outcome = ModalOutcome::default();
    if !*open {
        return outcome;
    }
    let screen = ctx.viewport_rect();
    Area::new(Id::unique(("modal_dim", title)))
        // Слой ниже окон (Foreground): подложка затемняет приложение,
        // но не само окно модалки.
        .order(egui::Order::Middle)
        .fixed_pos(Pos2::ZERO)
        .show(ctx, |ui| {
            let rect = Rect::from_min_size(Pos2::ZERO, screen.size());
            ui.painter().rect_filled(
                rect,
                CornerRadius::ZERO,
                // Дим подложки (#2443/#2441): альфа 179 ≈ bg-black/70 из
                // DESIGN.md. backdrop-blur у egui нет — подложка поверх
                // светящегося фона даёт глубину, норма зафиксирована спекой.
                Color32::from_rgba_unmultiplied(0, 0, 0, 179),
            );
            // Клик уходит в подложку, а не в приложение под модалкой.
            ui.allocate_rect(rect, Sense::click_and_drag());
        });
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        *open = false;
        outcome.cancel = true;
        return outcome;
    }
    let frame = egui::Frame::new()
        .fill(theme::alpha(theme::SURFACE, 242))
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(CornerRadius::same(theme::RADIUS_MODAL))
        .inner_margin(Margin::ZERO)
        .shadow(egui::epaint::Shadow {
            offset: [0, 10],
            blur: 24,
            spread: 0,
            color: Color32::from_rgba_unmultiplied(0, 0, 0, 170),
        });
    // Ширина модалки — эталонная ширина формы вызывающего (E5 #2425),
    // адаптивный рост страниц к модалкам не применяется: на 1440 эталоны
    // 560-680px, а не контентные ~1037. Кламп к viewport по обеим осям
    // (#2370): окно не шире экрана минус поля — иначе кнопки уезжают за
    // край без возможности двинуть окно. Высокий контент скроллится
    // телом модалки; шапка и футер закреплены вне скролла и видны всегда.
    let width = modal_width(width, screen.width());
    let max_window_h = (screen.height() - 24.0).max(280.0);
    // Резерв под шапку (~62pt с сепаратором), паддинги фреймов тела
    // (32pt), закреплённый футер (~67pt) и поля окна (24pt).
    let max_body_h = (screen.height() - 190.0).max(200.0);
    egui::Window::new(title)
        .title_bar(false)
        .resizable(false)
        .collapsible(false)
        .anchor(Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .frame(frame)
        .default_width(width)
        .max_height(max_window_h)
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.vertical(|ui| {
                egui::Frame::new()
                    .inner_margin(theme::inset(theme::SPACE_24, theme::SPACE_14))
                    .show(ui, |ui| modal_header(ui, title, &mut outcome));
                ui.separator();
                egui::Frame::new()
                    .inner_margin(theme::inset(theme::SPACE_24, theme::SPACE_16))
                    .show(ui, |ui| {
                        // Связываем именно available_height контейнера
                        // (Ui::set_max_height): в автосайзящемся окне
                        // ScrollArea без этого занимает полный контент,
                        // и всё ниже фолда недостижимо (ревью раундов 2–4).
                        ui.set_max_height(max_body_h);
                        egui::ScrollArea::vertical()
                            .id_salt(("modal_body", title))
                            .max_height(max_body_h)
                            .show(ui, |ui| body(ui, &mut outcome));
                    });
                // Футер — вне скролла: primary виден без прокрутки
                // на любом viewport (инвариант пользователя, #2370).
                egui::Frame::new()
                    .inner_margin(theme::inset(theme::SPACE_24, theme::SPACE_12))
                    .show(ui, |ui| footer(ui, &mut outcome));
            });
        });
    if outcome.cancel {
        *open = false;
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modal_width_adapts_to_screen() {
        // Мобильная ширина: кламп по viewport бьёт заявленные 640.
        assert_eq!(modal_width(640.0, 390.0), 366.0);
        // Обычный и широкий экраны: ширина эталона (E5 #2425) —
        // заявленная, без адаптивного роста.
        assert_eq!(modal_width(640.0, 1440.0), 640.0);
        assert_eq!(modal_width(640.0, 5120.0), 640.0);
        // Заявленная шире экрана — кламп по вьюпорту.
        assert_eq!(modal_width(1200.0, 1000.0), 976.0);
    }

    // Длина = числу символов: ширина текста в тестах упаковки известна точно.
    fn char_w(s: &str) -> f32 {
        s.chars().count() as f32
    }

    fn items(labels: &[&str]) -> Vec<(String, Pill)> {
        labels
            .iter()
            .map(|l| (l.to_string(), theme::pill_dim()))
            .collect()
    }

    /// Блочная картинка режется отдельным сегментом; inline посреди
    /// строки остаётся в тексте (#2443).

    #[test]
    fn split_block_images_extracts_block_only() {
        let md = "до\n\n![a.jpg](file://x/a.jpg)\n\nпосле ![inline](u) текст";
        let segs = split_block_images(md);
        let kinds: Vec<&str> = segs
            .iter()
            .map(|s| match s {
                MdSeg::Text(_) => "text",
                MdSeg::Image { .. } => "image",
                MdSeg::Table { .. } => "table",
            })
            .collect();
        assert_eq!(kinds, vec!["text", "image", "text"]);
        match &segs[1] {
            MdSeg::Image { alt, url } => {
                assert_eq!(alt, "a.jpg");
                assert_eq!(url, "file://x/a.jpg");
            }
            MdSeg::Text(_) | MdSeg::Table { .. } => panic!("ожидалась картинка"),
        }
        // Заголовок у destination и скобка внутри голого URL (#2443 L1).
        let titled = split_block_images("![x](https://e.test/a_(b).png \"Заголовок\")");
        match &titled[0] {
            MdSeg::Image { url, .. } => assert_eq!(url, "https://e.test/a_(b).png"),
            MdSeg::Text(_) | MdSeg::Table { .. } => panic!("ожидалась картинка с заголовком"),
        }
        // Внутри fenced code block embed не вынимается из кода.
        let fenced = split_block_images("```\n![x](u)\n```\n\n![y](v)");
        let urls: Vec<&str> = fenced
            .iter()
            .filter_map(|s| match s {
                MdSeg::Image { url, .. } => Some(url.as_str()),
                MdSeg::Text(_) | MdSeg::Table { .. } => None,
            })
            .collect();
        assert_eq!(urls, vec!["v"], "fenced embed остался текстом: {urls:?}");
    }

    /// #3147: текст после таблицы режется по границам строк — прежний
    /// двойной учёт заголовка уводил срез внутрь многобайтового символа
    /// (panic открытия карточки в проде). Текст до/после и вторая
    /// таблица — сегментами без потерь.
    #[test]
    fn split_md_blocks_text_around_and_after_table_3147() {
        let md = "до таблицы текст\n\n| A | B |\n|---|---|\n| 1 | две |\n| 3 | четыре |\n\nпосле «таблицы» — кириллица и ррр\n\n| C | D |\n|---|---|\n| 5 | шесть |\n\nхвост 🎉 конец";
        let segs = split_md_blocks(md);
        let texts: Vec<String> = segs
            .iter()
            .filter_map(|s| match s {
                MdSeg::Text(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
        let joined = texts.concat();
        for needle in ["до таблицы текст", "после «таблицы»", "хвост 🎉 конец"]
        {
            assert!(
                joined.contains(needle),
                "потерян текст «{needle}»: {joined:?}"
            );
        }
        let tables = segs
            .iter()
            .filter(|s| matches!(s, MdSeg::Table { .. }))
            .count();
        assert_eq!(tables, 2, "обе таблицы вырезаны");
        // CRLF-тело: смещения не плывут по \r.
        let crlf = "шапка\r\n\r\n| A | B |\r\n|---|---|\r\n| 1 | 2 |\r\n\r\nхвост после таблицы";
        let segs = split_md_blocks(crlf);
        let joined: String = segs
            .iter()
            .filter_map(|s| match s {
                MdSeg::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            joined.contains("хвост после таблицы"),
            "CRLF хвост: {joined:?}"
        );
        assert!(joined.contains("шапка"), "CRLF шапка: {joined:?}");
    }

    /// Узкая колонка: длинная пилюля идёт в свою строку с флагом переноса,
    /// остальные пакуются по ширине (ревью раунда 2, #2370).
    #[test]
    fn pill_rows_oversize_gets_own_wrapped_row() {
        let rows = pill_rows(
            items(&["средний", "Проработка плана", "фича"]),
            12.0,
            &char_w,
        );
        let shape: Vec<Vec<(&str, bool)>> = rows
            .iter()
            .filter(|r| !r.is_empty())
            .map(|r| {
                r.iter()
                    .map(|(t, _, wrap)| (t.as_str(), *wrap))
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(
            shape,
            vec![
                vec![("средний", false)],
                vec![("Проработка плана", true)],
                vec![("фича", false)],
            ]
        );
    }

    /// Узкая колонка: набор из 4 пилюль капится в 2 ряда с «+N» (#2443).
    #[test]
    fn pill_capped_folds_overflow_into_plus_n() {
        let (kept, hidden) =
            pill_capped(items(&["aa", "bb", "cc", "dd", "ee"]), 10.0, &char_w, true);
        let labels: Vec<&str> = kept.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(hidden, vec!["ee"], "скрыта только последняя: {labels:?}");
        assert_eq!(labels.last(), Some(&"+1"));
        // Широкая колонка не капится никогда.
        let (kept2, hidden2) = pill_capped(items(&["aa", "bb", "cc", "dd"]), 10.0, &char_w, false);
        assert_eq!(kept2.len(), 4);
        assert!(hidden2.is_empty());
    }

    /// Обычная упаковка: пилюля, не влезшая в строку, уходит в следующую.
    #[test]
    fn pill_rows_packs_by_width() {
        let rows = pill_rows(items(&["aa", "bb", "cc"]), 10.0, &char_w);
        let lens: Vec<usize> = rows
            .iter()
            .filter(|r| !r.is_empty())
            .map(|r| r.len())
            .collect();
        assert_eq!(lens, vec![2, 1]);
    }
}
