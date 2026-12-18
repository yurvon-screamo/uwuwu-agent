//! Примитивы мягких разрывов и сканер markdown-тел (#2397, #2453,
//! #2744): вынесены из `widgets.rs` механическими переносами при ревью
//! #2744 — файл виджетов рос за счёт сканера и его пинов. Публичный
//! контракт — `soft_breaks_markdown` и `soft_breaks` (лейблы);
//! поведение посимвольно как до выноса (характеризация в тестах).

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
        self.step_footnote_label(ch)
    }

    /// Пункт 11 контракта (#2744): синтаксическая строка целиком —
    /// разделитель таблицы или однородная строка — копируется дословно:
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
        if !Self::is_syntax_line(&line) {
            return false;
        }
        self.out.push_str(&line);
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
            // (пины тестировщика markdown_render) — для цитатных строк
            // освобождение не работает, поведение как на master (ZWSP
            // в разделителе, таблица абзацем, хвост на месте).
            return !quoted;
        }
        Self::is_homogeneous_line(content)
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

/// Тот же мягкий разрыв для markdown-тел (#2397-overflow-2): адреса
/// ссылок (`](…)`) копируются дословно — ZWSP внутри href ломал бы
/// переход; синтаксические строки (разделители таблиц, тематические
/// разрывы, setext) и метки сносок `[^…]` — тоже дословно (#2744):
/// ZWSP там ломает распознавание таблицы/сноски у парсера; весь
/// прочий текст (включая код) получает точки переноса как в
/// `soft_breaks`.
///
/// Bare-URL и автолинkeys (`<https://…>`) переписываются в явную
/// форму `](<url>)` с мягко разорванным видимым текстом
/// (#2397-overflow-4, скрин владельца): родной autolink commonmark
/// рисует первую строку ссылки уезжающей влево за панель, а явная
/// форма врапается внутри (доказано снапшотом board-card).
pub fn soft_breaks_markdown(md: &str) -> String {
    SoftBreakScanner::new(md).run()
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
}
