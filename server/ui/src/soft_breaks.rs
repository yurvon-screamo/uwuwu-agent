//! Примитивы мягких разрывов и сканер markdown-тел (#2397, #2453,
//! #2744): вынесены из `widgets.rs` механическими переносами при ревью
//! #2744 — файл виджетов рос за счёт сканера и его пинов. Публичный
//! контракт — `soft_breaks_markdown` и `soft_breaks` (лейблы);
//! поведение посимвольно как до выноса (характеризация в тестах).

use std::borrow::Cow;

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
    /// Переиспользуемый буфер сбора метки (#2774 ревью, High):
    /// без аллокации на каждый `[` документа.
    label_buf: String,
    /// Метка в буфере валидна без полного скана (нет пробелов, `[`
    /// и переполнения счётчика) — выставляет `fill_label_ahead`.
    label_fast_ok: bool,
    /// Байтовый индекс начала текущей строки в `out` (ревью #2774
    /// раунд 2): поддерживается при каждой печати `\n`, поиск назад
    /// по выходу не нужен.
    line_start: usize,
    /// Кэш сбора метки для текущего `[`: длина выхода в момент
    /// триггера монотонно растёт, поэтому совпадение ключа означает
    /// тот же `[` (общий проход для обоих шагов синтаксиса).
    label_cached_at: usize,
    label_cached_close: Option<usize>,
    /// Позиция конца последнего дословного спана определения в `out`.
    last_refdef_end: Option<usize>,
    /// Диапазоны строк текущего окна разбора блочного старта
    /// (параллельно строкам окна в `step_refdef`).
    win_ranges: Vec<(usize, usize)>,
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
            label_buf: String::new(),
            label_fast_ok: false,
            line_start: 0,
            label_cached_at: usize::MAX,
            label_cached_close: None,
            last_refdef_end: None,
            win_ranges: Vec::new(),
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
            if self.step_syntax_forms(ch) {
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

    /// Пункты 11–12 контракта (#2744): синтаксические строки и метки
    /// сносок — последовательный поддиспетчер в прежнем порядке.
    fn step_syntax_forms(&mut self, ch: char) -> bool {
        if self.step_syntax_line(ch) {
            return true;
        }
        if self.step_footnote_label(ch) {
            return true;
        }
        if self.step_refdef(ch) {
            return true;
        }
        self.step_ref_label(ch)
    }

    /// Пункт 11 контракта (#2744): синтаксическая строка целиком —
    /// разделитель таблицы или однородная строка — копируется дословно
    /// (цитатный разделитель — с вставленным ZWSP, #2790):
    /// ZWSP внутри неё у pulldown вместо таблицы даёт абзац сырого md.
    /// Гарды только начало строки и не fence: `in_code`/`in_link_text`
    /// липнут через пустые строки, а синтаксис абзац прерывает на
    /// блочном уровне. Перевод строки шаг не потребляет — его ведёт
    /// дефолт, пост-состояние тождественно обычному переводу строки.
    fn step_syntax_line(&mut self, ch: char) -> bool {
        if !self.at_line_start || self.in_fence {
            return false;
        }
        if !matches!(
            ch,
            '|' | ':' | '-' | '_' | '*' | '=' | '>' | '+' | '0'..='9' | ' ' | '\t'
        ) {
            return false;
        }
        let line: String = std::iter::once(ch)
            .chain(self.chars.clone())
            .take_while(|c| *c != '\n')
            .collect();
        if Self::is_syntax_line(&line) {
            self.out.push_str(&line);
        } else if let Some(pos) = Self::quoted_delimiter_zwsp_pos(&line) {
            // Цитатный разделитель таблицы (#2790): строка копируется
            // дословно с одним ZWSP внутри разделителя — понижение в
            // текст для всех форм, включая spaced, у которой длинного
            // токена для общего пути нет.
            self.out.push_str(&line[..pos]);
            self.out.push('\u{200b}');
            self.out.push_str(&line[pos..]);
        } else {
            return false;
        }
        consume_chars(&mut self.chars, line.chars().count() - 1);
        self.at_line_start = false;
        true
    }

    fn is_syntax_line(line: &str) -> bool {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let (quoted, content) = Self::strip_containers(line);
        if Self::is_table_delimiter(content) {
            // Таблица в blockquote: egui_commonmark 0.26 рендерит
            // Tag::Table в цитате с потерей/склейкой следующего текста
            // (пины markdown_render) — цитатный разделитель дословно не
            // освобождается: понижение в текст для всех форм делает
            // step_syntax_line явной вставкой ZWSP (#2790). Рендер сетки
            // в цитате — предел зависимости, принят как данность.
            return !quoted;
        }
        Self::is_homogeneous_line(content)
    }

    /// Позиция вставки ZWSP в цитатном разделителе таблицы (#2790):
    /// перед последним пайпом замкнутого разделителя (совпадает с
    /// master-ожиданием компактной формы; хвостовые пробелы после
    /// закрывающего пайпа парсер принимает — перед проверкой
    /// срезаются), после последнего дефиса — незамкнутого. Условие —
    /// то же зеркало, что у освобождения: `strip_containers` дал
    /// `quoted`, содержимое — разделитель.
    fn quoted_delimiter_zwsp_pos(line: &str) -> Option<usize> {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let (quoted, content) = Self::strip_containers(line);
        if !quoted || !Self::is_table_delimiter(content) {
            return None;
        }
        let base = line.len() - content.len();
        let body = content.trim_end_matches(' ');
        let at = if body.ends_with('|') {
            body.rfind('|')?
        } else {
            body.rfind('-')? + 1
        };
        Some(base + at)
    }

    /// Снятие сегментов контейнеров без потолка отступа: перед каждым
    /// сегментом — пробелы и табы в любом количестве; сегмент `>` —
    /// маркер плюс необязательный один пробел; сегмент маркера пункта
    /// списка — маркер (`-`, `*`, `+`, `1.`, `1)`) и пробелы/табы после
    /// него. Сегменты повторяются. Потолка нет: колонку содержимого
    /// считает парсер (`scan_listitem`), сканер зеркалит эффект —
    /// синтаксис внутри пункта списка классифицируется по содержимому.
    /// Возвращает также флаг цитаты (был сегмент `>`).
    fn strip_containers(s: &str) -> (bool, &str) {
        let mut rest = s;
        let mut quoted = false;
        loop {
            let trimmed = rest.trim_start_matches([' ', '\t']);
            if let Some(after) = trimmed.strip_prefix('>') {
                quoted = true;
                rest = after.strip_prefix(' ').unwrap_or(after);
            } else if let Some(after) = Self::strip_list_marker(trimmed) {
                rest = after;
            } else if let Some(after) = trimmed.strip_prefix(':') {
                // Маркер definition list (ENABLE_DEFINITION_LIST в продовых
                // опциях бэкенда): `:` без требования пробела. Класс 1
                // таблицы при этом не страдает: `:---|---` после снятия
                // остаётся `---|---` с пайпом и дефисами — совпадение
                // класса проверяется уже по содержимому.
                rest = after.trim_start_matches([' ', '\t']);
            } else {
                return (quoted, trimmed);
            }
        }
    }

    /// Снятие маркера пункта списка с начала содержимого: пуля
    /// `-`/`*`/`+` или цифра/цифры с `.`/`)`, затем пробел или таб;
    /// содержимое после маркера — без ведущего отступа. Не маркер —
    /// None, строка идёт как есть.
    fn strip_list_marker(s: &str) -> Option<&str> {
        let bytes = s.as_bytes();
        let marker_len = match bytes.first() {
            Some(b'-' | b'*' | b'+') => 1,
            Some(b'0'..=b'9') => {
                let digits = bytes.iter().take_while(|c| c.is_ascii_digit()).count();
                if digits > 9 {
                    return None;
                }
                match bytes.get(digits) {
                    Some(b'.') | Some(b')') => digits + 1,
                    _ => return None,
                }
            }
            _ => return None,
        };
        s[marker_len..]
            .strip_prefix([' ', '\t'])
            .map(|after| after.trim_start_matches([' ', '\t']))
    }

    /// Зеркало `scan_table_head`: символы только пробел, `|`, `:`, `-`
    /// (таб после содержимого парсер отклоняет), минимум один пайп и
    /// один дефис. Дефис обязателен у каждого столбца, замкнутого
    /// пайпом; хвостовой незамкнутый сегмент (включая хвостовые пробелы
    /// после закрывающего пайпа — парсер их принимает) парсер принимает
    /// и без дефиса — зеркало повторяет одним механизмом, отдельного
    /// снятия хвостовых пробелов не нужно. Ведущий пайп необязателен.
    fn is_table_delimiter(content: &str) -> bool {
        if !content.chars().all(|c| matches!(c, ' ' | '|' | ':' | '-')) {
            return false;
        }
        if !content.contains('|') || !content.contains('-') {
            return false;
        }
        let mut cols: Vec<&str> = content.split('|').collect();
        if content.starts_with('|') {
            cols.remove(0);
        }
        let terminated = content.ends_with('|');
        if terminated {
            cols.pop();
        }
        let checked = if terminated {
            cols.len()
        } else {
            cols.len().saturating_sub(1)
        };
        !cols.is_empty() && cols[..checked].iter().all(|col| col.contains('-'))
    }

    /// Зеркало тематического разрыва (`scan_hrule`) и setext
    /// (`scan_setext_heading`): один маркер `-`, `_`, `*` или `=`
    /// повторён от 3 раз; у `-`, `_`, `*` пробелы и табы между маркерами
    /// допустимы, у `=` — только хвостовые.
    fn is_homogeneous_line(content: &str) -> bool {
        let marker = match content.chars().next() {
            Some(c @ ('-' | '_' | '*' | '=')) => c,
            _ => return false,
        };
        let eq = marker == '=';
        let mut count = 0usize;
        let mut after_space = false;
        for c in content.chars() {
            if c == marker {
                if eq && after_space {
                    return false;
                }
                count += 1;
            } else if c == ' ' || c == '\t' {
                after_space = true;
            } else {
                return false;
            }
        }
        count >= 3
    }

    /// Пункт 12 контракта (#2744): метка сноски `[^…]` копируется
    /// дословно в определении и использовании — ZWSP внутри метки
    /// рассинхронизирует их у парсера. Предикат зеркалит парсера в
    /// продовом режиме (`parse_refdef_label` без GFM: метка до первого
    /// неэкранированного `]` на той же строке, без неэкранированных `[`,
    /// пробелы и табы внутри разрешены, кап 1000 единиц). Гард только
    /// не fence — `in_code` липнет через абзацы, как у соседнего шага.
    /// Пост-состояние: `word` продвигается посимвольно как в дефолте на
    /// HEAD (с порогами сброса, но без эмиссии ZWSP в спан), флаги
    /// начала сняты `mark_terminal()`.
    fn step_footnote_label(&mut self, ch: char) -> bool {
        if self.in_fence || ch != '[' || self.chars.peek() != Some(&'^') {
            return false;
        }
        let Some(span) = Self::scan_footnote_span(self.chars.clone()) else {
            return false;
        };
        let count = span.chars().count();
        self.out.push_str(&span);
        consume_chars(&mut self.chars, count - 1);
        let mut scratch = String::new();
        for c in span.chars() {
            push_soft_break(&mut scratch, c, &mut self.word);
        }
        self.in_link_text = false;
        self.mark_terminal();
        true
    }

    /// Сканирование спана метки сноски: итератор стоит за `[`, следующий
    /// символ — `^` (гард вызывающего). Возвращает полный спан `[^…]`
    /// или None при нарушении предиката (см. шаг выше).
    fn scan_footnote_span(mut label: impl Iterator<Item = char>) -> Option<String> {
        label.next(); // '^'
        let mut span = String::from("[^");
        let mut units = 0usize;
        let mut has_content = false;
        loop {
            match label.next() {
                Some('\\') => {
                    let esc = label.next()?;
                    if esc == '\n' {
                        return None;
                    }
                    span.push('\\');
                    span.push(esc);
                    units += 2;
                    has_content = true;
                }
                Some('[') | Some('\n') | None => return None,
                Some(']') => {
                    span.push(']');
                    break;
                }
                Some(c) => {
                    span.push(c);
                    if c != ' ' && c != '\t' {
                        has_content = true;
                    }
                    units += if c.is_ascii() { 1 } else { c.len_utf8() };
                }
            }
            if units >= 1000 {
                return None;
            }
        }
        if has_content {
            Some(span)
        } else {
            None
        }
    }

    /// Пункт 13 контракта (#2774): определение ссылки `[label]: dest`
    /// на блочном старте копируется дословно одной строкой — любая
    /// конверсия внутри (bare-URL, автолинк, path-like, ZWSP в длинном
    /// назначении) ломает распознавание у парсера. Предикат формы
    /// зеркалит pulldown-cmark 0.13.6 (зафиксирован в `Cargo.lock`):
    /// `parse_refdef_total`, `parse_refdef_label`, `scan_refdef`,
    /// `scan_refdef_space`, `scan_refdef_title`, `scan_link_dest`,
    /// `scan_link_label_rest` целиком, включая счётчик `codepoints` и
    /// ветки `scan_space(4)`; при обновлении парсера в той же задаче
    /// зеркало пересверяется с исходниками новой версии. Статусный
    /// слой сбора (`scan_form_status`, `scan_dest_status`,
    /// `scan_refdef_space_status`, `scan_refdef_title_status`,
    /// `scan_blank_status`) зеркалит те же функции с детектом
    /// усечения буфера и пересверяется вместе с ними. Гард — только
    /// не fence; `^` в первой позиции метки — сноска, не определение.
    fn step_refdef(&mut self, ch: char) -> bool {
        if self.in_fence || ch != '[' || self.chars.peek() == Some(&'^') {
            return false;
        }
        // Дешёвые гейты до дорогого разбора (ревью #2774, High):
        // префикс текущей строки — по слайсу выхода, форма метки с
        // `:` — ограниченным сбором до первого `]`. Полный разбор
        // предыдущих строк и ahead-скан формы — только для
        // подтверждённых кандидатов `[label]:` на старте строки.
        let (indent, quote_count, list_marker, segments_col, rest_empty) = {
            let info = strip_line_info(self.cur_line_prefix());
            (
                info.indent,
                info.quote_count,
                info.list_marker,
                info.segments_col,
                info.rest.is_empty(),
            )
        };
        if !rest_empty {
            return false;
        }
        let ctx = LabelCtx {
            quote_count,
            list_col: list_marker.map(|_| segments_col),
        };
        let Some(close_idx) = self.fill_label_ahead_cached(ch) else {
            return false;
        };
        if !self.label_buf[close_idx + 1..].starts_with(':') {
            return false;
        }
        if !self.label_fast_ok {
            let Some(_label_end) = scan_label_rest(&self.label_buf[1..], &ctx, true) else {
                return false;
            };
        }
        let lines = self.window_lines();
        let cur_info = strip_line_info(self.cur_line_prefix());
        let footnote = Self::footnote_block_start(&lines, &cur_info);
        if indent > 3 && !footnote {
            return false;
        }
        let prev_refdef = self
            .win_ranges
            .last()
            .is_some_and(|&range| self.range_ends_with_refdef(range));
        if !footnote && !self.refdef_block_start(&lines, &cur_info, footnote, prev_refdef) {
            return false;
        }
        let ahead = self.collect_form(close_idx, &ctx);
        let Some(consumed) = scan_refdef_form(&ahead, &ctx) else {
            return false;
        };
        let span = ahead[..consumed].to_string();
        self.emit_verbatim_span(&span);
        self.last_refdef_end = Some(self.out.len());
        true
    }

    /// Пункт 14 контракта (#2774): метка использования не следует за
    /// `(` — копируется дословно (shortcut, collapsed, full, картинка):
    /// ZWSP в метке использования рассинхронизирует её с определением
    /// у парсера. Исключение `^` — на обеих базах (сноски раньше).
    /// Гард — только не fence: inline-code в скобках получает тот же
    /// дословный спан (поименованная дельта док-комментария модуля).
    fn step_ref_label(&mut self, ch: char) -> bool {
        if self.in_fence || ch != '[' || self.chars.peek() == Some(&'^') {
            return false;
        }
        // Ограниченный сбор до первого неэкранированного `]` (+1
        // символ): явные ссылки `[text](url)` отпадают по символу
        // после `]` без разбора выхода и без скана метки (ревью #2774, High).
        let Some(close_idx) = self.fill_label_ahead_cached(ch) else {
            return false;
        };
        if self.label_buf[close_idx + 1..].starts_with('(') {
            return false;
        }
        let label_end = if self.label_fast_ok {
            close_idx
        } else {
            let ctx = ctx_from_info(&strip_line_info(self.cur_line_prefix()));
            let Some(end) = scan_label_rest(&self.label_buf[1..], &ctx, true) else {
                return false;
            };
            end
        };
        if self.label_buf[1 + label_end..].starts_with('(') {
            return false;
        }
        let span = self.label_buf[..1 + label_end].to_string();
        self.emit_verbatim_span(&span);
        true
    }

    /// Дословный спан (#2774, прецедент сносок): печать без ZWSP,
    /// `word` продвигается симуляцией дефолта по спану. Состояние
    /// кода синхронизируется с парностью backtick внутри спана
    /// (ревью #2774, Common): fence-тройка в начале строки спана
    /// переключает `in_fence` без продвижения `word` (как шаг fence
    /// на HEAD), одиночные backtick вне fence — `in_code`.
    fn emit_verbatim_span(&mut self, span: &str) {
        let chars: Vec<char> = span.chars().collect();
        let mark = self.out.len();
        self.out.push_str(span);
        if let Some(pos) = span.rfind('\n') {
            self.line_start = mark + pos + 1;
        }
        consume_chars(&mut self.chars, chars.len() - 1);
        let mut scratch = String::new();
        let mut line_start = false;
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c == '`'
                && line_start
                && chars.get(i + 1) == Some(&'`')
                && chars.get(i + 2) == Some(&'`')
            {
                self.in_fence = !self.in_fence;
                i += 3;
                line_start = false;
                continue;
            }
            if c == '`' && !self.in_fence {
                self.in_code = !self.in_code;
            }
            push_soft_break(&mut scratch, c, &mut self.word);
            line_start = c == '\n';
            i += 1;
        }
        self.in_link_text = false;
        self.mark_terminal();
    }

    /// Текущая незавершённая строка выхода — слайс по поддерживаемому
    /// индексу начала строки за O(1) (ревью #2774 раунд 2).
    fn cur_line_prefix(&self) -> &str {
        &self.out[self.line_start..]
    }

    /// Сбор метки с кэшем на текущий `[` (ревью #2774, раунд 2):
    /// шаги определения и метки использования делят один проход.
    /// Ключ кэша — длина выхода в момент триггера: между двумя
    /// соседними `[` выход строго растёт, а между шагами одного `[`
    /// без эмиссии не меняется.
    fn fill_label_ahead_cached(&mut self, ch: char) -> Option<usize> {
        if self.label_cached_at == self.out.len() {
            return self.label_cached_close;
        }
        let result = self.fill_label_ahead(ch);
        self.label_cached_at = self.out.len();
        self.label_cached_close = result;
        result
    }

    /// Ограниченный сбор вперёд в переиспользуемый буфер до первого
    /// неэкранированного `]` плюс один символ за ним. Кап 16384
    /// СИМВОЛА без `]` — отказ шага: граница названа явно и
    /// согласована с прежним пределом ahead-скана (`take(16384)`
    /// считал символы); метки длиннее капа идут HEAD-поведением.
    /// Возвращает байтовый индекс `]` в буфере. Экранирование — как в
    /// `scan_label_rest`: `\` + пунктуация экранирует следующий
    /// символ. Ранние отсечения (ревью раунда 2): неэкранированный
    /// `[` внутри метки и капа счётчика `codepoints` до первого
    /// пробела обрекают скан — сбор прерывается сразу, а не доходит
    /// до `]`/капа.
    fn fill_label_ahead(&mut self, ch: char) -> Option<usize> {
        let mut it = self.chars.clone();
        self.label_buf.clear();
        self.label_buf.push(ch);
        self.label_fast_ok = false;
        let mut escaped = false;
        // Быстрая валидация по ходу сбора: метка без пробельных
        // символов, без неэкранированного `[` и ниже капа счётчика
        // `codepoints` полный скан не требует (эквивалент веток
        // `scan_label_rest` для этого подмножества).
        let mut fast_ok = true;
        let mut saw_ws = false;
        let mut codepoints = 0usize;
        let mut has_content = false;
        let mut chars_seen = 1usize;
        while chars_seen < 16384 {
            let c = it.next()?;
            chars_seen += 1;
            self.label_buf.push(c);
            if escaped {
                escaped = false;
                codepoints += 2;
                has_content = true;
                if !saw_ws && codepoints >= 1000 {
                    return None;
                }
                continue;
            }
            match c {
                '\\' => {
                    if matches!(it.peek(), Some(&next) if is_ascii_punct(next)) {
                        escaped = true;
                    } else {
                        has_content = true;
                    }
                }
                '[' => return None,
                ']' => {
                    let close_idx = self.label_buf.len() - 1;
                    self.label_fast_ok = fast_ok && has_content && codepoints < 1000;
                    if let Some(next) = it.next() {
                        self.label_buf.push(next);
                    }
                    return Some(close_idx);
                }
                ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c' => {
                    fast_ok = false;
                    saw_ws = true;
                }
                _ => {
                    has_content = true;
                    if !c.is_ascii() {
                        codepoints += c.len_utf8();
                        if !saw_ws && codepoints >= 1000 {
                            return None;
                        }
                    }
                }
            }
        }
        None
    }

    /// Сбор формы до фактического конца формы (ревью #2774, раунды
    /// 3–4): символы дотягиваются из клона итератора по одному;
    /// пост-меточный статус-скан решает, может ли продолжение входа
    /// изменить результат, и запускается по экспоненциальному графику
    /// (128, 256, 512, … символов) — суммарная работа перезапусков
    /// линейна по размеру формы, а не квадратична по числу её строк.
    /// Кап 16384 символа — названная граница как у прежнего ahead.
    /// Буфер стартует с уже собранной метки (`label_buf`, сразу после `[`).
    fn collect_form(&self, close_idx: usize, ctx: &LabelCtx) -> String {
        let mut buf = self.label_buf.clone();
        let after_colon = close_idx + 2;
        let mut it = self.chars.clone();
        for _ in 1..buf.chars().count() {
            it.next();
        }
        let mut chars_seen = buf.chars().count();
        let mut next_check = 128usize;
        while chars_seen < 16384 {
            let Some(c) = it.next() else {
                break;
            };
            buf.push(c);
            chars_seen += 1;
            if chars_seen >= next_check {
                next_check = next_check.saturating_mul(2);
                if matches!(
                    scan_form_status(&buf, after_colon, ctx, false),
                    FormStatus::Stable(_)
                ) {
                    break;
                }
            }
        }
        buf
    }

    /// Диапазон предыдущей завершённой строки перед позицией
    /// `next_start` (началом следующей строки): `[start, content_end)`
    /// без завершающего `\n`; поиск назад ограничен этой строкой.
    fn prev_line_range(&self, next_start: usize) -> Option<(usize, usize)> {
        if next_start == 0 {
            return None;
        }
        let content_end = next_start - 1;
        let start = self.out[..content_end].rfind('\n').map_or(0, |idx| idx + 1);
        Some((start, content_end))
    }

    fn clean_range(&self, range: (usize, usize)) -> String {
        let raw = &self.out[range.0..range.1];
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if raw.contains('\u{200b}') {
            raw.replace('\u{200b}', "")
        } else {
            raw.to_string()
        }
    }

    /// Нужен ли контекст выше этой строки окну разбора: indented-код
    /// и содержимое сноски (отступ ≥ 4), пустая строка (сноска может
    /// продолжаться), строка таблицы без разделителя, setext-форма.
    fn line_needs_more_context(&self, range: (usize, usize), line: &str) -> bool {
        let info = strip_line_info(line);
        if info.indent >= 4 {
            return true;
        }
        if info
            .rest
            .chars()
            .all(|c| matches!(c, ' ' | '\t' | '\x0b' | '\x0c'))
        {
            return true;
        }
        // Строка дословного определения не является табличным
        // контекстом по одному `|` в метке/назначении/заголовке
        // (ревью #2774, раунд 3).
        if info.rest.contains('|')
            && !Self::is_table_delimiter(info.rest)
            && !self.range_ends_with_refdef(range)
        {
            return true;
        }
        let first = info.rest.chars().next().unwrap_or(' ');
        (first == '=' || first == '-')
            && info.indent <= 3
            && info
                .rest
                .chars()
                .all(|c| c == first || c == ' ' || c == '\t')
    }

    /// Окно предыдущих строк для разбора блочного старта (ревью #2774,
    /// раунд 2): строки собираются назад от текущей только пока
    /// предикатам нужен контекст выше; клон выхода целиком и сплит
    /// всех строк на кандидата не выполняются. Диапазоны окна
    /// сохраняются в `win_ranges` параллельно возвращённым строкам.
    fn window_lines(&mut self) -> Vec<String> {
        let mut rev: Vec<((usize, usize), String)> = Vec::new();
        let mut end = self.line_start;
        while let Some((s, e)) = self.prev_line_range(end) {
            let line = self.clean_range((s, e));
            let more = self.line_needs_more_context((s, e), &line);
            rev.push(((s, e), line));
            if s == 0 || !more {
                break;
            }
            end = s;
        }
        rev.reverse();
        self.win_ranges = rev.iter().map(|(range, _)| *range).collect();
        rev.into_iter().map(|(_, line)| line).collect()
    }

    /// Строка диапазона оканчивается дословным спаном определения:
    /// конец последнего спана внутри строки, дальше — только пробелы.
    fn range_ends_with_refdef(&self, range: (usize, usize)) -> bool {
        let Some(end) = self.last_refdef_end else {
            return false;
        };
        end >= range.0
            && end <= range.1
            && self.out[end..range.1]
                .bytes()
                .all(|b| matches!(b, b' ' | b'\t' | b'\r'))
    }

    fn refdef_block_start(
        &self,
        lines: &[String],
        cur_info: &LineInfo<'_>,
        footnote: bool,
        prev_refdef: bool,
    ) -> bool {
        if lines.is_empty() || footnote {
            return true;
        }
        let prev_idx = lines.len() - 1;
        if Self::line_is_empty(&lines[prev_idx])
            || prev_refdef
            || self.prev_closes_block(lines, prev_idx)
            || self.is_indented_code_chain(lines, prev_idx)
        {
            return true;
        }
        let prev_info = strip_line_info(&lines[prev_idx]);
        Self::opens_new_container(cur_info, &prev_info)
    }

    /// Кандидат открывает новый контейнер относительно предыдущей
    /// строки (зеркало `scan_paragraph_interrupt_no_table`):
    /// вложенная цитата, новый пункт — пуля всегда, упорядоченный
    /// только с 1 в том же контейнере.
    fn opens_new_container(cur: &LineInfo<'_>, prev: &LineInfo<'_>) -> bool {
        if cur.quote_count > prev.quote_count {
            return true;
        }
        match cur.list_marker {
            Some(ListMarker::Bullet) | Some(ListMarker::Ordered(1)) => true,
            Some(ListMarker::Ordered(_)) => {
                cur.quote_count != prev.quote_count || prev.list_marker.is_some()
            }
            None => false,
        }
    }

    /// Предыдущая завершённая строка закрывает блок (#2774): ATX
    /// (1–6 `#` + пробел/таб/конец), fence, тематический разрыв,
    /// setext-подчёркивание в контексте, маркерные строки безусловно.
    fn prev_closes_block(&self, lines: &[String], idx: usize) -> bool {
        if Self::is_bare_marker_line(&lines[idx]) {
            return true;
        }
        let info = strip_line_info(&lines[idx]);
        if info.indent > 3 {
            return false;
        }
        let rest = info.rest;
        if rest.chars().all(|c| matches!(c, ' ' | '\t')) {
            return false;
        }
        if is_atx_heading(rest) || is_fence_delimiter(rest) || is_thematic_break(rest) {
            return true;
        }
        let first = rest.chars().next().unwrap_or(' ');
        if (first == '=' || first == '-')
            && rest.chars().all(|c| c == first || c == ' ' || c == '\t')
        {
            if first == '=' && rest.trim_end_matches([' ', '\t']).contains([' ', '\t']) {
                return false;
            }
            return self.setext_context(lines, idx);
        }
        false
    }

    /// Setext-контекст строки-подчёркивания `idx`: строка перед ней —
    /// текст открытого абзаца в тех же контейнерах (цитата — тот же
    /// префикс `>`; пункт — колонка содержимого; новый маркер списка
    /// подчёркиванием не является), не пустая, не определение, не
    /// строка таблицы, не закрывающий блок и не indented-код.
    fn setext_context(&self, lines: &[String], idx: usize) -> bool {
        if idx == 0 {
            return false;
        }
        let prev_idx = idx - 1;
        if Self::line_is_empty(&lines[prev_idx]) {
            return false;
        }
        let info2 = strip_line_info(&lines[prev_idx]);
        let info_u = strip_line_info(&lines[idx]);
        if info_u.list_marker.is_some() || info_u.quote_count != info2.quote_count {
            return false;
        }
        if info2.list_marker.is_some() && info_u.content_col < info2.content_col {
            return false;
        }
        if Self::footnote_def_info(&lines[prev_idx]).is_some()
            || self.range_ends_with_refdef(self.win_ranges[prev_idx])
            || self.is_table_context(lines, prev_idx)
            || self.is_indented_code_chain(lines, prev_idx)
            || self.prev_closes_block(lines, prev_idx)
        {
            return false;
        }
        true
    }

    fn is_table_context(&self, lines: &[String], idx: usize) -> bool {
        let mut j = idx;
        loop {
            if self.range_ends_with_refdef(self.win_ranges[j]) {
                return false;
            }
            let info = strip_line_info(&lines[j]);
            if Self::is_table_delimiter(info.rest) {
                return true;
            }
            if !info.rest.contains('|') || j == 0 {
                return false;
            }
            j -= 1;
        }
    }

    /// Голый маркер списка (1–2 маркера, больше ничего) с отступом
    /// менее четырёх колонок от колонки содержимого внешних цитат.
    fn is_bare_marker_line(line: &str) -> bool {
        let mut rest = line;
        let final_indent;
        loop {
            let (indent_cols, indent_bytes) = measure_indent(rest, 0);
            if indent_cols > 3 {
                return false;
            }
            let after = &rest[indent_bytes..];
            match after.strip_prefix('>') {
                Some(stripped) => {
                    rest = stripped.strip_prefix(' ').unwrap_or(stripped);
                }
                None => {
                    final_indent = indent_cols;
                    rest = after;
                    break;
                }
            }
        }
        if final_indent >= 4 {
            return false;
        }
        let tokens: Vec<&str> = rest.split_ascii_whitespace().collect();
        !tokens.is_empty() && tokens.len() <= 2 && tokens.iter().all(|t| is_marker_token(t))
    }

    fn line_is_empty(line: &str) -> bool {
        strip_line_info(line)
            .rest
            .chars()
            .all(|c| matches!(c, ' ' | '\t' | '\x0b' | '\x0c'))
    }

    /// Строка `[^label]:` после контейнеров (отступ не более 3):
    /// метка — существующий `scan_footnote_span`; возвращает пустоту хвоста.
    fn footnote_def_info<'b>(line: &'b str) -> Option<(bool, LineInfo<'b>)> {
        let info = strip_line_info(line);
        if info.indent > 3 || !info.rest.starts_with("[^") {
            return None;
        }
        let span = Self::scan_footnote_span(info.rest[1..].chars())?;
        let after = info.rest[span.len()..].strip_prefix(':')?;
        let tail_empty = after.chars().all(|c| matches!(c, ' ' | '\t'));
        Some((tail_empty, info))
    }

    /// Кандидат внутри открытой сноски, начинающий её блок: последняя
    /// строка-определение сноски не закрыта dedent-блоком, кандидат в
    /// колонках 0–7 от содержимого внешних контейнеров, а предыдущая
    /// строка пуста или это сама строка сноски с пустым хвостом.
    fn footnote_block_start(lines: &[String], cur_info: &LineInfo<'_>) -> bool {
        if cur_info.indent > 7 || lines.is_empty() {
            return false;
        }
        let mut found: Option<(usize, bool, LineInfo<'_>)> = None;
        for (i, line) in lines.iter().enumerate() {
            if let Some((tail_empty, info)) = Self::footnote_def_info(line) {
                found = Some((i, tail_empty, info));
            }
        }
        let Some((f_idx, tail_empty, finfo)) = found else {
            return false;
        };
        if cur_info.quote_count != finfo.quote_count {
            return false;
        }
        for line in &lines[f_idx + 1..] {
            if Self::line_is_empty(line) {
                continue;
            }
            let info = strip_line_info(line);
            if info.quote_count != finfo.quote_count || info.indent < 4 {
                return false;
            }
        }
        let prev_idx = lines.len() - 1;
        prev_idx == f_idx && tail_empty || Self::line_is_empty(&lines[prev_idx])
    }

    fn is_code_line(line: &str) -> bool {
        let info = strip_line_info(line);
        info.indent >= 4
            && !info
                .rest
                .chars()
                .all(|c| matches!(c, ' ' | '\t' | '\x0b' | '\x0c'))
    }

    /// Предыдущая строка принадлежит цепочке indented-кода: каждая
    /// строка цепочки — отступ не менее 4 от колонки содержимого;
    /// первая начинается после пустой строки, начала входа, строки,
    /// закрывающей блок, определения или границы контейнера.
    fn is_indented_code_chain(&self, lines: &[String], end_idx: usize) -> bool {
        if end_idx >= lines.len() {
            return false;
        }
        let mut start: Option<usize> = None;
        let mut i = end_idx;
        loop {
            if !Self::is_code_line(&lines[i]) {
                break;
            }
            start = Some(i);
            if i == 0 {
                break;
            }
            i -= 1;
        }
        let Some(first) = start else {
            return false;
        };
        if first == 0 || Self::line_is_empty(&lines[first - 1]) {
            return true;
        }
        let before = first - 1;
        if self.range_ends_with_refdef(self.win_ranges[before])
            || self.prev_closes_block(lines, before)
            || matches!(Self::footnote_def_info(&lines[before]), Some((true, _)))
        {
            return true;
        }
        let start_info = strip_line_info(&lines[first]);
        let before_info = strip_line_info(&lines[before]);
        if start_info.quote_count > before_info.quote_count {
            return true;
        }
        match start_info.list_marker {
            Some(ListMarker::Bullet) | Some(ListMarker::Ordered(1)) => true,
            Some(ListMarker::Ordered(_)) => start_info.quote_count != before_info.quote_count,
            None => false,
        }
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
        if ch == '\n' {
            self.line_start = self.out.len();
        }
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
        let mark = self.out.len();
        emit_link(&mut self.out, &ahead);
        self.refresh_line_start(mark);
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
        let mark = self.out.len();
        emit_link(&mut self.out, &href);
        self.out.push_str(&full[trimmed.len()..]);
        self.refresh_line_start(mark);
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
        let mark = self.out.len();
        self.out.push('[');
        self.out
            .push_str(&soft_breaks(&percent_decode_display(&ahead)));
        self.refresh_line_start(mark);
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
        let mark = self.out.len();
        push_link(&mut self.out, &visible, &href);
        self.out.push_str(&full[trimmed.len()..]);
        self.refresh_line_start(mark);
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
        if ch == '\n' {
            self.line_start = self.out.len();
        }
    }

    /// Пересчёт начала строки по только что напечатанному сегменту
    /// `out[from..]` (видимый текст ссылок может содержать `\n` из
    /// percent-декода); поиск ограничен сегментом, не всем выходом.
    fn refresh_line_start(&mut self, from: usize) {
        if let Some(pos) = self.out[from..].rfind('\n') {
            self.line_start = from + pos + 1;
        }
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

/// Маркер пункта списка на строке (зеркало `scan_listitem`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ListMarker {
    Bullet,
    Ordered(usize),
}

/// Информация строки после снятия сегментов контейнеров: цитатные
/// сегменты повторяются построчно, маркер списка потребляется с одним
/// пробельным разделителем, остаток пробелов входит в `indent` —
/// отступ содержимого от колонки последнего контейнера (таб — до
/// следующей табуляции кратной четырём). Сегмент распознаётся только
/// при отступе до него не более 3 колонок.
struct LineInfo<'a> {
    rest: &'a str,
    indent: usize,
    quote_count: usize,
    list_marker: Option<ListMarker>,
    segments_col: usize,
    content_col: usize,
}

/// Контекст метки для зеркала обработчиков строк продолжения:
/// число цитатных сегментов строки старта и колонка содержимого
/// пункта списка, если строка старта — пункт.
struct LabelCtx {
    quote_count: usize,
    list_col: Option<usize>,
}

fn ctx_from_info(info: &LineInfo<'_>) -> LabelCtx {
    LabelCtx {
        quote_count: info.quote_count,
        list_col: info.list_marker.map(|_| info.segments_col),
    }
}

fn measure_indent(s: &str, start_col: usize) -> (usize, usize) {
    let mut col = start_col;
    let mut bytes = 0;
    for ch in s.chars() {
        match ch {
            ' ' => {
                col += 1;
                bytes += 1;
            }
            '\t' => {
                col = (col / 4 + 1) * 4;
                bytes += 1;
            }
            _ => break,
        }
    }
    (col - start_col, bytes)
}

fn parse_list_marker(s: &str) -> Option<(usize, ListMarker)> {
    let bytes = s.as_bytes();
    let after_ok = |after: &str| after.is_empty() || after.starts_with([' ', '\t', '\n', '\r']);
    match bytes.first()? {
        b'-' | b'*' | b'+' => after_ok(&s[1..]).then_some((1, ListMarker::Bullet)),
        b'0'..=b'9' => {
            let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
            if digits > 9 {
                return None;
            }
            match bytes.get(digits) {
                Some(b'.') | Some(b')') if after_ok(&s[digits + 1..]) => {
                    let index = s[..digits].trim().parse().ok()?;
                    Some((digits + 1, ListMarker::Ordered(index)))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn is_marker_token(token: &str) -> bool {
    matches!(token, "-" | "*" | "+")
        || parse_list_marker(token).is_some_and(|(len, _)| len == token.len())
}

fn strip_line_info(s: &str) -> LineInfo<'_> {
    let mut pos = 0usize;
    let mut col = 0usize;
    let mut quote_count = 0usize;
    let mut list_marker: Option<ListMarker> = None;
    let mut segments_col = 0usize;
    loop {
        let (indent_cols, indent_bytes) = measure_indent(&s[pos..], col);
        let after = pos + indent_bytes;
        if indent_cols > 3 {
            return LineInfo {
                rest: &s[after..],
                indent: indent_cols,
                quote_count,
                list_marker,
                segments_col,
                content_col: col + indent_cols,
            };
        }
        if s[after..].starts_with('>') {
            quote_count += 1;
            col += indent_cols + 1;
            pos = after + 1;
            if s[pos..].starts_with(' ') {
                pos += 1;
                col += 1;
            }
            segments_col = col;
            continue;
        }
        if s[after..].starts_with(':') {
            col += indent_cols + 1;
            pos = after + 1;
            segments_col = col;
            continue;
        }
        if let Some((marker_len, marker)) = parse_list_marker(&s[after..]) {
            if list_marker.is_none() {
                list_marker = Some(marker);
            }
            col += indent_cols + marker_len;
            pos = after + marker_len;
            if pos < s.len() {
                let sep = s[pos..].chars().next().unwrap_or(' ');
                if sep == ' ' {
                    pos += 1;
                    col += 1;
                } else if sep == '\t' {
                    pos += 1;
                    col = (col / 4 + 1) * 4;
                }
            }
            segments_col = col;
            continue;
        }
        return LineInfo {
            rest: &s[after..],
            indent: indent_cols,
            quote_count,
            list_marker,
            segments_col,
            content_col: col + indent_cols,
        };
    }
}

/// Снятие только ожидаемых контейнеров строки продолжения: цитаты —
/// числом контекста старта, пункт — выравниванием по его колонке.
/// Возвращает потреблённые байты, отступ содержимого после них и
/// флаг «контейнеры целиком совпали».
fn strip_expected_containers(line: &str, ctx: &LabelCtx) -> (usize, usize, bool) {
    let mut pos = 0usize;
    let mut col = 0usize;
    let mut matched_quotes = 0usize;
    for _ in 0..ctx.quote_count {
        let (indent_cols, indent_bytes) = measure_indent(&line[pos..], col);
        if indent_cols > 3 {
            break;
        }
        let after = pos + indent_bytes;
        if !line[after..].starts_with('>') {
            break;
        }
        pos = after + 1;
        col += indent_cols + 1;
        if line[pos..].starts_with(' ') {
            pos += 1;
            col += 1;
        }
        matched_quotes += 1;
    }
    let quotes_ok = matched_quotes == ctx.quote_count;
    if quotes_ok {
        if let Some(needed_total) = ctx.list_col {
            let need = needed_total.saturating_sub(col);
            let (indent_cols, indent_bytes) = measure_indent(&line[pos..], col);
            if indent_cols >= need {
                return (pos + indent_bytes, indent_cols - need, true);
            }
            return (pos + indent_bytes, indent_cols, false);
        }
    }
    let (indent_cols, indent_bytes) = measure_indent(&line[pos..], col);
    (pos + indent_bytes, indent_cols, quotes_ok)
}

fn is_ascii_punct(c: char) -> bool {
    matches!(
        c,
        '!' | '"'
            | '#'
            | '$'
            | '%'
            | '&'
            | '\''
            | '('
            | ')'
            | '*'
            | '+'
            | ','
            | '-'
            | '.'
            | '/'
            | ':'
            | ';'
            | '<'
            | '='
            | '>'
            | '?'
            | '@'
            | '['
            | '\\'
            | ']'
            | '^'
            | '_'
            | '`'
            | '{'
            | '|'
            | '}'
            | '~'
    )
}

fn is_ascii_punct_byte(b: u8) -> bool {
    b.is_ascii_punctuation()
}

/// Зеркало `scan_eol`: длина перевода строки в срезе (пустой срез —
/// `Some(0)`, как у парсера).
fn scan_eol_bytes(bytes: &[u8]) -> Option<usize> {
    match bytes {
        [] => Some(0),
        [b'\n', ..] => Some(1),
        [b'\r', b'\n', ..] => Some(2),
        [b'\r', ..] => Some(1),
        _ => None,
    }
}

fn first_line_end(s: &str, start: usize) -> usize {
    s[start..].find(['\n', '\r']).map_or(s.len(), |p| start + p)
}

/// Зеркало `scan_blank_line`: пробелы без перевода строки, затем
/// перевод строки или конец входа.
fn scan_blank_line_at(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | 0x0b | 0x0c) {
        i += 1;
    }
    scan_eol_bytes(&bytes[i..]).is_some()
}

fn is_setext_underline(s: &str) -> bool {
    let bytes = s.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    if first != b'=' && first != b'-' {
        return false;
    }
    let mut i = 1;
    while i < bytes.len() && bytes[i] == first {
        i += 1;
    }
    scan_blank_line_at(&s[i..])
}

fn is_atx_heading(rest: &str) -> bool {
    let bytes = rest.as_bytes();
    let level = bytes.iter().take_while(|&&b| b == b'#').count();
    (1..=6).contains(&level)
        && (level == bytes.len()
            || matches!(bytes[level], b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c))
}

fn is_fence_delimiter(rest: &str) -> bool {
    let bytes = rest.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    if first != b'`' && first != b'~' {
        return false;
    }
    let run = bytes.iter().take_while(|&&b| b == first).count();
    if run < 3 {
        return false;
    }
    first == b'~' || !rest[run..first_line_end(rest, run)].contains('`')
}

fn is_thematic_break(rest: &str) -> bool {
    let bytes = rest.as_bytes();
    let Some(&marker) = bytes.first() else {
        return false;
    };
    if !matches!(marker, b'-' | b'_' | b'*') {
        return false;
    }
    let line = &rest[..first_line_end(rest, 0)];
    let count = line.bytes().filter(|&b| b == marker).count();
    count >= 3 && line.bytes().all(|b| b == marker || b == b' ' || b == b'\t')
}

const HTML_BLOCK_TAGS: [&str; 62] = [
    "address",
    "article",
    "aside",
    "base",
    "basefont",
    "blockquote",
    "body",
    "caption",
    "center",
    "col",
    "colgroup",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hr",
    "html",
    "iframe",
    "legend",
    "li",
    "link",
    "main",
    "menu",
    "menuitem",
    "nav",
    "noframes",
    "ol",
    "optgroup",
    "option",
    "p",
    "param",
    "search",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "track",
    "ul",
];

fn listitem_interrupt(suffix: &str, current_container: bool) -> bool {
    let Some((marker_len, marker)) = parse_list_marker(suffix) else {
        return false;
    };
    if !current_container {
        return true;
    }
    if scan_blank_line_at(&suffix[marker_len..]) {
        return false;
    }
    matches!(marker, ListMarker::Bullet | ListMarker::Ordered(1))
}

/// Зеркало `scan_paragraph_interrupt_no_table` (pulldown-cmark 0.13.6)
/// для строки продолжения: пустая строка, тематический разрыв, ATX,
/// fence, цитата, пункт списка, HTML-блок, определение списка,
/// определение сноски.
fn is_paragraph_interrupt(suffix: &str, current_container: bool) -> bool {
    if scan_eol_bytes(suffix.as_bytes()).is_some()
        || is_thematic_break(suffix)
        || is_atx_heading(suffix)
        || is_fence_delimiter(suffix)
        || suffix.starts_with('>')
        || listitem_interrupt(suffix, current_container)
    {
        return true;
    }
    if let Some(data) = suffix.strip_prefix('<') {
        let lower = data.to_ascii_lowercase();
        for tag in ["pre", "style", "script", "textarea"] {
            if let Some(rest) = lower.strip_prefix(tag) {
                let at_end = rest.is_empty()
                    || matches!(rest.as_bytes()[0], b' ' | b'\t' | b'\n' | b'\r' | b'>');
                if at_end {
                    return true;
                }
            }
        }
        if data.starts_with("!--")
            || data.starts_with('?')
            || data.starts_with("![CDATA[")
            || data.starts_with('!') && data[1..].starts_with(|c: char| c.is_ascii_alphabetic())
        {
            return true;
        }
        let tag_and_rest = data.strip_prefix('/').unwrap_or(data);
        let name_len = tag_and_rest
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric())
            .count();
        let name = &tag_and_rest[..name_len];
        let rest = &tag_and_rest[name_len..];
        if HTML_BLOCK_TAGS.iter().any(|t| t.eq_ignore_ascii_case(name))
            && (rest.is_empty()
                || matches!(rest.as_bytes()[0], b' ' | b'\t' | b'\r' | b'\n' | b'>')
                || rest.starts_with("/>"))
        {
            return true;
        }
    }
    if current_container && suffix.starts_with(':') {
        return true;
    }
    if let Some(rest) = suffix.strip_prefix("[^") {
        let dummy = LabelCtx {
            quote_count: 0,
            list_col: None,
        };
        if let Some(len) = scan_label_rest(rest, &dummy, false) {
            if rest.as_bytes().get(len) == Some(&b':') {
                return true;
            }
        }
    }
    false
}

/// Зеркало `scan_link_label_rest` (pulldown-cmark 0.13.6): метка после
/// `[` до первого неэкранированного `]`; счётчик `codepoints` —
/// ASCII-байт буквы 0, не-ASCII байт 1, escape 2, пробельный прогон
/// 1 при длине 1, иначе длина прогона в байтах; проверка `>= 1000`
/// перед каждой итерацией. Строки продолжения — ветка `scan_space(4)`
/// обработчика `parse_refdef_label` (см. шаг 1 контракта #2774).
fn scan_label_rest(s: &str, ctx: &LabelCtx, allow_linebreaks: bool) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut ix = 0usize;
    let mut only_white_space = true;
    let mut codepoints = 0usize;
    while ix < s.len() {
        if codepoints >= 1000 {
            return None;
        }
        let ch = s[ix..].chars().next()?;
        match ch {
            '[' => return None,
            ']' => return (!only_white_space).then_some(ix + 1),
            '\\' => {
                only_white_space = false;
                let next = s[ix + 1..].chars().next();
                if let Some(next_ch) = next.filter(|c| is_ascii_punct(*c)) {
                    ix += 1 + next_ch.len_utf8();
                    codepoints += 2;
                } else {
                    ix += 1;
                }
            }
            ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c' => {
                let run_start = ix;
                let mut units = 0usize;
                let mut linebreaks = 0usize;
                while ix < bytes.len() {
                    if let Some(eol_len) = scan_eol_bytes(&bytes[ix..]).filter(|n| *n > 0) {
                        linebreaks += 1;
                        if linebreaks > 1 || !allow_linebreaks {
                            return None;
                        }
                        ix += eol_len;
                        let line_end = first_line_end(s, ix);
                        let (consumed, indent_cols, current) =
                            strip_expected_containers(&s[ix..line_end], ctx);
                        if indent_cols < 4 {
                            let suffix = &s[ix + consumed..];
                            if is_paragraph_interrupt(suffix, current)
                                || (current && is_setext_underline(suffix))
                            {
                                return None;
                            }
                        }
                        ix += consumed;
                        units += 2;
                    } else if matches!(bytes[ix], b' ' | b'\t' | 0x0b | 0x0c) {
                        units += if bytes[ix] == b' ' { 1 } else { 2 };
                        ix += 1;
                    } else {
                        break;
                    }
                }
                if units > 1 {
                    codepoints += ix - run_start;
                } else {
                    codepoints += 1;
                }
            }
            _ => {
                only_white_space = false;
                ix += ch.len_utf8();
                if !ch.is_ascii() {
                    codepoints += ch.len_utf8();
                }
            }
        }
    }
    None
}

/// Зеркало `scan_link_dest` (pulldown-cmark 0.13.6, вложенность скобок
/// до 32): форма `<…>` без переводов строк и `<` внутри либо голая
/// до пробела/контрольной с балансом скобок. Возвращает байты.
fn scan_dest(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    if start < bytes.len() && bytes[start] == b'<' {
        let mut i = start + 1;
        while i < bytes.len() {
            match bytes[i] {
                b'\n' | b'\r' | b'<' => return None,
                b'>' => return Some(i + 1 - start),
                b'\\' if i + 1 < bytes.len() && is_ascii_punct_byte(bytes[i + 1]) => {
                    i += 2;
                }
                _ => i += 1,
            }
        }
        return None;
    }
    let mut nest = 0usize;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            0x00..=0x20 => break,
            b'(' => {
                if nest > 32 {
                    return None;
                }
                nest += 1;
                i += 1;
            }
            b')' => {
                if nest == 0 {
                    break;
                }
                nest -= 1;
                i += 1;
            }
            b'\\' if i + 1 < bytes.len() && is_ascii_punct_byte(bytes[i + 1]) => {
                i += 2;
            }
            _ => i += 1,
        }
    }
    (nest == 0).then_some(i - start)
}

/// Зеркало `scan_refdef_space`: пробелы/табы и не более одного
/// перевода строки; после перевода — ожидаемые контейнеры и проверка
/// прерывания только при отступе менее 4.
fn scan_refdef_space(s: &str, start: usize, ctx: &LabelCtx) -> Option<(usize, usize)> {
    let bytes = s.as_bytes();
    let mut i = start;
    let mut newlines = 0usize;
    loop {
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | 0x0b | 0x0c) {
            i += 1;
        }
        match scan_eol_bytes(&bytes[i..]) {
            Some(eol_len) => {
                i += eol_len;
                newlines += 1;
                if newlines > 1 {
                    return None;
                }
            }
            None => break,
        }
        let line_end = first_line_end(s, i);
        let (consumed, indent_cols, current) = strip_expected_containers(&s[i..line_end], ctx);
        if indent_cols < 4 {
            let suffix = &s[i + consumed..];
            if is_paragraph_interrupt(suffix, current) || is_setext_underline(suffix) {
                return None;
            }
        }
        i += consumed;
    }
    Some((i, newlines))
}

/// Зеркало `scan_refdef_title`: одна из форм `"…"`, `'…'`, `(…)`;
/// многострочность без пустой строки, на continuation-строках —
/// те же контейнеры и семантика `scan_space(4)`.
fn scan_refdef_title(s: &str, start: usize, ctx: &LabelCtx) -> Option<usize> {
    let bytes = s.as_bytes();
    let closing = match bytes.get(start)? {
        b'\'' => b'\'',
        b'"' => b'"',
        b'(' => b')',
        _ => return None,
    };
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'(' if closing == b')' => return None,
            b'\n' | b'\r' => {
                i += scan_eol_bytes(&bytes[i..]).unwrap_or(1);
                let line_end = first_line_end(s, i);
                let (consumed, indent_cols, current) =
                    strip_expected_containers(&s[i..line_end], ctx);
                if indent_cols < 4 {
                    let suffix = &s[i + consumed..];
                    if is_paragraph_interrupt(suffix, current) || is_setext_underline(suffix) {
                        return None;
                    }
                }
                i += consumed;
                if scan_blank_line_at(&s[i..]) {
                    return None;
                }
            }
            b'\\' => {
                i += 1;
                if i < bytes.len() && bytes[i] != b'\r' && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            c if c == closing => return Some(i + 1 - start),
            _ => i += 1,
        }
    }
    None
}

/// Итог статус-скана формы: `Stable` — решение по имеющемуся буферу
/// не изменится от продолжения входа; `NeedMore` — решение зависит
/// от конца буфера (усечение), нужно дособирать.
enum FormStatus {
    Stable(Option<usize>),
    NeedMore,
}

enum SpaceStatus {
    Ok(usize, usize),
    FailStable,
    NeedMore,
}

enum BlankStatus {
    TrueStable,
    TrueAmbiguous,
    False,
}

/// Статусная версия `scan_blank_line`: истинность по переводу строки
/// внутри буфера стабильна, по концу буфера — нет (кроме настоящего EOF).
fn scan_blank_status(s: &str, eof: bool) -> BlankStatus {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | 0x0b | 0x0c) {
        i += 1;
    }
    match scan_eol_bytes(&bytes[i..]) {
        Some(len) if len > 0 => BlankStatus::TrueStable,
        Some(_) => {
            if eof {
                BlankStatus::TrueStable
            } else {
                BlankStatus::TrueAmbiguous
            }
        }
        None => BlankStatus::False,
    }
}

/// Статусная версия `scan_refdef_space`: отказ прерывания стабилен,
/// только если строка-триггер собрана целиком; конец буфера в
/// пробелах/префиксе — `NeedMore`.
fn scan_refdef_space_status(s: &str, start: usize, ctx: &LabelCtx, eof: bool) -> SpaceStatus {
    let bytes = s.as_bytes();
    let mut i = start;
    let mut newlines = 0usize;
    loop {
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | 0x0b | 0x0c) {
            i += 1;
        }
        if i >= bytes.len() {
            return if eof {
                SpaceStatus::FailStable
            } else {
                SpaceStatus::NeedMore
            };
        }
        let Some(eol_len) = scan_eol_bytes(&bytes[i..]).filter(|n| *n > 0) else {
            break;
        };
        i += eol_len;
        newlines += 1;
        if newlines > 1 {
            return SpaceStatus::FailStable;
        }
        let line_end = first_line_end(s, i);
        let line_complete = line_end < bytes.len();
        let (consumed, indent_cols, current) = strip_expected_containers(&s[i..line_end], ctx);
        if indent_cols < 4 {
            let suffix = &s[i + consumed..];
            if is_paragraph_interrupt(suffix, current) || is_setext_underline(suffix) {
                return if eof || line_complete {
                    SpaceStatus::FailStable
                } else {
                    SpaceStatus::NeedMore
                };
            }
        }
        i += consumed;
    }
    SpaceStatus::Ok(i, newlines)
}

/// Статусная версия `scan_dest`: стабильна при видимом терминаторе
/// назначения в буфере; конец буфера посреди назначения — `NeedMore`.
fn scan_dest_status(s: &str, start: usize, eof: bool) -> FormStatus {
    let bytes = s.as_bytes();
    if start < bytes.len() && bytes[start] == b'<' {
        let mut i = start + 1;
        while i < bytes.len() {
            match bytes[i] {
                b'\n' | b'\r' | b'<' => return FormStatus::Stable(None),
                b'>' => return FormStatus::Stable(Some(i + 1 - start)),
                b'\\' if i + 1 < bytes.len() && is_ascii_punct_byte(bytes[i + 1]) => {
                    i += 2;
                }
                _ => i += 1,
            }
        }
        return if eof {
            FormStatus::Stable(None)
        } else {
            FormStatus::NeedMore
        };
    }
    let mut nest = 0usize;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            0x00..=0x20 => {
                return FormStatus::Stable(if nest == 0 { Some(i - start) } else { None });
            }
            b'(' => {
                if nest > 32 {
                    return FormStatus::Stable(None);
                }
                nest += 1;
                i += 1;
            }
            b')' => {
                if nest == 0 {
                    return FormStatus::Stable(Some(i - start));
                }
                nest -= 1;
                i += 1;
            }
            b'\\' if i + 1 < bytes.len() && is_ascii_punct_byte(bytes[i + 1]) => {
                i += 2;
            }
            _ => i += 1,
        }
    }
    if eof {
        FormStatus::Stable(if nest == 0 { Some(i - start) } else { None })
    } else {
        FormStatus::NeedMore
    }
}

/// Статусная версия `scan_refdef_title`.
fn scan_refdef_title_status(s: &str, start: usize, ctx: &LabelCtx, eof: bool) -> FormStatus {
    let bytes = s.as_bytes();
    let Some(&first) = bytes.get(start) else {
        return if eof {
            FormStatus::Stable(None)
        } else {
            FormStatus::NeedMore
        };
    };
    let closing = match first {
        b'\'' => b'\'',
        b'"' => b'"',
        b'(' => b')',
        _ => return FormStatus::Stable(None),
    };
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'(' if closing == b')' => return FormStatus::Stable(None),
            b'\n' | b'\r' => {
                i += scan_eol_bytes(&bytes[i..]).unwrap_or(1);
                let line_end = first_line_end(s, i);
                let line_complete = line_end < bytes.len();
                let (consumed, indent_cols, current) =
                    strip_expected_containers(&s[i..line_end], ctx);
                if indent_cols < 4 {
                    let suffix = &s[i + consumed..];
                    if is_paragraph_interrupt(suffix, current) || is_setext_underline(suffix) {
                        return if eof || line_complete {
                            FormStatus::Stable(None)
                        } else {
                            FormStatus::NeedMore
                        };
                    }
                }
                i += consumed;
                match scan_blank_status(&s[i..], eof) {
                    BlankStatus::TrueStable => return FormStatus::Stable(None),
                    BlankStatus::TrueAmbiguous => return FormStatus::NeedMore,
                    BlankStatus::False => {}
                }
            }
            b'\\' => {
                i += 1;
                if i < bytes.len() && bytes[i] != b'\r' && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            c if c == closing => return FormStatus::Stable(Some(i + 1 - start)),
            _ => i += 1,
        }
    }
    if eof {
        FormStatus::Stable(None)
    } else {
        FormStatus::NeedMore
    }
}

/// Статусная версия пост-меточной части `scan_refdef` (метка уже
/// валидна, `after_colon` — позиция после `:`): решение стабильно,
/// только если ни один подсканер не упёрся в конец буфера.
fn scan_form_status(s: &str, after_colon: usize, ctx: &LabelCtx, eof: bool) -> FormStatus {
    let (p1, _nl1) = match scan_refdef_space_status(s, after_colon, ctx, eof) {
        SpaceStatus::Ok(p, nl) => (p, nl),
        SpaceStatus::FailStable => return FormStatus::Stable(None),
        SpaceStatus::NeedMore => return FormStatus::NeedMore,
    };
    let dest_len = match scan_dest_status(s, p1, eof) {
        FormStatus::Stable(Some(len)) => len,
        FormStatus::Stable(None) => return FormStatus::Stable(None),
        FormStatus::NeedMore => return FormStatus::NeedMore,
    };
    if dest_len == 0 {
        return FormStatus::Stable(None);
    }
    let backup = p1 + dest_len;
    let (p2, nl2) = match scan_refdef_space_status(s, backup, ctx, eof) {
        SpaceStatus::Ok(p, nl) => (p, nl),
        SpaceStatus::FailStable => return FormStatus::Stable(Some(backup)),
        SpaceStatus::NeedMore => return FormStatus::NeedMore,
    };
    if p2 == backup && nl2 == 0 {
        return FormStatus::Stable(None);
    }
    if nl2 > 1 {
        return FormStatus::Stable(Some(backup));
    }
    match scan_refdef_title_status(s, p2, ctx, eof) {
        FormStatus::NeedMore => FormStatus::NeedMore,
        FormStatus::Stable(None) => FormStatus::Stable(if nl2 > 0 { Some(backup) } else { None }),
        FormStatus::Stable(Some(title_len)) => {
            let end = p2 + title_len;
            match scan_blank_status(&s[end..], eof) {
                BlankStatus::TrueStable => FormStatus::Stable(Some(end)),
                BlankStatus::TrueAmbiguous => {
                    if eof {
                        FormStatus::Stable(Some(end))
                    } else {
                        FormStatus::NeedMore
                    }
                }
                BlankStatus::False => FormStatus::Stable(if nl2 > 0 { Some(backup) } else { None }),
            }
        }
    }
}

/// Зеркало `scan_refdef` + выбор метки `parse_refdef_total`
/// (pulldown-cmark 0.13.6): форма `[label]: dest ["title"]` от `[`;
/// возвращает байты спана без хвостовых пробелов. Валидность края —
/// по `scan_refdef`: нет заголовка и мусор на той же строке после
/// назначения — не определение; заголовок невалиден или хвост после
/// него грязен при переводе строки между назначением и заголовком —
/// спан заканчивается на назначении.
fn scan_refdef_form(s: &str, ctx: &LabelCtx) -> Option<usize> {
    if !s.starts_with('[') {
        return None;
    }
    let label_end = scan_label_rest(&s[1..], ctx, true)?;
    let mut pos = 1 + label_end;
    if s.as_bytes().get(pos) != Some(&b':') {
        return None;
    }
    pos += 1;
    pos = scan_refdef_space(s, pos, ctx)?.0;
    let dest_len = scan_dest(s, pos)?;
    if dest_len == 0 {
        return None;
    }
    pos += dest_len;
    let backup = pos;
    let (after_space, newlines) = match scan_refdef_space(s, pos, ctx) {
        Some(value) => value,
        None => return Some(backup),
    };
    if after_space == pos && newlines == 0 {
        return None;
    }
    if newlines > 1 {
        return Some(backup);
    }
    if let Some(title_len) = scan_refdef_title(s, after_space, ctx) {
        let end = after_space + title_len;
        if scan_blank_line_at(&s[end..]) {
            return Some(end);
        }
    }
    if newlines > 0 {
        Some(backup)
    } else {
        None
    }
}

/// Тот же мягкий разрыв для markdown-тел (#2397-overflow-2): адреса
/// ссылок (`](…)`) копируются дословно — ZWSP внутри href ломал бы
/// переход; синтаксические строки (разделители таблиц, тематические
/// разрывы, setext) и метки сносок `[^…]` — тоже дословно (#2744):
/// ZWSP там ломает распознавание таблицы/сноски у парсера; весь
/// прочий текст (включая код) получает точки переноса как в
/// `soft_breaks`. Определения ссылок `[label]: dest` и метки
/// использования без `(` за ними — тоже дословно (#2774): иначе
/// bare-URL перезаписывает назначение, а ZWSP в метках использования
/// рассинхронизирует их с определением у парсера.
///
/// Bare-URL и автолинkeys (`<https://…>`) переписываются в явную
/// форму `](<url>)` с мягко разорванным видимым текстом
/// (#2397-overflow-4, скрин владельца): родной autolink commonmark
/// рисует первую строку ссылки уезжающей влево за панель, а явная
/// форма врапается внутри (доказано снапшотом board-card).
///
/// Постусловие (#3042): выход не содержит одиночных `\r` — на входе
/// они нормализуются в `\n`, пара `\r\n` сохраняется байт в байт.
/// Сканер узнаёт начало строки только по `\n`; без нормализации тело
/// с переводами CR обходит синтаксические строки (цитатный разделитель
/// таблицы уходил в парсер дословно и съедал абзац после цитаты).
pub fn soft_breaks_markdown(md: &str) -> String {
    SoftBreakScanner::new(&normalize_lone_cr(md)).run()
}

/// Одиночный `\r` становится `\n`, `\r\n` остаётся как есть. Тело без
/// `\r` и тело с одними парами `\r\n` не копируется.
fn normalize_lone_cr(md: &str) -> Cow<'_, str> {
    let mut search = 0;
    let lone = loop {
        let Some(i) = md[search..].find('\r') else {
            return Cow::Borrowed(md);
        };
        let i = search + i;
        if !md[i + 1..].starts_with('\n') {
            break i;
        }
        search = i + 2;
    };
    let mut out = String::with_capacity(md.len());
    let mut start = 0;
    let mut at = lone;
    while let Some(rel) = md[at..].find('\r') {
        let i = at + rel;
        if md[i + 1..].starts_with('\n') {
            at = i + 2;
            continue;
        }
        out.push_str(&md[start..i]);
        out.push('\n');
        start = i + 1;
        at = i + 1;
    }
    out.push_str(&md[start..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soft_breaks_markdown_edge_contract_outputs() {
        // Пины граней контракта #2453, не накрытых таблицей среза 0:
        // ожидания сняты с кода до распиловки (база ebac3fcd). a16z —
        // 16 символов и ZWSP: ритм soft_breaks для сегментов длиннее
        // капов, где литерал нечитаем.
        let a16z = format!("{}\u{200b}", "a".repeat(16));
        let cases: &[(&str, &str)] = &[
            // Пункт 6 (#2774): спан не следует за `(`, поэтому копируется
            // дословно шагом меток использования — ZWSP внутри скобок нет,
            // хвост после `]` идёт по симуляции `word` (ZWSP после 8-го `b`).
            (
                "aaaaa[https://example.com/abc]bbbbbbbbbbbbbbbbbbbb",
                "aaaaa[https://example.com/abc]bbbbbbbb\u{200b}bbbbbbbbbbbb",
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
    #[test]
    fn soft_breaks_markdown_spares_syntax_only_lines() {
        let cases: &[(&str, &str)] = &[
            // Красная группа: разделители таблиц во всех формах.
            ("|---|---|", "|---|---|"),
            ("|---|---|---|---|", "|---|---|---|---|"),
            ("|:---|---:|:-:|", "|:---|---:|:-:|"),
            ("----|----", "----|----"),
            ("  |---|---|", "  |---|---|"),
            (
                "1. | a | b |\n    |---|---|",
                "1. | a | b |\n    |---|---|",
            ),
            // Таблица из #2740: разделитель дословен, тело — вывод HEAD (ZWSP сохранены).
            (
                "| Компонент | Проблема |\n|---|---|\n| K8s control plane — сертификаты | Все сертификаты mn2 и mn3 (apiserver, admin.conf, etcd-*, controller-manager, scheduler, front-proxy) истекли 2026-12-11 11:26-11:29 UTC. У mn1 валидны до 2027-05-06. CA живы до 2034 — нужен kubeadm certs renew, а не перевыпуск CA |",
                "| Компонент | Проблема |\n|---|---|\n| K8s control plane — сертификаты | Все сертификаты mn2 и mn3 (apiserver, admin.conf, etcd-*, controller-\u{200b}manager, scheduler, front-proxy) истекли 2026-12-\u{200b}11 11:26-11:29 UTC. У mn1 валидны до 2027-05-\u{200b}06. CA живы до 2034 — нужен kubeadm certs renew, а не перевыпуск CA |",
            ),
            // Красная группа: однородные строки.
            ("---------", "---------"),
            ("____________________", "____________________"),
            ("****************", "****************"),
            ("================", "================"),
            ("--------\t--------", "--------\t--------"),
            ("> ----------", "> ----------"),
            // Липкие флаги абзацем выше не останавливают освобождение.
            ("`\n\n| a | b |\n|---|---|", "`\n\n| a | b |\n|---|---|"),
            (
                "текст [ ссылка\n\n| a | b |\n|---|---|",
                "текст [ ссылка\n\n| a | b |\n|---|---|",
            ),
            // Красная группа: метки сносок (определение и использование).
            (
                "[^оченьдлиннаяметка]: текст",
                "[^оченьдлиннаяметка]: текст",
            ),
            (
                "текст[^оченьдлиннаяметка]",
                "текст[^оченьдлиннаяметка]",
            ),
            (
                "[^оченьдлинноеслово тут]: текст",
                "[^оченьдлинноеслово тут]: текст",
            ),
            (
                "текст[^оченьдлинноеслово тут]",
                "текст[^оченьдлинноеслово тут]",
            ),
            (
                "[^оченьдлинноеслово\tтут]: текст",
                "[^оченьдлинноеслово\tтут]: текст",
            ),
            (
                "`\n\n[^оченьдлиннаяметка]: текст",
                "`\n\n[^оченьдлиннаяметка]: текст",
            ),
            // Маркер списка на той же строке: вся строка — класс 1, идёт дословно (принятый остаток).
            ("- |---|---|", "- |---|---|"),
            // Хвостовой пробел после закрывающего пайпа: парсер принимает.
            (
                "| a | b |\n|---|---| \n| c | d |",
                "| a | b |\n|---|---| \n| c | d |",
            ),
            (
                "| a | b |\r\n|---|---| \r\n| c | d |",
                "| a | b |\r\n|---|---| \r\n| c | d |",
            ),
            // Хвостовой незамкнутый столбец без дефиса: зеркало scan_table_head
            // (заголовок на три столбца — форма, которую парсер признаёт таблицей).
            ("| a | b | c |\n|---|---|:", "| a | b | c |\n|---|---|:"),
            // Тематический разрыв первой строкой пункта списка: маркер
            // снимается контейнером, содержимое — класс 2.
            ("- ________\nпосле", "- ________\nпосле"),
            ("* --------\nпосле", "* --------\nпосле"),
            ("+ ________\nпосле", "+ ________\nпосле"),
            ("1. --------\nпосле", "1. --------\nпосле"),
            // Маркер definition list `:` снимается контейнером; класс 1
            // таблицы при этом не страдает (`:---|---` — разделитель).
            ("текст\n:--------", "текст\n:--------"),
            ("> | H | W |\n> :--------", "> | H | W |\n> :--------"),
            ("текст\n:2. --------", "текст\n:2. --------"),
            ("| a | b |\n:---|---", "| a | b |\n:---|---"),
            // Guard-пины: вывод HEAD без изменений.
            ("| --- | --- |", "| --- | --- |"),
            ("|---|", "|---|"),
            ("---|---", "---|---"),
            ("============", "============"),
            (
                "| aaaaaaaaaaaaaaaaaaaaaaaa | b |",
                "| aaaaaaaaaaaaaaaa\u{200b}aaaaaaaa | b |",
            ),
            (
                "|---|---|---|\naaaaaaaaaaaaaaaaaaaa",
                "|---|---|---|\naaaaaaaaaaaaaaaa\u{200b}aaaa",
            ),
            ("[^метка]: текст", "[^метка]: текст"),
            (
                "см [^метка]https://example.com/x",
                "см [^метка]https:/\u{200b}/example.\u{200b}com/x",
            ),
            // Негативные контроли: освобождения нет, вывод HEAD неизменен.
            // Таблица в blockquote: рендер egui_commonmark 0.26 таблицу в
            // цитате ломает (хвост теряется/склеивается) — освобождение
            // отключено, поведение master (пины тестировщика в
            // tests/markdown_render.rs).
            ("> |---|---|", "> |---|---\u{200b}|"),
            ("> - |---|---|", "> - |---|---\u{200b}|"),
            // Spaced/незамкнутая/alignment-формы цитатного разделителя
            // (#2790): длинного токена нет, общий путь ZWSP не вставляет —
            // понижение в текст явно, позиция: перед последним пайпом
            // замкнутого, после последнего дефиса незамкнутого.
            ("> | --- | --- |", "> | --- | --- \u{200b}|"),
            ("> | --- | --- | ", "> | --- | --- \u{200b}| "),
            ("> | --- | ---", "> | --- | ---\u{200b}"),
            ("> | :--- | ---: |", "> | :--- | ---: \u{200b}|"),
            ("> > | --- | --- |", "> > | --- | --- \u{200b}|"),
            // Пин-остаток (#2790): строка вида разделителя внутри
            // fenced-кода в цитате — сканер цитатный fence не различает
            // (`step_fence` только с начала строки), ZWSP вставляется.
            (
                "> ```\n> | --- | --- |\n> ```",
                "> ```\n> | --- | --- \u{200b}|\n> ```",
            ),
            (
                "| just a very_long_paragraph_token_here |",
                "| just a very_long_\u{200b}paragraph_\u{200b}token_here |",
            ),
            ("|---|---|abc", "|---|---\u{200b}|abc"),
            ("||---|---|", "||---|--\u{200b}-|"),
            (
                "|---|---|---|---|---|---|---|\t|---|---|---|---|",
                "|---|---\u{200b}|---|---\u{200b}|---|---\u{200b}|---|\t|---|---\u{200b}|---|---\u{200b}|",
            ),
            ("= = = = = = = = = =", "= = = = = = = = = ="),
            (
                "[^оченьдлиннаяметка[влож]: текст",
                "[^оченьдлиннаяме\u{200b}тка[влож]: текст",
            ),
            (
                "[^оченьдлиннаяметка\nдлиннаяметкатут]: текст",
                "[^оченьдлиннаяме\u{200b}тка\nдлиннаяметкатут]\u{200b}: текст",
            ),
            // Fence: разделитель внутри fence получает ZWSP как прежде.
            (
                "```\n|---|---|---|\n```",
                "```\n|---|---\u{200b}|---|\n```",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(soft_breaks_markdown(input), *expected, "вход: {input:?}");
        }

        // Кап метки парсера (1000 единиц): метка длиннее капа сноской не
        // признаётся, спан её не освобождает — вывод HEAD.
        let a14z = format!("{}\u{200b}", "a".repeat(14));
        let a16z = format!("{}\u{200b}", "a".repeat(16));
        assert_eq!(
            soft_breaks_markdown(&format!("[^{}]: текст", "a".repeat(1005))),
            format!(
                "[^{}{}{}]{}: текст",
                a14z,
                a16z.repeat(61),
                "a".repeat(15),
                "\u{200b}"
            ),
            "метка сноски за капом парсера"
        );
    }

    #[test]
    fn soft_breaks_markdown_spares_reference_definitions() {
        // Позитивная группа (#2774): вход равен выходу — определение и
        // метки использования копируются дословно, ни одной конверсии.
        let verbatim: &[&str] = &[
            "[a]: https://example.com/x",
            "[a]: https://example.com/a_very_long_destination_path_here/with_segments",
            "[a]: www.example.com/a_very_long_path_here",
            "[a]: <https://example.com/x>",
            "[a]: aaaaaaaaaa/bbbbbbbbbb/cccccccccc",
            "[my label]: https://example.com/x",
            "[very_long_label_here]: https://example.com/x\n\nтекст [very_long_label_here] конец",
            "текст [very_long_label_here] и [a]\n\n[very_long_label_here]: https://example.com/x\n[a]: https://example.com/y",
            "[very_long\nlabel]: https://example.com/x\n\nсм [very_long\nlabel] конец",
            "> [very_long\n> label]: https://example.com/x",
            "[a\n    b]: https://example.com/x",
            "[a]: https://example.com/x \"Title here\"",
            "[a]: https://example.com/x 'T'",
            "[a]: https://example.com/x (T)",
            "[a]: https://example.com/x \"very_long_title_here_with_underscores\"",
            "[a]: https://example.com/x \"title line1\nline2\nline3\"",
            "[a]: https://example.com/x \"t1\r\nt2\"",
            "[a]:\n  https://example.com/x",
            "[a]: https://example.com/x\n  \"T\"",
            "[a]:\n  https://example.com/x\n  \"T\"",
            "> [a]:\n>   https://example.com/x",
            "- [a]:\n  https://example.com/x",
            "> [a]: https://example.com/x\n>   \"T\"",
            "текст\n\n[a]: https://example.com/x",
            "[a]: https://a.example/x\n   \n[b]: https://b.example/y",
            "# h\n[a]: https://example.com/x",
            "# \n[a]: https://example.com/x",
            "```\nкод\n```\n[a]: https://example.com/x",
            "текст\n\n***\n[a]: https://example.com/x",
            "текст\n===\n[a]: https://example.com/x",
            "> текст\n> ===\n> [a]: https://example.com/x",
            "- пункт\n  ===\n  [a]: https://example.com/x",
            "    code\n[a]: https://example.com/x",
            "\n    code\n[a]: https://example.com/x",
            "    code\n    more\n[a]: https://example.com/x",
            "текст\n>     code\n[a]: https://example.com/x",
            "-     code\n[a]: https://example.com/x",
            "[^1]:\n    [a]: https://example.com/x",
            "> [^1]:\n>     [a]: https://example.com/x",
            "[^1]:\n\t[a]: https://example.com/x",
            "текст\n--\n[a]: https://example.com/x",
            "текст\n-\n[a]: https://example.com/x",
            "-\n[a]: https://example.com/x",
            "- \n[a]: https://example.com/x",
            "- пункт\n  --\n[a]: https://example.com/x",
            "> текст\n> --\n[a]: https://example.com/x",
            "> текст\n> --\n> [a]: https://example.com/x",
            "текст\n- -\n[a]: https://example.com/x",
            "текст\n* *\n[a]: https://example.com/x",
            "[^1]:\n\n    [a]: https://example.com/x",
            "[^1]: текст\n\n    [a]: https://example.com/x",
            "[^1]:\n       [a]: https://example.com/x",
            "[^1]:\n\t [a]: https://example.com/x",
            "[a]: https://a.example/x\n[b]: https://b.example/y",
            "[a]: https://a.example/x\n[b]: https://b.example/y\n[c]: https://c.example/z",
            "[a]: https://a.example/x  \n[b]: https://b.example/y",
            "[^1]:\n[a]: https://example.com/x",
            "[a]:\n  https://example.com/x\n[b]: https://example.com/y",
            "текст\n> [a]: https://example.com/x",
            "- пункт\n- [a]: https://example.com/x",
            " [a]: https://example.com/x",
            "  [a]: https://example.com/x",
            "   [a]: https://example.com/x",
            "текст [very_long_label_here][] и [текст][very_long_label_here] и ![very_long_label_here] конец",
            "`[very_long_label_here]`",
            "[a]: https://example.com/x\r\n",
            // Принятый остаток раунда 8 (решение владельца, комментарии
            // 9045/9046): зеркало считает маркерную строку закрывающей
            // безусловно, парсер определение в этих формах не собирает;
            // поведение сканера зафиксировано, не «чинить» по ходу.
            "текст\n* \n[a]: https://example.com/x",
            "текст\n+ \n[a]: https://example.com/x",
            "текст\n1.\n[a]: https://example.com/x",
            "текст\n1)\n[a]: https://example.com/x",
            "текст\n  * \n[a]: https://example.com/x",
            "текст\n  1.\n[a]: https://example.com/x",
            "- пункт\n  * \n[a]: https://example.com/x",
        ];
        for input in verbatim {
            assert_eq!(soft_breaks_markdown(input), *input, "вход: {input:?}");
        }

        // Кап метки парсера: ASCII не считается (1200 букв — определение),
        // кириллица считается байтами (499 букв — 998 байт, ниже капа 1000).
        let a1200 = "a".repeat(1200);
        let ascii_cap = format!("[{a1200}]: https://example.com/x\n\nсм [{a1200}] конец");
        assert_eq!(
            soft_breaks_markdown(&ascii_cap),
            ascii_cap,
            "метка из 1200 ASCII-символов"
        );
        let c499 = "\u{430}".repeat(499);
        let cyr_ok = format!("[{c499}]: https://example.com/x\n\nсм [{c499}] конец");
        assert_eq!(
            soft_breaks_markdown(&cyr_ok),
            cyr_ok,
            "метка из 499 кириллических символов"
        );
        // Кап сбора метки — 16384 символа (паритет с прежним ahead):
        // ASCII-метка длиннее 8192 остаётся определением и меткой.
        let a9000 = "a".repeat(9000);
        let long_label = format!("[{a9000}]: https://example.com/x\n\nсм [{a9000}] конец");
        assert_eq!(
            soft_breaks_markdown(&long_label),
            long_label,
            "метка из 9000 ASCII-символов"
        );
        // Длинные заголовки за порогом первой проверки статуса (128):
        // ранняя остановка сбора здесь ломала бы форму (ревью, раунд 5).
        let long_title = format!("[a]: https://example.com/x \"{}\"", "t".repeat(200));
        assert_eq!(
            soft_breaks_markdown(&long_title),
            long_title,
            "однострочный заголовок из 200 символов"
        );
        let long_title_ml = format!(
            "[a]: https://example.com/x \"{}\n{}\"",
            "t".repeat(100),
            "u".repeat(150)
        );
        assert_eq!(
            soft_breaks_markdown(&long_title_ml),
            long_title_ml,
            "многострочный заголовок длиннее порога проверки"
        );
        // Невалидная длинная форма: мусор после назначения на той же
        // строке — не определение, назначение конвертируется как HEAD.
        let junk_long = format!("[a]: https://example.com/x {} junk", "j".repeat(200));
        assert_eq!(
            soft_breaks_markdown(&junk_long),
            format!(
                "[a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>) {} junk",
                soft_breaks(&"j".repeat(200))
            ),
            "невалидная форма длиннее порога проверки"
        );

        // Хвост после метки использования идёт по симуляции `word`:
        // префикс из 16 `a` уже дал ZWSP и сбросил счётчик; внутри спана
        // симуляция доходит до сброса на втором `_`, после `]` счётчик 11,
        // поэтому ZWSP — после 5-го, а не 16-го `b` хвоста.
        assert_eq!(
            soft_breaks_markdown(&format!(
                "{}[very_long_label_here]{}",
                "a".repeat(16),
                "b".repeat(20)
            )),
            format!(
                "{}\u{200b}[very_long_label_here]{}\u{200b}{}",
                "a".repeat(16),
                "b".repeat(5),
                "b".repeat(15)
            ),
            "симуляция word после метки использования"
        );

        // Негативные контроли: освобождения нет, вывод HEAD неизменен
        // (ожидания сняты с кода до фикса; единственное исключение —
        // первая строка смешанного кейса setext после определения).
        let negatives: &[(&str, &str)] = &[
            (
                "текст\n[a]: https://example.com/x",
                "текст\n[a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "> текст\n> [a]: https://example.com/x",
                "> текст\n> [a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "текст\n2. [a]: https://example.com/x",
                "текст\n2. [a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "текст\n    code\n[a]: https://example.com/x",
                "текст\n    code\n[a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "===\n[a]: https://example.com/x",
                "===\n[a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "> текст\n===\n[a]: https://example.com/x",
                "> текст\n===\n[a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "- пункт\n===\n[a]: https://example.com/x",
                "- пункт\n===\n[a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "- пункт\n- ===\n[a]: https://example.com/x",
                "- пункт\n- ===\n[a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "|a|b|\n|-|-|\n|1|2|\n===\n[a]: https://example.com/x",
                "|a|b|\n|-|-|\n|1|2|\n===\n[a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "[a]: https://a.example/x\n===\n[b]: https://b.example/y",
                "[a]: https://a.example/x\n===\n[b]: [https://\u{200b}b.example/\u{200b}y](<https://b.example/y>)",
            ),
            (
                "[^1]: текст\n[a]: https://example.com/x",
                "[^1]: текст\n[a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "[^1]: текст\n    [a]: https://example.com/x",
                "[^1]: текст\n    [a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "--\n[a]: https://example.com/x",
                "--\n[a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "текст\n_\n[a]: https://example.com/x",
                "текст\n_\n[a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "текст\n\t-\n[a]: https://example.com/x",
                "текст\n\t-\n[a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "#h\n[a]: https://example.com/x",
                "#h\n[a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "[^1]:\n        [a]: https://example.com/x",
                "[^1]:\n        [a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "[^1]:\n    text\n    [a]: https://example.com/x",
                "[^1]:\n    text\n    [a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "|a|b|\n|-|-|\n|1|2|\n[a]: https://example.com/x",
                "|a|b|\n|-|-|\n|1|2|\n[a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "[^1]: текст https://example.com/very_long_path",
                "[^1]: текст [https://\u{200b}example.\u{200b}com/very_\u{200b}long_path](<https://example.com/very_long_path>)",
            ),
            (
                "текст [a]: https://example.com/x",
                "текст [a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "[a]: https://example.com/x junk",
                "[a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>) junk",
            ),
            (
                "[]: https://example.com/x",
                "[]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "[a: https://example.com/x",
                "[a: https://\u{200b}example.\u{200b}com/x",
            ),
            (
                "[a[b]: https://example.com/x",
                "[a[b]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "[a\n\nb]: https://example.com/x",
                "[a\n\nb]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "```\n[a]: https://example.com/x\n```",
                "```\n[a]: https://\u{200b}example.\u{200b}com/x\n```",
            ),
            // Backtick внутри дословного спана переключает `in_code`
            // как на HEAD (ревью #2774, Common-2): парность после спана
            // совпадает с дефолтным путём, конверсии не залипают.
            (
                "`[a`] https://example.com/x",
                "`[a`] [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
            (
                "[a`b] https://example.com/x",
                "[a`b] https://\u{200b}example.\u{200b}com/x",
            ),
            (
                "`[a`]` https://example.com/x",
                "`[a`]` https://\u{200b}example.\u{200b}com/x",
            ),
            // Принятый остаток: HTML-блок как предыдущий блок зеркало не
            // распознаёт — HEAD-вывод, ложное несрабатывание на экзотике.
            (
                "<!-- c -->\n[a]: https://example.com/x",
                "<!-- c -->\n[a]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            ),
        ];
        for (input, expected) in negatives {
            assert_eq!(soft_breaks_markdown(input), *expected, "вход: {input:?}");
        }

        // Метка из 500 кириллических символов (1000 байт — счётчик
        // `codepoints` достигает капа) определением и меткой не является.
        let c500 = "\u{430}".repeat(500);
        let a15z = format!("{}\u{200b}", "\u{430}".repeat(15));
        let a16z = format!("{}\u{200b}", "\u{430}".repeat(16));
        let cyr500_expected = format!(
            "[{}{}{}]: [https://\u{200b}example.\u{200b}com/x](<https://example.com/x>)",
            a15z,
            a16z.repeat(30),
            "\u{430}".repeat(5)
        );
        assert_eq!(
            soft_breaks_markdown(&format!("[{c500}]: https://example.com/x")),
            cyr500_expected,
            "метка за капом codepoints"
        );
    }

    /// Граница сбора формы (ревью #2774, раунды 4–5, Common): статус-скан
    /// на любом усечении входа либо просит ещё (`NeedMore`), либо его
    /// `Stable` совпадает с обычным `scan_refdef_form` ПОЛНОГО входа —
    /// ранняя остановка сбора не теряет и не выдумывает форму
    /// (сравнение с усечённым префиксом преждевременный `Stable`
    /// пропускает). На полном входе (EOF) статус всегда стабилен.
    #[test]
    fn refdef_form_status_matches_plain_scan_on_truncations() {
        let ctx = LabelCtx {
            quote_count: 0,
            list_col: None,
        };
        let inputs: Vec<String> = vec![
            "[a]: https://example.com/x \"title line1\nline2\nline3\"".to_string(),
            "[a]: https://example.com/x \"unterminated title\nmore text".to_string(),
            "[a]: <https://example.com/x> 'title'\n\ntext".to_string(),
            "[a]:\n  https://example.com/x\n  \"T\"".to_string(),
            "[a]: https://example.com/x (ti(tle)".to_string(),
            "[a]: https://example.com/x junk after dest".to_string(),
            "[long label here]: www.example.com/path \"t\r\nt2\" tail".to_string(),
            "[a]: https://example.com/x\n  \"title\" junk".to_string(),
            "[a]: https://example.com/x\n[b]: https://example.com/y".to_string(),
            // Длинные формы (> порога первой проверки статуса 128):
            // преждевременный Stable на их усечениях обязан ловиться
            // сравнением с полным входом, а не с усечённым префиксом.
            format!("[a]: https://example.com/x \"{}\"", "t".repeat(200)),
            format!(
                "[a]: https://example.com/x \"{}\n{}\"",
                "t".repeat(100),
                "u".repeat(150)
            ),
            format!("[a]: https://example.com/x {} junk", "j".repeat(200)),
        ];
        for input in &inputs {
            let cuts: Vec<usize> = input
                .char_indices()
                .map(|(i, _)| i)
                .chain(std::iter::once(input.len()))
                .collect();
            let full = scan_refdef_form(input, &ctx);
            for cut in cuts {
                let prefix = &input[..cut];
                let Some(colon) = prefix.find("]:") else {
                    continue;
                };
                if let FormStatus::Stable(got) = scan_form_status(prefix, colon + 2, &ctx, false) {
                    assert_eq!(
                        got, full,
                        "усечение {prefix:?} входа {input:?}: продолжение не меняет решение"
                    );
                }
            }
            let colon = input.find("]:").unwrap();
            match scan_form_status(input, colon + 2, &ctx, true) {
                FormStatus::Stable(got) => {
                    assert_eq!(got, scan_refdef_form(input, &ctx), "полный вход {input:?}")
                }
                FormStatus::NeedMore => {
                    panic!("полный вход (EOF) не должен быть NeedMore: {input:?}")
                }
            }
        }
    }
}
