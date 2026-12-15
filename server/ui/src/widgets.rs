//! Общие виджеты макета Stitch (#2370): пилюли, кнопки, eyebrow-строки,
//! счётчики, модальное окно (дим-подложка + шапка с × + футер).
//! Геометрия — только нативные примитивы egui (Frame/horizontal/Grid),
//! ручной раскладки по пикселям здесь нет, кроме самого окна модалки.

use crate::theme::{self, Pill};
use egui::{
    Align2, Area, Color32, CornerRadius, Id, Label, Layout, Margin, Pos2, Rect, RichText, Sense,
    Stroke,
};

/// Мягкие точки разрыва для длинных токенов (#2397-overflow, скрин
/// владельца): обычный Wrap переносит только по пробелам, и слово
/// длиннее колонки (пути, DIRTY/FOREIGN-…) уезжало за рамку карточки
/// в соседнюю колонку. ZWSP после разделителей и каждые 16 символов
/// токена дают egui легитимные места переноса; влезающие слова при
/// этом не рвутся (в отличие от break_anywhere, резавшего ENOSPC).
fn push_soft_break(out: &mut String, ch: char, word: &mut usize) {
    out.push(ch);
    if ch.is_whitespace() {
        *word = 0;
        return;
    }
    *word += 1;
    if (matches!(ch, '/' | '_' | '-' | '.') && *word >= 8) || *word >= 16 {
        out.push('\u{200b}');
        *word = 0;
    }
}

pub fn soft_breaks(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let mut word = 0usize;
    for ch in text.chars() {
        push_soft_break(&mut out, ch, &mut word);
    }
    out
}

/// Тот же мягкий разрыв для markdown-тел (#2397-overflow-2): адреса
/// ссылок (`](…)`) копируются дословно — ZWSP внутри href ломал бы
/// переход; весь прочий текст (включая код) получает точки переноса
/// как в [`soft_breaks`].
///
/// Bare-URL и автолинkeys (`<https://…>`) переписываются в явную
/// форму `](<url>)` с мягко разорванным видимым текстом
/// (#2397-overflow-4, скрин владельца): родной autolink commonmark
/// рисует первую строку ссылки уезжающей влево за панель, а явная
/// форма врапается внутри (доказано снапшотом board-card).
/// Человекочитаемый видимый текст ссылки (#2443): percent-encoded
/// сегменты (%D0%90…) декодируются в UTF-8 для отображения; href при
/// этом копируется дословно и переход не ломается.
pub(crate) fn percent_decode_display(url: &str) -> String {
    let bytes = url.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| -> Option<u8> {
                match b {
                    b'0'..=b'9' => Some(b - b'0'),
                    b'a'..=b'f' => Some(b - b'a' + 10),
                    b'A'..=b'F' => Some(b - b'A' + 10),
                    _ => None,
                }
            };
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Хвостовая обрезка токена (#2453): пунктуация `. , ; : ! ?` и
/// несбалансированная `)` снимаются с конца. Общий помощник веток
/// bare-URL и path-like; сам хвост вызывающий печатает отдельно.
fn trim_token_tail(token: &str) -> &str {
    let mut trimmed = token;
    while let Some(last) = trimmed.chars().last() {
        let unbalanced_paren =
            last == ')' && trimmed.matches(')').count() > trimmed.matches('(').count();
        if matches!(last, '.' | ',' | ';' | ':' | '!' | '?') || unbalanced_paren {
            trimmed = &trimmed[..trimmed.len() - last.len_utf8()];
        } else {
            break;
        }
    }
    trimmed
}

/// Префикс URL-формы токена (#2453): общий для bare-URL и явной ссылки,
/// у которой видимый текст — сам URL.
fn has_url_prefix(token: &str) -> bool {
    token.starts_with("http://") || token.starts_with("https://") || token.starts_with("www.")
}

/// Потребление уже просмотренных символов из peekable-итератора (#2453).
fn consume_chars(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, count: usize) {
    for _ in 0..count {
        chars.next();
    }
}

/// Печать явной ссылки `[видимый](<href>)` (#2453): видимый текст подаётся
/// готовым снаружи — декодированный или сырой, решает вызывающая ветка.
fn push_link(out: &mut String, visible: &str, href: &str) {
    out.push('[');
    out.push_str(visible);
    out.push_str("](<");
    out.push_str(href);
    out.push_str(">)");
}

/// Явная форма из URL (#2453): видимый текст — percent-декодированный и
/// мягко разорванный, href дословен.
fn emit_link(out: &mut String, url: &str) {
    let visible = soft_breaks(&percent_decode_display(url));
    push_link(out, &visible, url);
}

/// Сканер markdown-текста (#2453): состояние одной функции
/// `soft_breaks_markdown` разнесено по шагам-триггерам в прежнем порядке
/// диспетчеризации. Публичный контракт — обёртка внизу, поведение —
/// посимвольно как до распиловки (характеризация в тестах файла).
struct SoftBreakScanner<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    out: String,
    word: usize,
    in_link_dest: bool,
    in_code: bool,
    in_fence: bool,
    in_link_text: bool,
    at_token_start: bool,
    at_line_start: bool,
}

impl<'a> SoftBreakScanner<'a> {
    fn new(md: &'a str) -> Self {
        Self {
            chars: md.chars().peekable(),
            out: String::with_capacity(md.len() + 16),
            word: 0,
            in_link_dest: false,
            in_code: false,
            in_fence: false,
            in_link_text: false,
            at_token_start: true,
            at_line_start: true,
        }
    }

    fn run(mut self) -> String {
        while let Some(ch) = self.chars.next() {
            if self.step_link_dest(ch) {
                continue;
            }
            if self.step_code(ch) {
                continue;
            }
            if self.step_link_forms(ch) {
                continue;
            }
            if self.step_path_like(ch) {
                continue;
            }
            self.track_link_text(ch);
            if self.step_link_dest_entry(ch) {
                continue;
            }
            self.default_step(ch);
        }
        self.out
    }

    /// Срез 3 (#2453): группа «код и fence» (пункты 2–3 контракта) —
    /// последовательный поддиспетчер в прежнем порядке.
    fn step_code(&mut self, ch: char) -> bool {
        if self.step_fence(ch) {
            return true;
        }
        self.step_inline_code(ch)
    }

    /// Срез 3 (#2453): группа «формы ссылок» (пункты 4–6 контракта) —
    /// последовательный поддиспетчер в прежнем порядке.
    fn step_link_forms(&mut self, ch: char) -> bool {
        if self.step_autolink(ch) {
            return true;
        }
        if self.step_bare_url(ch) {
            return true;
        }
        self.step_explicit_url_text(ch)
    }

    /// Пункт 1 контракта: внутри destination символа копируются дословно;
    /// первая `)` закрывает его.
    fn step_link_dest(&mut self, ch: char) -> bool {
        if !self.in_link_dest {
            return false;
        }
        self.out.push(ch);
        if ch == ')' {
            self.in_link_dest = false;
            self.word = 0;
            self.at_token_start = false;
        }
        self.at_line_start = ch == '\n';
        true
    }

    /// Пункт 2 контракта: fence из трёх backtick в начале строки.
    fn step_fence(&mut self, ch: char) -> bool {
        if !(self.at_line_start && ch == '`' && self.chars.peek() == Some(&'`')) {
            return false;
        }
        let mut peek2 = self.chars.clone();
        peek2.next();
        if peek2.peek() != Some(&'`') {
            return false;
        }
        self.chars.next();
        self.chars.next();
        self.out.push_str("```");
        self.in_fence = !self.in_fence;
        self.mark_terminal();
        true
    }

    /// Пункт 3 контракта: inline-code backtick вне fence.
    fn step_inline_code(&mut self, ch: char) -> bool {
        if self.in_fence || ch != '`' {
            return false;
        }
        push_soft_break(&mut self.out, ch, &mut self.word);
        self.in_code = !self.in_code;
        self.mark_terminal();
        true
    }

    /// Пункт 4 контракта: автолинк `<…://…>` в явную форму.
    fn step_autolink(&mut self, ch: char) -> bool {
        if self.in_fence || self.in_code || ch != '<' || self.in_link_text {
            return false;
        }
        let ahead: String = self
            .chars
            .clone()
            .take_while(|c| *c != '>' && !c.is_whitespace())
            .take(220)
            .collect();
        if !ahead.contains("://") {
            return false;
        }
        consume_chars(&mut self.chars, ahead.chars().count());
        self.chars.next(); // закрывающий '>'
        emit_link(&mut self.out, &ahead);
        self.reset_word_terminal();
        true
    }

    /// Пункт 5 контракта: bare-URL с начала токена. Потребляется только
    /// обрезанная длина: хвост печатается после ссылки и остаётся в
    /// итераторе (существующее поведение, пин в тестах).
    fn step_bare_url(&mut self, ch: char) -> bool {
        if !self.bare_guard(ch) {
            return false;
        }
        let rest: String = self
            .chars
            .clone()
            .take_while(|c| !c.is_whitespace() && *c != '<')
            .take(500)
            .collect();
        let full = format!("{ch}{rest}");
        if !has_url_prefix(&full) {
            return false;
        }
        let trimmed = trim_token_tail(&full);
        if trimmed.chars().count() < 8 {
            return false;
        }
        consume_chars(&mut self.chars, trimmed.chars().count() - 1);
        let href = match trimmed.strip_prefix("www.") {
            Some(stripped) => format!("https://www.{stripped}"),
            None => trimmed.to_string(),
        };
        emit_link(&mut self.out, &href);
        self.out.push_str(&full[trimmed.len()..]);
        self.reset_word_terminal();
        true
    }

    /// Пункт 6 контракта: явная ссылка с URL-текстом; `]` не потребляется,
    /// `word` не сбрасывается (факт исходного кода). Зачем (#2443): без
    /// percent-декода всего видимого текста кириллица в нём оставалась бы
    /// сырыми %D0-строками; href при этом не трогается.
    fn step_explicit_url_text(&mut self, ch: char) -> bool {
        if self.in_fence || self.in_code || ch != '[' || self.in_link_text {
            return false;
        }
        let ahead: String = self
            .chars
            .clone()
            .take_while(|c| *c != ']')
            .take(500)
            .collect();
        if !has_url_prefix(&ahead) {
            return false;
        }
        self.out.push('[');
        self.out
            .push_str(&soft_breaks(&percent_decode_display(&ahead)));
        consume_chars(&mut self.chars, ahead.chars().count());
        self.in_link_text = true;
        self.mark_terminal();
        true
    }

    /// Пункт 7 контракта: длинный path-like plain-токен в явную ссылку
    /// с фрагмент-href; семантика хвоста — как в пункте 5. Зачем (#2449):
    /// линковый виджет врапается внутри колонки, plain-текст commonmark
    /// уезжал влево за панель (скрин владельца #2441); href без схемы —
    /// фрагмент, потому что токен не обязан быть URL.
    fn step_path_like(&mut self, ch: char) -> bool {
        if !self.token_start_guard() || !ch.is_alphanumeric() {
            return false;
        }
        let rest: String = self
            .chars
            .clone()
            .take_while(|c| !c.is_whitespace() && *c != '<' && *c != ']')
            .take(500)
            .collect();
        let full = format!("{ch}{rest}");
        let trimmed = trim_token_tail(&full);
        if !Self::is_path_like(trimmed) {
            return false;
        }
        consume_chars(&mut self.chars, trimmed.chars().count() - 1);
        let href = if trimmed.contains("://") {
            trimmed.to_string()
        } else {
            format!("#{trimmed}")
        };
        let visible = soft_breaks(trimmed);
        push_link(&mut self.out, &visible, &href);
        self.out.push_str(&full[trimmed.len()..]);
        self.reset_word_terminal();
        true
    }

    fn is_path_like(trimmed: &str) -> bool {
        trimmed.chars().count() >= 32
            && trimmed.matches('/').count() >= 2
            && trimmed
                .chars()
                .all(|c| c.is_alphanumeric() || "/._~%&#?=@:+-,;()[]{}!$*'\"".contains(c))
    }

    /// Пункт 8 контракта: трекинг текста ссылки, нетерминальный шаг —
    /// текущий символ после него проходит дефолт.
    fn track_link_text(&mut self, ch: char) {
        if self.in_fence || self.in_code {
            return;
        }
        if ch == '[' {
            self.in_link_text = true;
        } else if ch == ']' {
            self.in_link_text = false;
        }
    }

    /// Пункт 9 контракта: `(` после `]` открывает destination.
    fn step_link_dest_entry(&mut self, ch: char) -> bool {
        if ch != '(' || !self.out.ends_with(']') || self.in_code || self.in_fence {
            return false;
        }
        self.out.push(ch);
        self.in_link_dest = true;
        self.reset_word_terminal();
        true
    }

    /// Пункт 10 контракта: дефолт — мягкий разрыв и взведение флагов
    /// начала токена/строки.
    fn default_step(&mut self, ch: char) {
        push_soft_break(&mut self.out, ch, &mut self.word);
        self.at_token_start = ch.is_whitespace();
        self.at_line_start = ch == '\n';
    }

    fn bare_guard(&self, ch: char) -> bool {
        self.token_start_guard() && (ch == 'h' || ch == 'w')
    }

    fn token_start_guard(&self) -> bool {
        !self.in_fence && !self.in_code && !self.in_link_text && self.at_token_start
    }

    fn mark_terminal(&mut self) {
        self.at_token_start = false;
        self.at_line_start = false;
    }

    fn reset_word_terminal(&mut self) {
        self.word = 0;
        self.mark_terminal();
    }
}

pub fn soft_breaks_markdown(md: &str) -> String {
    SoftBreakScanner::new(md).run()
}

/// Лейбл с Wrap для текста после [`soft_breaks`]: перенос по пробелам
/// и мягким точкам, без разрыва обычных слов.
pub fn wrap_label(ui: &mut egui::Ui, text: RichText) -> egui::Response {
    ui.add(egui::Label::new(text).wrap_mode(egui::TextWrapMode::Wrap))
}

/// Тело markdown карточки/комментариев с кеглем макета: основной текст
/// 16pt (дефолтный Body у egui-коммонмарка мельче мокетного ~16px).
/// Текст проходит soft_breaks_markdown (#2397-overflow-2).
pub fn markdown(ui: &mut egui::Ui, state: &mut egui_commonmark::CommonMarkCache, md: &str) {
    let md = soft_breaks_markdown(md);
    ui.scope(|ui| {
        ui.style_mut().text_styles.insert(
            egui::TextStyle::Body,
            egui::FontId::proportional(theme::TEXT_16),
        );
        // Блочные картинки — своим виджетом с рамкой (#2443 ревью C2):
        // commonmark рисует голый прямоугольник без имени и аффорданса
        // открытия. Inline-embed в середине абзаца не режем.
        // (wrap_mode BreakAnywhere в egui нет — см. soft_breaks_markdown #2449.)
        for seg in split_block_images(&md) {
            match seg {
                MdSeg::Text(text) => {
                    if !text.trim().is_empty() {
                        egui_commonmark::CommonMarkViewer::new().show(ui, state, &text);
                    }
                }
                MdSeg::Image { alt, url } => framed_image(ui, &alt, &url),
            }
        }
    });
}

enum MdSeg {
    Text(String),
    Image { alt: String, url: String },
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
/// (#2443): единый аффорданс у вложений в тексте.
fn framed_image(ui: &mut egui::Ui, alt: &str, url: &str) {
    let caption = if alt.trim().is_empty() {
        url.rsplit('/').next().unwrap_or(url).to_string()
    } else {
        alt.to_string()
    };
    let caption = percent_decode_display(&caption);
    crate::page::card_frame(theme::SURFACE_LOW)
        .inner_margin(theme::inset_all(theme::SPACE_8))
        .show(ui, |ui| {
            ui.vertical(|ui| {
                // Естественный размер картинки с клампом по ширине
                // колонки (#2551 S7): маленькая картинка не
                // растягивается на всю колонку (прежний
                // fit_to_fraction(1,1) — дефект аудита).
                let avail_w = ui.available_width();
                let img = egui::Image::from_uri(url).sense(Sense::click());
                // Разрешение текстуры: футер и естественный размер.
                let tex_size = img
                    .load_for_size(ui.ctx(), egui::vec2(avail_w, f32::INFINITY))
                    .ok()
                    .and_then(|poll| poll.size());
                let resolution = tex_size.map(|s| format!("{}×{}", s.x as u32, s.y as u32));
                let img = match tex_size {
                    Some(s) if s.x > 0.0 && s.y > 0.0 => {
                        let scale = (avail_w / s.x).min(1.0);
                        img.fit_to_exact_size(egui::vec2(s.x * scale, s.y * scale))
                    }
                    _ => img.fit_to_fraction(egui::vec2(1.0, 1.0)),
                };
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
                // Футер эталона (#2531 S4): имя файла слева, разрешение
                // справа, кнопка × (открывает оригинал). Пин #2443
                // «открывается по клику» переписан осознанно (S0).
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(&caption)
                            .size(theme::TEXT_12)
                            .color(theme::TEXT_DIM),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if text_button_named(
                            ui,
                            RichText::new("×").color(theme::TEXT_DIM),
                            &format!("Открыть изображение: {caption}"),
                        ) {
                            ui.ctx().open_url(egui::OpenUrl {
                                url: url.to_string(),
                                new_tab: true,
                            });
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

/// Вертикальный 1px-разделитель между иконками действий макета
/// (#2531 S2): часть единого хелпера порядка кнопок.
pub fn icon_separator(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(1.0, 14.0), egui::Sense::hover());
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
pub fn icon_actions(ui: &mut egui::Ui, edit_name: &str, del_name: &str) -> (bool, bool) {
    let mut edit = false;
    let mut delete = false;
    ui.allocate_ui_with_layout(
        egui::vec2(57.0, 20.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = theme::SPACE_4;
            if crate::icons::icon_button(ui, false, edit_name) {
                edit = true;
            }
            icon_separator(ui);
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
    // Двойная тень эталона приближенно: широкая мягкая растушёвка
    // под карточкой + ближний ореол по периметру.
    let shadow_rect = rect.translate(egui::vec2(0.0, 6.0 * t));
    painter.rect_stroke(
        shadow_rect.expand(6.0),
        CornerRadius::same(theme::RADIUS_CONTAINER + 4),
        Stroke::new(10.0, theme::alpha(theme::MINT, (16.0 * t) as u8)),
        egui::StrokeKind::Inside,
    );
    painter.rect_stroke(
        shadow_rect.expand(2.0),
        CornerRadius::same(theme::RADIUS_CONTAINER + 2),
        Stroke::new(5.0, theme::alpha(theme::MINT, (30.0 * t) as u8)),
        egui::StrokeKind::Inside,
    );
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

/// Свечение primary-кнопки макета (#2551 S1): тень эталона только
/// на hover (`hover:shadow-[0_0_20px_rgba(143,209,181,0.28)]` в
/// HTML экранов); в покое кнопка плоская. Постоянный ореол #2531 —
/// дефект аудита #2551. CSS box-shadow egui не умеет — три слоя
/// полупрозрачных обводок убывающей альфы приближают blur.
/// Слои свечения по состояниям (#2551 S1): покой — пусто, hover —
/// три слоя приближения к `0 0 20px rgba(143,209,181,0.28)`.
/// Тонкий шеврон комбобокса пейтером поверх штатной стрелки
/// (#2551-ревью Common): подложка строго внутри рамки поля —
/// квадратный артефакт на скруглённой рамке запрещён.
pub fn combo_chevron(ui: &egui::Ui, r: egui::Rect) {
    ui.painter().rect_filled(
        egui::Rect::from_min_max(
            egui::pos2(r.right() - 20.0, r.top() + 1.0),
            egui::pos2(r.right() - 2.0, r.bottom() - 1.0),
        ),
        CornerRadius::same(theme::RADIUS_TAG.saturating_sub(1)),
        theme::FIELD_BG,
    );
    let cy = r.center().y;
    let stroke = Stroke::new(1.3, theme::TEXT_DIM);
    ui.painter().line_segment(
        [
            egui::pos2(r.right() - 16.0, cy - 2.0),
            egui::pos2(r.right() - 11.0, cy + 2.5),
        ],
        stroke,
    );
    ui.painter().line_segment(
        [
            egui::pos2(r.right() - 11.0, cy + 2.5),
            egui::pos2(r.right() - 6.0, cy - 2.0),
        ],
        stroke,
    );
}

pub fn primary_glow_layers(hovered: bool) -> [(f32, f32, u8); 3] {
    if !hovered {
        return [(0.0, 0.0, 0); 3];
    }
    [(8.0, 6.0, 39), (5.0, 5.0, 66), (2.5, 4.0, 108)]
}

fn primary_hover_glow(ui: &egui::Ui, resp: &egui::Response) {
    if !resp.hovered() {
        return;
    }
    for (expand, width, alpha) in primary_glow_layers(true) {
        ui.painter().rect_stroke(
            resp.rect.expand(expand),
            CornerRadius::same(theme::RADIUS_CONTAINER + 5),
            Stroke::new(width, theme::alpha(theme::MINT, alpha)),
            egui::StrokeKind::Inside,
        );
    }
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

/// Пустое состояние макета (S2 #2508): карточка с рамкой, иконка
/// в квадратном боксе, заголовок и подпись приглушённым текстом.
pub fn empty_state(ui: &mut egui::Ui, glyph: &str, title: &str, subtitle: &str) {
    crate::page::card_frame(theme::SURFACE_LOW)
        .inner_margin(theme::inset_all(theme::SPACE_24))
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                // Квадрат 40×40 точной аллокацией (#2531 S3): фрейм в
                // vertical_centered растягивался на всю ширину карточки.
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(40.0, 40.0), egui::Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(
                    rect,
                    CornerRadius::same(theme::RADIUS_CONTAINER),
                    theme::SURFACE_HIGH,
                );
                painter.rect_stroke(
                    rect,
                    CornerRadius::same(theme::RADIUS_CONTAINER),
                    Stroke::new(1.0, theme::BORDER),
                    egui::StrokeKind::Inside,
                );
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    glyph,
                    egui::FontId::monospace(theme::TEXT_20),
                    theme::MINT,
                );
                ui.add_space(theme::SPACE_12);
                ui.label(theme::heading(title, theme::TEXT_16, theme::TEXT));
                if !subtitle.is_empty() {
                    ui.add_space(theme::SPACE_6);
                    ui.label(RichText::new(subtitle).color(theme::TEXT_DIM));
                }
            });
        });
}

/// Первичная кнопка: сплошной mint, тёмный текст, радиус кнопки 4px.
pub fn primary_button(ui: &mut egui::Ui, text: &str) -> bool {
    let resp = ui.add(
        egui::Button::new(RichText::new(text).strong().color(theme::ON_MINT))
            .fill(theme::MINT)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(theme::RADIUS_CONTAINER))
            .min_size(egui::vec2(0.0, 34.0)),
    );
    primary_hover_glow(ui, &resp);
    resp.clicked()
}

/// Первичная кнопка с условием доступности (форма не заполнена и т.п.);
/// `name` — доступное имя, если видимый текст длиннее канонического (#2371);
/// `danger` — красная кнопка удаления с иконкой корзины (E4 #2425).
pub fn primary_button_enabled(
    ui: &mut egui::Ui,
    text: &str,
    enabled: bool,
    name: Option<&str>,
    danger: bool,
) -> bool {
    primary_button_enabled_sized(ui, text, enabled, name, danger, 0.0)
}

/// Та же кнопка с заданной минимальной шириной (форма входа — во
/// всю ширину колонки, S3 #2508).
pub fn primary_button_enabled_wide(
    ui: &mut egui::Ui,
    text: &str,
    enabled: bool,
    name: Option<&str>,
    danger: bool,
    width: f32,
) -> bool {
    primary_button_enabled_sized(ui, text, enabled, name, danger, width)
}

fn primary_button_enabled_sized(
    ui: &mut egui::Ui,
    text: &str,
    enabled: bool,
    name: Option<&str>,
    danger: bool,
    min_w: f32,
) -> bool {
    if danger {
        return crate::icons::danger_primary_button(ui, text, name.unwrap_or(text), enabled);
    }
    // Широкая кнопка (форма входа, #2531 S3): текст — по центру,
    // как в эталоне. Штатный Button egui текст при широкой кнопке
    // ставит слева — рисуем прямоугольник и текст сами (приём
    // danger_primary_button), клик — Sense::click по той же зоне.
    if min_w > 0.0 {
        let (fill, fg) = if enabled {
            (theme::MINT, theme::ON_MINT)
        } else {
            (theme::SURFACE_HIGHEST, theme::TEXT_DIM)
        };
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(min_w, 34.0), egui::Sense::click());
        let resp = resp.accessible_name(name.unwrap_or(text));
        ui.painter()
            .rect_filled(rect, CornerRadius::same(theme::RADIUS_CONTAINER), fill);
        let font_id = egui::TextStyle::Button.resolve(ui.style());
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            text,
            font_id,
            fg,
        );
        if enabled {
            primary_hover_glow(ui, &resp);
        }
        return enabled && resp.clicked();
    }
    // Disabled (#2443): add_enabled(false) глушит альфу MINT+ON_MINT в
    // нечитаемое «болото» — рисуем явную приглушённую палитру и гейтим
    // клик сами, виджет при этом остаётся доступным дереву.
    let (fill, fg, stroke) = if enabled {
        (theme::MINT, theme::ON_MINT, Stroke::NONE)
    } else {
        (
            theme::SURFACE_HIGHEST,
            theme::TEXT_DIM,
            Stroke::new(1.0, theme::BORDER),
        )
    };
    let btn = egui::Button::new(RichText::new(text).strong().color(fg))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTAINER))
        .min_size(egui::vec2(min_w, 34.0));
    let resp = ui.add(btn);
    if enabled {
        primary_hover_glow(ui, &resp);
    }
    let clicked = enabled && resp.clicked();
    // Disabled не выглядит кликабельной (#2443 ревью L4): виджет мы
    // добавляем включённым в egui-смысле, поэтому курсор-руку глушим явно.
    if !enabled {
        resp.clone().on_hover_cursor(egui::CursorIcon::Default);
    }
    resp.accessible_name(name.unwrap_or(text));
    clicked
}

/// Первичная кнопка с явным доступным именем (видимый текст — макетный).
pub fn primary_button_named(ui: &mut egui::Ui, text: &str, name: &str) -> bool {
    let resp = ui.add(
        egui::Button::new(RichText::new(text).strong().color(theme::ON_MINT))
            .fill(theme::MINT)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(theme::RADIUS_CONTAINER))
            .min_size(egui::vec2(0.0, 34.0)),
    );
    let resp = resp.accessible_name(name);
    primary_hover_glow(ui, &resp);
    resp.clicked()
}

/// Опасное действие: красная рамка, красная заливка-тинт, красный текст;
/// `name` — доступное имя, если видимый текст длиннее канонического (#2371).
pub fn danger_button(ui: &mut egui::Ui, text: &str, name: Option<&str>) -> bool {
    let btn = egui::Button::new(RichText::new(text).strong().color(theme::ERROR))
        .fill(theme::alpha(theme::ERROR, 64))
        .stroke(Stroke::new(1.0, theme::alpha(theme::ERROR, 180)))
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTAINER))
        .min_size(egui::vec2(0.0, 34.0));
    let resp = ui.add(btn);
    let resp = match name {
        Some(n) => resp.accessible_name(n),
        None => resp,
    };
    resp.clicked()
}

/// Вторичная кнопка футера: рамка + обычный текст.
pub fn ghost_button(ui: &mut egui::Ui, text: &str) -> bool {
    ui.add(
        egui::Button::new(text)
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0, theme::BORDER))
            .corner_radius(CornerRadius::same(theme::RADIUS_CONTAINER))
            .min_size(egui::vec2(0.0, 34.0)),
    )
    .clicked()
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
    let mut job = egui::text::LayoutJob::default();
    use egui::text::LayoutSection;
    job.sections.push(LayoutSection {
        leading_space: 0.0,
        byte_range: egui::text::ByteIndex(0)..egui::text::ByteIndex(glyph.len() + 1),
        format: egui::TextFormat {
            font_id: egui::FontId::monospace(theme::TEXT_12),
            color: theme::MINT,
            ..Default::default()
        },
    });
    job.text = format!("{glyph} ");
    let start = job.text.len();
    job.text.push_str(text);
    job.sections.push(LayoutSection {
        leading_space: 0.0,
        byte_range: egui::text::ByteIndex(start)..egui::text::ByteIndex(start + text.len()),
        format: egui::TextFormat {
            font_id: egui::FontId::monospace(theme::TEXT_12),
            color: theme::TEXT_DIM,
            ..Default::default()
        },
    });
    let tail = " ◈";
    let tstart = job.text.len();
    job.text.push_str(tail);
    job.sections.push(LayoutSection {
        leading_space: 0.0,
        byte_range: egui::text::ByteIndex(tstart)..egui::text::ByteIndex(tstart + tail.len()),
        format: egui::TextFormat {
            font_id: egui::FontId::monospace(theme::TEXT_12),
            color: theme::SKY,
            ..Default::default()
        },
    });
    ui.add(Label::new(job));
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

/// Кегль подписи поля секрета — дробный, по строке эталона; вне шкалы.
const SECRET_LABEL_SIZE: f32 = 12.5;

/// Подпись поля модалки секрета: обычный регистр эталона
/// (`font-label text-label-md` без uppercase, #2551 S6).
pub fn field_label_plain(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.label(
        RichText::new(text)
            .size(SECRET_LABEL_SIZE)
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
            p.rect_filled(
                r.shrink(1.0),
                CornerRadius::same(theme::RADIUS_TAG),
                theme::MINT,
            );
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
        if let Some(rest) = title.strip_prefix("⚠ ") {
            crate::icons::warning_icon(ui, 18.0);
            ui.label(theme::heading(rest, theme::TEXT_19, theme::TEXT));
        } else if title == "OAuth клиент создан" {
            // Экран секрета (#2531 S8): мятный щит перед заголовком.
            crate::icons::shield_check_icon(ui, 20.0, theme::MINT);
            ui.label(theme::heading(title, theme::TEXT_19, theme::TEXT));
        } else {
            ui.label(theme::heading(title, theme::TEXT_19, theme::TEXT));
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
            let danger_hit = if cfg.danger_outline {
                crate::icons::danger_outline_button(
                    ui,
                    cfg.primary_text,
                    cfg.primary_name.unwrap_or(cfg.primary_text),
                    cfg.primary_enabled,
                )
            } else {
                primary_button_enabled(
                    ui,
                    cfg.primary_text,
                    cfg.primary_enabled,
                    cfg.primary_name,
                    cfg.danger_primary,
                )
            };
            if danger_hit {
                outcome.primary = true;
            }
            if cfg.show_cancel && ghost_button(ui, "Отмена") {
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

    #[test]
    fn soft_breaks_markdown_edge_contract_outputs() {
        // Пины граней контракта #2453, не накрытых таблицей среза 0:
        // ожидания сняты с кода до распиловки (база ebac3fcd). a16z —
        // 16 символов и ZWSP: ритм soft_breaks для сегментов длиннее
        // капов, где литерал нечитаем.
        let a16z = format!("{}\u{200b}", "a".repeat(16));
        let cases: &[(&str, &str)] = &[
            // Пункт 6: word НЕ сбрасывается — ZWSP после 10-го `b`, а не 15-го.
            (
                "aaaaa[https://example.com/abc]bbbbbbbbbbbbbbbbbbbb",
                "aaaaa[https://\u{200b}example.\u{200b}com/abc]bbbbbbbbbb\u{200b}bbbbbbbbbb",
            ),
            // Пункт 4: автолинк внутри текста ссылки подавлен (in_link_text).
            (
                "[текст <https://example.com/very_long_path>](https://example.com/x)",
                "[текст <https:/\u{200b}/example.\u{200b}com/very_\u{200b}long_path>](https://example.com/x)",
            ),
            // Пункт 7: path-like со схемой — href как есть, не фрагмент.
            (
                "токен ftp://example.com/some/very_long_path_here конец",
                "токен [ftp://example.\u{200b}com/some/\u{200b}very_long_\u{200b}path_here](<ftp://example.com/some/very_long_path_here>) конец",
            ),
            // Пункт 5: несбалансированная `)` хвоста печатается дважды.
            (
                "см https://example.com/a_very_long_path) конец",
                "см [https://\u{200b}example.\u{200b}com/a_very_\u{200b}long_path](<https://example.com/a_very_long_path>))) конец",
            ),
            // Пункт 6: видимый текст с www.-префиксом тоже URL-форма.
            (
                "[www.example.com/a_very_long_path](https://example.com/x)",
                "[www.example.\u{200b}com/a_very_\u{200b}long_path](https://example.com/x)",
            ),
            // Пункт 5: bare-URL в самом начале входа (начальное at_token_start).
            (
                "https://example.com/a_very_long_path_here",
                "[https://\u{200b}example.\u{200b}com/a_very_\u{200b}long_path_\u{200b}here](<https://example.com/a_very_long_path_here>)",
            ),
            // Пункт 3: после закрывающего backtick конверсии снова работают.
            (
                "`код` https://example.com/very_long_path_here",
                "`код` [https://\u{200b}example.\u{200b}com/very_\u{200b}long_path_\u{200b}here](<https://example.com/very_long_path_here>)",
            ),
            // Пункт 5, граница: ровно 8 символов после обрезки — конвертируется.
            ("см http://a конец", "см [http://a](<http://a>) конец"),
            // Пункт 7, граница: ровно 32 символа и две `/` — конвертируется.
            (
                "токен aaaaaaaaaa/bbbbbbbbbb/cccccccccc конец",
                "токен [aaaaaaaaaa/\u{200b}bbbbbbbbbb/\u{200b}cccccccccc](<#aaaaaaaaaa/bbbbbbbbbb/cccccccccc>) конец",
            ),
            // Пункт 7, граница: 31 символ — не конвертируется.
            (
                "токен aaaaaaaaaa/bbbbbbbbbb/ccccccccc конец",
                "токен aaaaaaaaaa/\u{200b}bbbbbbbbbb/\u{200b}ccccccccc конец",
            ),
            // Пункт 5, граница: обрезанная длина ровно 7 — не конвертируется.
            ("см www.abc конец", "см www.abc конец"),
            // Пункт 1: перевод строки внутри destination копируется дословно.
            (
                "[t](https://example.com/a\nb) хвост",
                "[t](https://example.com/a\nb) хвост",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(soft_breaks_markdown(input), *expected, "вход: {input:?}");
        }

        // Пункт 4, кап 220: ahead урезается до 220 символов («https://» +
        // 212 букв), следующий символ глотается как закрывающий `>`,
        // остаток токена идёт дефолтной веткой.
        let cap220 = format!(
            "текст [https://\u{200b}{}{}](<https://{}>){}a> конец",
            a16z.repeat(13),
            "a".repeat(4),
            "a".repeat(212),
            a16z,
        );
        assert_eq!(
            soft_breaks_markdown(&format!("текст <https://{}> конец", "a".repeat(230))),
            cap220,
            "автолинк за капом 220"
        );

        // Пункт 5, кап 500: токен режется до 501 символа («https://» + 493
        // буквы), хвост сверх капа остаётся в итераторе.
        let cap500 = format!(
            "см [https://\u{200b}{}{}](<https://{}>){}{} конец",
            a16z.repeat(30),
            "a".repeat(13),
            "a".repeat(493),
            a16z,
            "a".repeat(11),
        );
        assert_eq!(
            soft_breaks_markdown(&format!("см https://{} конец", "a".repeat(520))),
            cap500,
            "bare-URL за капом 500"
        );

        // Пункт 7: длина от 32, но ровно один `/` — не конвертируется.
        assert_eq!(
            soft_breaks_markdown(&format!(
                "токен {}/{} конец",
                "a".repeat(20),
                "b".repeat(15)
            )),
            format!(
                "токен {}\u{200b}aaaa/{}\u{200b}bbbb конец",
                "a".repeat(16),
                "b".repeat(11)
            ),
            "path-like с одним слэшем"
        );

        // Пункт 6, кап 500: ahead урезается до 500 («https://» + 492 буквы),
        // остаток токена идёт дефолтной веткой внутри текста ссылки.
        assert_eq!(
            soft_breaks_markdown(&format!(
                "[https://{}](https://example.com/x)",
                "a".repeat(520)
            )),
            format!(
                "[https://\u{200b}{}{}{}{}](https://example.com/x)",
                a16z.repeat(30),
                "a".repeat(12),
                a16z,
                "a".repeat(12),
            ),
            "явная URL-форма за капом 500"
        );

        // Пункт 7, кап 500: токен режется до 501 символа (100/100/299),
        // остаток идёт дефолтной веткой после ссылки. Видимый текст —
        // тот же soft_breaks; пин капа несут href и хвост после ссылки.
        let trimmed7 = format!(
            "{}/{}/{}",
            "a".repeat(100),
            "b".repeat(100),
            "c".repeat(299)
        );
        let c16z = format!("{}\u{200b}", "c".repeat(16));
        assert_eq!(
            soft_breaks_markdown(&format!(
                "токен {}/{}/{} конец",
                "a".repeat(100),
                "b".repeat(100),
                "c".repeat(340)
            )),
            format!(
                "токен [{}](<#{trimmed7}>){}{} конец",
                soft_breaks(&trimmed7),
                c16z.repeat(2),
                "c".repeat(9)
            ),
            "path-like за капом 500"
        );
    }

    #[test]
    fn soft_breaks_markdown_spares_link_destinations() {
        let md = "текст [ссылка](https://example.com/a_very_long_path/with_segments) и board/repo_write2w_patch_cells далее";
        let out = soft_breaks_markdown(md);
        assert!(
            out.contains("](https://example.com/a_very_long_path/with_segments)"),
            "href дословно: {out}"
        );
        assert!(out.contains('\u{200b}'), "plain-токен разорван: {out}");
        let auto = soft_breaks_markdown(" <https://example.com/a_very_long_path_here> ");
        assert!(
            auto.contains("](<https://example.com/a_very_long_path_here>)"),
            "автолинк переписан в явную форму с дословным href: {auto}"
        );
        assert!(
            auto.contains('\u{200b}'),
            "видимый текст автолинkeys разорван: {auto}"
        );
        // #2449: plain-ключ пути без схемы (как «(ключ blobs/…png);» из #2441)
        // конвертируется в явную ссылку с фрагмент-href; хвосты ); — снаружи.
        let key = soft_breaks_markdown(
            "(ключ blobs/uwuwu/2441/6557a286-ca6d-4871-9e3a-7dc0baff2ae3-board-empty-2441.png); карточка",
        );
        assert!(
            key.contains(
                "](<#blobs/uwuwu/2441/6557a286-ca6d-4871-9e3a-7dc0baff2ae3-board-empty-2441.png>)"
            ),
            "ключ конвертирован в явную форму: {key}"
        );
        assert!(key.contains("); карточка"), "хвосты за ссылкой: {key}");
        let bare =
            soft_breaks_markdown("текст https://example.com/a_very_long_path/with_segments конец.");
        assert!(
            bare.contains("](<https://example.com/a_very_long_path/with_segments>)"),
            "bare URL конвертирован, href дословный: {bare}"
        );
        assert!(
            bare.ends_with("конец."),
            "хвостовая пунктуация не в href: {bare}"
        );
        assert_eq!(soft_breaks("короткое слово"), "короткое слово");
        // Видимый текст bare-ссылки декодирован (#2443), href дословен.
        let enc = soft_breaks_markdown("см. https://example.com/%D0%90%D0%B9%D1%82%D0%B8");
        assert!(enc.contains("Айти"), "видимый текст декодирован: {enc}");
        assert!(
            enc.contains("](<https://example.com/%D0%90%D0%B9%D1%82%D0%B8>)"),
            "href дословен: {enc}"
        );
        // Явная ссылка с URL-текстом: текст декодирован, dest дословен.
        let expl =
            soft_breaks_markdown("[https://example.com/%D0%90%D0%B9%D1%82%D0%B8](https://example.com/%D0%90%D0%B9%D1%82%D0%B8)");
        assert!(expl.contains("Айти"), "явный текст декодирован: {expl}");
        assert!(
            expl.contains("](https://example.com/%D0%90%D0%B9%D1%82%D0%B8)"),
            "явный href дословен: {expl}"
        );
    }

    #[test]
    fn soft_breaks_markdown_exact_outputs() {
        // Характеризация #2453 (срез 0): точные выводы по пунктам контракта
        // 1-10 диспетчеризации. Ожидания сняты с кода до распиловки;
        // распил обязан сохранить их посимвольно, включая удвоение хвоста
        // в ветках bare-URL и path-like (пункты 5 и 7).
        let cases: &[(&str, &str)] = &[
            // Пункты 1+9: destination копируется дословно, без ZWSP.
            (
                "[текст](https://example.com/a_very_long_destination_path_here) конец",
                "[текст](https://example.com/a_very_long_destination_path_here) конец",
            ),
            // Пункт 1: первая `)` закрывает destination даже при вложенной `(`;
            // остаток идёт обычной веткой (здесь вывод случайно совпадает со входом).
            (
                "[t](https://example.com/a(b)c) хвост",
                "[t](https://example.com/a(b)c) хвост",
            ),
            (
                "[текст](https://example.com/a_(b)) хвост",
                "[текст](https://example.com/a_(b)) хвост",
            ),
            // Пункт 1: заголовок с пробелом внутри destination — тоже дословно.
            (
                "[t](https://example.com/a very_long_title_here) хвост",
                "[t](https://example.com/a very_long_title_here) хвост",
            ),
            // Пункты 8+9: обычный текст ссылки не переписывается.
            (
                "[обычный текст](https://example.com/destination) конец",
                "[обычный текст](https://example.com/destination) конец",
            ),
            // Пункт 2: fence в начале строки подавляет конверсии внутри.
            (
                "```\nhttps://example.com/very_long_url_here\n```\nтекст",
                "```\nhttps://\u{200b}example.\u{200b}com/very_\u{200b}long_url_\u{200b}here\n```\nтекст",
            ),
            // Пункт 2: второй fence снова включает подавление.
            (
                "```\nкод\n```\nтекст\n```\nhttps://example.com/very_long_url_here\n```",
                "```\nкод\n```\nтекст\n```\nhttps://\u{200b}example.\u{200b}com/very_\u{200b}long_url_\u{200b}here\n```",
            ),
            // Пункт 2: fence, начавшийся в начале строки, затем конверсия после закрытия.
            (
                "```\nкод https://example.com/very_long_url_here внутри\n```\nпосле https://example.com/very_long_url_here",
                "```\nкод https://\u{200b}example.\u{200b}com/very_\u{200b}long_url_\u{200b}here внутри\n```\nпосле [https://\u{200b}example.\u{200b}com/very_\u{200b}long_url_\u{200b}here](<https://example.com/very_long_url_here>)",
            ),
            // Пункт 2: fence внутри блока кода с явной ссылкой — без конверсий.
            (
                "```\n[https://example.com/very_long_path_here](https://example.com/x)\n```",
                "```\n[https:/\u{200b}/example.\u{200b}com/very_\u{200b}long_path_\u{200b}here](https:/\u{200b}/example.\u{200b}com/x)\n```",
            ),
            // Fence-последовательность не в начале строки идёт в inline-code ветку.
            (
                "текст ```код https://example.com/very_long_url_here``` конец",
                "текст ```код https://\u{200b}example.\u{200b}com/very_\u{200b}long_url_\u{200b}here``` конец",
            ),
            // Пункт 3: inline-code подавляет конверсии.
            (
                "`https://example.com/very_long_url_here` текст",
                "`https:/\u{200b}/example.\u{200b}com/very_\u{200b}long_url_\u{200b}here` текст",
            ),
            // Пункт 4: автолинк переписывается в явную форму.
            (
                "текст <https://example.com/a_very_long_path_here> конец",
                "текст [https://\u{200b}example.\u{200b}com/a_very_\u{200b}long_path_\u{200b}here](<https://example.com/a_very_long_path_here>) конец",
            ),
            // Пункт 4: без `://` автолинк не конвертируется.
            (
                "текст <not-a-url_here> конец",
                "текст <not-a-url_\u{200b}here> конец",
            ),
            // Пункт 5: bare-URL.
            (
                "см https://example.com/a_very_long_path/with_segments конец",
                "см [https://\u{200b}example.\u{200b}com/a_very_\u{200b}long_path/\u{200b}with_segments](<https://example.com/a_very_long_path/with_segments>) конец",
            ),
            // Пункт 5: www. получает https:// в href.
            (
                "см www.example.com/a_very_long_path_here конец",
                "см [https://\u{200b}www.example.\u{200b}com/a_very_\u{200b}long_path_\u{200b}here](<https://www.example.com/a_very_long_path_here>) конец",
            ),
            // Пункт 5: percent-декод видимого текста, href дословен.
            (
                "см https://example.com/%D0%90%D0%B9%D1%82%D0%B8 конец",
                "см [https://\u{200b}example.\u{200b}com/Айти](<https://example.com/%D0%90%D0%B9%D1%82%D0%B8>) конец",
            ),
            // Пункт 5, граница: короче 8 после обрезки — не конвертируется.
            ("см www.ab конец", "см www.ab конец"),
            // Пункт 5, хвост: финальная точка печатается дважды (сырая + повторный проход дефолта).
            (
                "см https://example.com/a_very_long_path_here.",
                "см [https://\u{200b}example.\u{200b}com/a_very_\u{200b}long_path_\u{200b}here](<https://example.com/a_very_long_path_here>)..",
            ),
            // Пункт 5, хвост: финальный `!` — тоже дважды.
            (
                "см https://example.com/a_very_long_path_here!",
                "см [https://\u{200b}example.\u{200b}com/a_very_\u{200b}long_path_\u{200b}here](<https://example.com/a_very_long_path_here>)!!",
            ),
            // Пункт 5: сбалансированная скобка хвостом не режется.
            (
                "см https://example.com/a_(b) конец",
                "см [https://\u{200b}example.\u{200b}com/a_(b)](<https://example.com/a_(b)>) конец",
            ),
            // Пункт 5: точка в конце предложения после пробела — не часть токена, дубля нет.
            (
                "текст https://example.com/a_very_long_path/with_segments конец.",
                "текст [https://\u{200b}example.\u{200b}com/a_very_\u{200b}long_path/\u{200b}with_segments](<https://example.com/a_very_long_path/with_segments>) конец.",
            ),
            // Пункт 6: явная ссылка с URL-текстом, текст декодирован.
            (
                "[https://example.com/%D0%90%D0%B9%D1%82%D0%B8](https://example.com/%D0%90%D0%B9%D1%82%D0%B8)",
                "[https://\u{200b}example.\u{200b}com/Айти](https://example.com/%D0%90%D0%B9%D1%82%D0%B8)",
            ),
            // Пункт 7: path-like ключ, href-фрагмент.
            (
                "ключ blobs/uwuwu/2441/6557a286-ca6d-4871-9e3a-7dc0baff2ae3-board-empty-2441.png конец",
                "ключ [blobs/uwuwu/\u{200b}2441/6557a286-\u{200b}ca6d-4871-\u{200b}9e3a-7dc0baff2ae\u{200b}3-board-\u{200b}empty-2441.\u{200b}png](<#blobs/uwuwu/2441/6557a286-ca6d-4871-9e3a-7dc0baff2ae3-board-empty-2441.png>) конец",
            ),
            // Пункт 7: кириллический токен с двумя `/` и длиной от 32 — тоже path-like.
            (
                "оченьдлинноеслово/разделитель/сновадлинноеслово дальше",
                "[оченьдлинноеслов\u{200b}о/разделитель/\u{200b}сновадлинноеслов\u{200b}о](<#оченьдлинноеслово/разделитель/сновадлинноеслово>) дальше",
            ),
            // Пункт 7, граница: короче 32 — не конвертируется.
            ("путь aa/bb/cc конец", "путь aa/bb/cc конец"),
            // Пункт 7, граница: запрещённый символ `^` в наборе — не конвертируется, остаётся дефолт.
            (
                "токен aaaaaaaaaaaaaaaa/bbbbbbbbbbbbbbbbbb^cccc/dddd конец",
                "токен aaaaaaaaaaaaaaaa\u{200b}/bbbbbbbbbbbbbbb\u{200b}bbb^cccc/\u{200b}dddd конец",
            ),
            // Пункт 7, хвост `);` — дважды: сырой после ссылки и повторный проход дефолта.
            (
                "(ключ blobs/uwuwu/2441/6557a286-ca6d-4871-9e3a-7dc0baff2ae3-board-empty-2441.png); карточка",
                "(ключ [blobs/uwuwu/\u{200b}2441/6557a286-\u{200b}ca6d-4871-\u{200b}9e3a-7dc0baff2ae\u{200b}3-board-\u{200b}empty-2441.\u{200b}png](<#blobs/uwuwu/2441/6557a286-ca6d-4871-9e3a-7dc0baff2ae3-board-empty-2441.png>));); карточка",
            ),
            // Пункт 8: внутри текста ссылки bare-URL не конвертируется.
            (
                "[текст https://example.com/very_long_path_here](https://example.com/x)",
                "[текст https://\u{200b}example.\u{200b}com/very_\u{200b}long_path_\u{200b}here](https://example.com/x)",
            ),
            // Пункт 8 нетерминален: `[]https://…` не конвертируется, дефолт после скобок снимает at_token_start.
            (
                "[]https://example.com/very_long_path_here",
                "[]https:/\u{200b}/example.\u{200b}com/very_\u{200b}long_path_\u{200b}here",
            ),
            // URL не с начала токена не конвертируется (bare-ветка требует at_token_start).
            ("xhttps://e.co/ab", "xhttps:/\u{200b}/e.co/ab"),
            // Пункт 10: дефолт вставляет ZWSP в длинный plain-токен.
            (
                "_____оченьдлинноеслово_____ещёдлинноеслово",
                "_____оченьдлинно\u{200b}еслово__\u{200b}___ещёдлинноесло\u{200b}во",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(soft_breaks_markdown(input), *expected, "вход: {input:?}");
        }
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
            })
            .collect();
        assert_eq!(kinds, vec!["text", "image", "text"]);
        match &segs[1] {
            MdSeg::Image { alt, url } => {
                assert_eq!(alt, "a.jpg");
                assert_eq!(url, "file://x/a.jpg");
            }
            MdSeg::Text(_) => panic!("ожидалась картинка"),
        }
        // Заголовок у destination и скобка внутри голого URL (#2443 L1).
        let titled = split_block_images("![x](https://e.test/a_(b).png \"Заголовок\")");
        match &titled[0] {
            MdSeg::Image { url, .. } => assert_eq!(url, "https://e.test/a_(b).png"),
            MdSeg::Text(_) => panic!("ожидалась картинка с заголовком"),
        }
        // Внутри fenced code block embed не вынимается из кода.
        let fenced = split_block_images("```\n![x](u)\n```\n\n![y](v)");
        let urls: Vec<&str> = fenced
            .iter()
            .filter_map(|s| match s {
                MdSeg::Image { url, .. } => Some(url.as_str()),
                MdSeg::Text(_) => None,
            })
            .collect();
        assert_eq!(urls, vec!["v"], "fenced embed остался текстом: {urls:?}");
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
