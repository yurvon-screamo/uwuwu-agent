//! fm-гвард docs_write (#1444): шапка вики-дока переживает replace.
//! Три ветки контракта: вход с fm — дословно; шапка существующего дока
//! была, во входе нет — сырой блок переносится (lastmod := now); шапки
//! нет нигде — каноническая. Композитор-агент опускает шапку при сборке
//! replace-контента — гвард возвращает её на носитель (класс «молчаливой
//! порчи» #586/#1353; граница с ADR-105: fm тел задач — не здесь).

/// fm-блок дока: сырой текст между делимитерами + тело после шапки.
/// Предикат «док несёт fm»: первая строка ровно `---`, закрывающая
/// ровно `---` (не префикс вида `----`), в блоке ≥ 1 строки `key: value`
/// — thematic break и бессодержательный блок fm-ом не считаются.
pub fn split(md: &str) -> Option<(&str, &str)> {
    let rest = md.strip_prefix("---\n")?;
    let end = closing_delimiter(rest)?;
    has_key_value(&rest[..end]).then_some((&rest[..end], &rest[end + 4..]))
}

/// Закрывающая строка ровно `---`: `\n---\n` либо `\n---` в конце файла.
fn closing_delimiter(rest: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(off) = rest[from..].find("\n---") {
        let at = from + off;
        let tail = &rest[at + 4..];
        if tail.is_empty() || tail.starts_with('\n') {
            return Some(at);
        }
        from = at + 1;
    }
    None
}

fn has_key_value(fm: &str) -> bool {
    fm.lines().any(|line| {
        line.split_once(':')
            .is_some_and(|(k, _)| !k.trim().is_empty())
    })
}

/// Итог гварда — честный ответ тула.
#[derive(Debug, PartialEq, Eq)]
pub enum FmGuard {
    /// Вход нёс fm — записан дословно.
    Verbatim,
    /// Шапка перенесена, lastmod освежён/дописан.
    Carried,
    /// Каноническая шапка создана.
    Created,
}

/// Третья ветка записи дока (`docs_append`): что случилось с fm при
/// дописывании строки. Квитанция тула обязана назвать исход — иначе
/// пропуск обновления снова выглядит как свежая дата.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppendFm {
    /// fm прочитан: lastmod заменён или дописан последней строкой блока.
    Refreshed,
    /// Шапки нет: fm не изобретён, lastmod не обновлялся.
    NoHeader,
    /// Шапка есть, но fm-блок нечитаем: строка записана, дата не тронута.
    Unreadable,
}

/// Аппенд освежает дату правки тем же правилом, что ветка Carried
/// (`lastmod` := now, ключ при отсутствии дописывается в конец блока),
/// но своей byte-exact реализацией: Carried пересобирает шапку через
/// `stamped_fm`, Append правит сырой блок через `replace_lastmod_raw` —
/// пустые строки, отступы и всё тело сохраняются побайтно. Поменяв
/// правило в одной функции, проверь вторую: тела расходятся осознанно.
/// Шапки нет — fm не создаётся; нечитаемый fm — аппенд не блокируется,
/// квитанция называет пропуск.
pub fn stamp_lastmod(md: &str, now: &str) -> (String, AppendFm) {
    let Some((fm, body)) = split(md) else {
        // CRLF-ветка (#2270, п. 10): нормализация пробной копии в LF —
        // только для классификации; сырой блок и тело в оригинале.
        if let Some(out) = stamp_lastmod_crlf(md, now) {
            return out;
        }
        // Шапка с неразбираемым блоком — «fm есть, но мы её не поняли»;
        // тематический разрыв в начале — fm нет. Обе ветки записывают
        // строку, но квитанция называется честно (#2154, Low-фикс).
        let header_shaped = md.starts_with("---\n") && closing_delimiter(&md[4..]).is_some();
        return (
            md.to_string(),
            if header_shaped {
                AppendFm::Unreadable
            } else {
                AppendFm::NoHeader
            },
        );
    };
    let mut out = String::with_capacity(md.len() + 32);
    out.push_str("---\n");
    out.push_str(&replace_lastmod_raw(fm, now));
    out.push_str("\n---");
    out.push_str(body);
    (out, AppendFm::Refreshed)
}

/// CRLF-шапка (#2270): таблица исходов — валидная (делимитер есть, пара
/// ключ-значение есть) пересобирается с LF и свежим lastmod, тело после
/// закрывающего делимитера сохраняется байт-в-байт; делимитер без пар —
/// Unreadable без изменений; делимитера нет (тематический разрыв) —
/// NoHeader без изменений. None — документ не начинается с `---` CRLF-строкой.
fn stamp_lastmod_crlf(md: &str, now: &str) -> Option<(String, AppendFm)> {
    // Границы строк в оригинале: открывающий «---», затем закрывающий.
    let mut lines: Vec<(usize, &str)> = Vec::new(); // (start, line без терминатора)
    let mut at = 0;
    for piece in md.split_inclusive('\n') {
        let bare = piece
            .strip_suffix('\n')
            .unwrap_or(piece)
            .strip_suffix('\r')
            .unwrap_or_else(|| piece.strip_suffix('\n').unwrap_or(piece));
        lines.push((at, bare));
        at += piece.len();
    }
    if lines.first().map(|(_, l)| *l) != Some("---") {
        return None;
    }
    if !md.starts_with("---\r\n") && !md.starts_with("---\n") {
        return None;
    }
    let open_end = lines[0].0 + 3;
    let after_open = md[open_end..]
        .strip_prefix("\r\n")
        .or_else(|| md[open_end..].strip_prefix('\n'))?;
    let fm_start = open_end + (md[open_end..].len() - after_open.len());
    let closing = lines.iter().skip(1).find(|(_, l)| *l == "---")?;
    let (close_start, _) = *closing;
    let fm_raw = &md[fm_start..close_start];
    let mut fm_norm = fm_raw.replace("\r\n", "\n");
    if let Some(stripped) = fm_norm.strip_suffix('\n') {
        fm_norm = stripped.to_string();
    }
    if !has_key_value(&fm_norm) {
        return Some((md.to_string(), AppendFm::Unreadable));
    }
    // Тело — байт-в-байт после закрывающего «---» (включая его перенос).
    let body = &md[close_start + 3..];
    let mut out = String::with_capacity(md.len() + 32);
    out.push_str("---\n");
    out.push_str(&replace_lastmod_raw(&fm_norm, now));
    out.push_str("\n---");
    out.push_str(body);
    Some((out, AppendFm::Refreshed))
}

/// Замена `lastmod` в сыром fm-блоке без пересборки через `lines()`:
/// завершающие переносы, пустые строки и прочие байты блока сохраняются;
/// трогается только сама строка ключа. Ключ с отступом (вложенный) не
/// поднимается на верхний уровень — заменяются только строки `lastmod:`
/// с нулевой колонки. Отсутствующий ключ дописывается последней строкой.
fn replace_lastmod_raw(fm: &str, now: &str) -> String {
    let stamp = format!("lastmod: {now}");
    let mut out = String::with_capacity(fm.len() + stamp.len() + 1);
    let mut stamped = false;
    for segment in fm.split_inclusive('\n') {
        let line = segment.strip_suffix('\n').unwrap_or(segment);
        if line.starts_with("lastmod:") {
            out.push_str(&stamp);
            if segment.ends_with('\n') {
                out.push('\n');
            }
            stamped = true;
        } else {
            out.push_str(segment);
        }
    }
    if !stamped {
        out.push('\n');
        out.push_str(&stamp);
    }
    out
}

/// Ветвление #1444 по предикатам входа и существующего дока.
pub fn guard(existing: Option<&str>, incoming: &str, slug: &str, now: &str) -> (String, FmGuard) {
    if split(incoming).is_some() {
        return (incoming.to_string(), FmGuard::Verbatim);
    }
    if let Some((fm, _)) = existing.and_then(split) {
        return (carry(fm, incoming, now), FmGuard::Carried);
    }
    (canonical(slug, incoming, now), FmGuard::Created)
}

/// Ветка Carried: сырой fm-блок байт-в-байт (ключи, порядок,
/// форматирование — нестандартные ключи крон-мастеров выживают),
/// lastmod := now: значение заменяется, при отсутствии ключа —
/// дописывается последней строкой блока (C-2: крон-мастера и бот-доки
/// несут fm без lastmod).
pub fn carry(existing_fm: &str, incoming_body: &str, now: &str) -> String {
    let mut out = stamped_fm(existing_fm, now);
    out.push('\n');
    push_body(&mut out, incoming_body);
    out
}

/// Шапка ветки Carried (`docs_write`) с освежённым `lastmod`, без
/// завершающего переноса делимитера. Append не использует эту функцию:
/// ей нужна побайтная сохранность блока — см. `replace_lastmod_raw`.
fn stamped_fm(existing_fm: &str, now: &str) -> String {
    let stamp = format!("lastmod: {now}");
    let mut out = String::from("---\n");
    let mut stamped = false;
    for line in existing_fm.lines() {
        if line.trim_start().starts_with("lastmod:") {
            out.push_str(&stamp);
            stamped = true;
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    if !stamped {
        out.push_str(&stamp);
        out.push('\n');
    }
    out.push_str("---");
    out
}

/// Ветка Created: `title` — хвост слага; значение с «:» — в двойных
/// кавычках (C-3: хвост слага нового ADR по канону #1225 содержит «: »,
/// голая сериализация рвёт YAML-рендер), `date` = `lastmod` = now.
pub fn canonical(slug: &str, body: &str, now: &str) -> String {
    let tail = slug.rsplit('/').next().unwrap_or(slug);
    canonical_titled(tail, body, now)
}

/// Каноническая шапка с явным заголовком (#2414): та же сериализация
/// `yaml_scalar`, что у хвоста слага выше.
fn canonical_titled(title: &str, body: &str, now: &str) -> String {
    let mut out = format!(
        "---\ntitle: {}\ndate: {now}\nlastmod: {now}\n---\n",
        yaml_scalar(title)
    );
    push_body(&mut out, body);
    out
}

/// Документ UI-правки (#2414): существующая шапка сохраняется байт-в-
/// байт, кроме двух строк — `title` заменяется значением поля (тем же
/// `yaml_scalar`, что каноническая ветка; при отсутствии строки title
/// она вставляется первой строкой блока) и `lastmod` обновляется.
/// Шапки нет нигде — каноническая с title из поля.
pub fn with_title(existing: Option<&str>, title: &str, body: &str, now: &str) -> String {
    match existing.and_then(split) {
        Some((fm, _)) => {
            let mut out = stamped_fm_titled(fm, title, now);
            out.push('\n');
            push_body(&mut out, body);
            out
        }
        None => canonical_titled(title, body, now),
    }
}

/// Шапка `with_title`: как `stamped_fm`, плюс замена/вставка `title`.
fn stamped_fm_titled(existing_fm: &str, title: &str, now: &str) -> String {
    let stamp = format!("lastmod: {now}");
    let title_line = format!("title: {}", yaml_scalar(title));
    let mut out = String::from("---\n");
    let mut stamped = false;
    let mut titled = false;
    for line in existing_fm.lines() {
        if line.trim_start().starts_with("title:") && !titled {
            out.push_str(&title_line);
            titled = true;
        } else if line.trim_start().starts_with("lastmod:") {
            out.push_str(&stamp);
            stamped = true;
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    if !titled {
        out = format!("---\n{title_line}\n{}", &out[4..]);
    }
    if !stamped {
        out.push_str(&stamp);
        out.push('\n');
    }
    out.push_str("---");
    out
}

/// YAML plain-скаляр; значения с «:» — двойные кавычки с экранированием
/// (корпусный прецедент ADR-класса).
fn yaml_scalar(value: &str) -> String {
    if value.contains(':') {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        value.to_string()
    }
}

/// Тело после закрывающего делимитера: одна пустая строка перед телом,
/// завершающий перенос — корпусный формат шапки.
fn push_body(out: &mut String, body: &str) {
    let body = body.trim_start_matches('\n');
    if body.is_empty() {
        return;
    }
    out.push('\n');
    out.push_str(body);
    if !body.ends_with('\n') {
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_doc_with_fm_and_body() {
        let md = "---\ntitle: X\nlastmod: 2026-11-20T20:50:00+09:00\n---\n\n# Заголовок\n";
        let (fm, body) = split(md).expect("fm");
        assert_eq!(fm, "title: X\nlastmod: 2026-11-20T20:50:00+09:00");
        // тело с закрытием делимитера и пустой строкой — потребители
        // нормализуют (push_body тримит ведущие переносы)
        assert_eq!(body, "\n\n# Заголовок\n");
    }

    #[test]
    fn split_rejects_thematic_break_and_keyless_block() {
        // тематический break первой строкой — не fm (L-1)
        assert!(split("---\n\n# Заголовок\n").is_none());
        // блок без key:value — не fm
        assert!(split("---\nпросто текст\n---\nтело\n").is_none());
    }

    #[test]
    fn split_rejects_dash_prefix_closing_and_accepts_eof_closing() {
        // «----» не закрывает блок (строгость делимитера)
        assert!(split("---\na: 1\n----\nтело\n").is_none());
        // закрытие в конце файла без завершающего переноса
        let (fm, body) = split("---\na: 1\n---").expect("fm");
        assert_eq!(fm, "a: 1");
        assert_eq!(body, "");
    }

    #[test]
    fn guard_verbatim_when_payload_has_fm() {
        let payload = "---\ntitle: x\n---\n\nтело\n";
        let (out, verdict) = guard(
            Some("---\ntitle: старый\n---\n\nстарое тело\n"),
            payload,
            "s",
            "N",
        );
        assert_eq!(verdict, FmGuard::Verbatim);
        assert_eq!(out, payload);
    }

    #[test]
    fn guard_carries_existing_header_without_fm_in_payload() {
        let existing = "---\ntitle: x\ndate: D\nlastmod: L\n---\n\nстарое тело\n";
        let (out, verdict) = guard(Some(existing), "# новое тело\n", "s", "N");
        assert_eq!(verdict, FmGuard::Carried);
        assert_eq!(
            out,
            "---\ntitle: x\ndate: D\nlastmod: N\n---\n\n# новое тело\n"
        );
    }

    #[test]
    fn guard_creates_canonical_when_no_header_anywhere() {
        let (out, verdict) = guard(None, "# тело\n", "a/b/Имя", "N");
        assert_eq!(verdict, FmGuard::Created);
        assert_eq!(out, "---\ntitle: Имя\ndate: N\nlastmod: N\n---\n\n# тело\n");
    }

    #[test]
    fn carry_appends_lastmod_as_last_block_line_when_missing() {
        let fm =
            "title: QA: ночной аудит\nschedule: 30 1 * * *\nagent: tester\nmigrated-from: '#114'";
        let out = carry(fm, "## Инструкция\n", "2026-11-23T10:00:00+09:00");
        assert!(
            out.contains("migrated-from: '#114'\nlastmod: 2026-11-23T10:00:00+09:00\n---\n"),
            "{out}"
        );
    }

    #[test]
    fn canonical_quotes_title_with_colon() {
        let out = canonical("Projects/uwuwu/ADR/ADR-x: Решение", "# текст\n", "N");
        assert!(
            out.starts_with("---\ntitle: \"ADR-x: Решение\"\ndate: N\nlastmod: N\n---\n"),
            "{out}"
        );
    }

    #[test]
    fn carry_keeps_raw_block_byte_for_byte_except_lastmod() {
        // контракт «сырой блок»: комментарии, пустые строки, пробелы в
        // значениях и порядок ключей выживают — перенос не parse-rebuild
        let fm = "title: x\n# служебный комментарий\n\nquoted: 'одинарные'\nspaced:   значение\nlastmod: 2026-01-01T00:00:00+09:00";
        let out = carry(fm, "# тело\n", "N");
        assert_eq!(
            out,
            "---\ntitle: x\n# служебный комментарий\n\nquoted: 'одинарные'\nspaced:   значение\nlastmod: N\n---\n\n# тело\n"
        );
    }

    /// Append-ветка (#2154): всё, кроме значения lastmod, — байт в байт,
    /// включая порядок ключей, комментарии и пустые строки шапки.
    #[test]
    fn stamp_lastmod_replaces_value_and_preserves_every_other_byte() {
        let md = "---\ntitle: Журнал\n# комментарий\n\ncustom:   значение\nlastmod: 2026-11-16T04:00:00+09:00\n---\n\n# Журнал\n\nзапись\n";
        let (out, verdict) = stamp_lastmod(md, "2026-12-07T09:28:00+09:00");
        assert_eq!(verdict, AppendFm::Refreshed);
        assert_eq!(
            out,
            "---\ntitle: Журнал\n# комментарий\n\ncustom:   значение\nlastmod: 2026-12-07T09:28:00+09:00\n---\n\n# Журнал\n\nзапись\n"
        );
    }

    #[test]
    fn stamp_lastmod_appends_key_to_header_without_it() {
        let (out, verdict) = stamp_lastmod("---\ntitle: Журнал\n---\n\nзапись\n", "N");
        assert_eq!(verdict, AppendFm::Refreshed);
        assert_eq!(out, "---\ntitle: Журнал\nlastmod: N\n---\n\nзапись\n");
    }

    #[test]
    fn stamp_lastmod_does_not_invent_header() {
        let (out, verdict) = stamp_lastmod("# Журнал\n\nзапись\n", "N");
        assert_eq!(verdict, AppendFm::NoHeader);
        assert_eq!(out, "# Журнал\n\nзапись\n");
    }

    #[test]
    fn stamp_lastmod_names_unreadable_header_without_blocking() {
        let (out, verdict) = stamp_lastmod("---\nпросто текст\n---\n\nзапись\n", "N");
        assert_eq!(verdict, AppendFm::Unreadable);
        assert_eq!(out, "---\nпросто текст\n---\n\nзапись\n");
    }

    /// Low-фикс ревью: пустая строка перед закрывающим делимитером — часть
    /// сырого блока, а не мусор, который можно ужать при вставке ключа.
    #[test]
    fn stamp_lastmod_keeps_blank_line_before_closing_delimiter() {
        let (out, verdict) = stamp_lastmod("---\ntitle: X\n\n---\nbody\n", "N");
        assert_eq!(verdict, AppendFm::Refreshed);
        assert_eq!(out, "---\ntitle: X\n\nlastmod: N\n---\nbody\n");
    }

    /// Low-фикс ревью: вложенный ключ с отступом не переезжает наверх —
    /// заменяется только строка `lastmod:` с нулевой колонки.
    #[test]
    fn stamp_lastmod_does_not_lift_indented_lastmod() {
        let md = "---\ntitle: X\n  lastmod: вложенный\n---\nbody\n";
        let (out, verdict) = stamp_lastmod(md, "N");
        assert_eq!(verdict, AppendFm::Refreshed);
        assert_eq!(
            out,
            "---\ntitle: X\n  lastmod: вложенный\nlastmod: N\n---\nbody\n"
        );
    }

    /// #2270 (п. 10): валидная CRLF-шапка — Refreshed: блок пересобирается
    /// с LF и свежим lastmod, тело после закрывающего делимитера цел.
    #[test]
    fn stamp_lastmod_refreshes_crlf_header_and_preserves_body() {
        let md = "---\r\ntitle: X\r\nlastmod: L\r\n---\r\nbody\r\n";
        let (out, verdict) = stamp_lastmod(md, "N");
        assert_eq!(verdict, AppendFm::Refreshed);
        assert_eq!(out, "---\ntitle: X\nlastmod: N\n---\r\nbody\r\n");
    }

    /// #2270 (таблица fm): CRLF-шапка с делимитером, но без пар — Unreadable;
    /// CRLF-разрыв без делимитера — NoHeader. Документ неизменён в обоих.
    #[test]
    fn stamp_lastmod_crlf_table_keyless_and_thematic() {
        let keyless = "---\r\nпросто текст\r\n---\r\nbody\r\n";
        let (out, verdict) = stamp_lastmod(keyless, "N");
        assert_eq!(verdict, AppendFm::Unreadable);
        assert_eq!(out, keyless);
        let breach = "---\r\n\r\n# Заголовок\r\n";
        let (out, verdict) = stamp_lastmod(breach, "N");
        assert_eq!(verdict, AppendFm::NoHeader);
        assert_eq!(out, breach);
    }

    /// Тематический разрыв в начале документа — это не fm, квитанция
    /// называет отсутствие шапки.
    #[test]
    fn stamp_lastmod_treats_thematic_break_as_no_header() {
        let md = "---\n\n# Заголовок\n";
        let (out, verdict) = stamp_lastmod(md, "N");
        assert_eq!(verdict, AppendFm::NoHeader);
        assert_eq!(out, md);
    }

    #[test]
    fn with_title_replaces_only_title_line_and_refreshes_lastmod() {
        // #2414 Low-1: прочие поля байт-в-байт, title — yaml_scalar.
        let existing = "---\ntitle: Старое\ncustom: keep\ndate: D\nlastmod: L\n---\n\nтело\n";
        let out = with_title(Some(existing), "Новое: с двоеточием", "# новое\n", "N");
        assert_eq!(
            out,
            "---\ntitle: \"Новое: с двоеточием\"\ncustom: keep\ndate: D\nlastmod: N\n---\n\n# новое\n"
        );
    }

    #[test]
    fn with_title_inserts_missing_title_and_lastmod() {
        let out = with_title(Some("---\ncustom: k\n---\n\nтело\n"), "T", "b\n", "N");
        assert_eq!(out, "---\ntitle: T\ncustom: k\nlastmod: N\n---\n\nb\n");
    }

    #[test]
    fn with_title_without_header_creates_canonical_with_field_title() {
        let out = with_title(None, "Мой заголовок", "# тело\n", "N");
        assert_eq!(
            out,
            "---\ntitle: Мой заголовок\ndate: N\nlastmod: N\n---\n\n# тело\n"
        );
    }

    #[test]
    fn canonical_escapes_quote_and_backslash_in_title() {
        // кавычка/бэкслеш в значении — экранирование YAML double-quoted
        // скаляра: сериализация разбирается обратно в исходный хвост слага
        let out = canonical("a/b\"c\\d: x", "# тело\n", "N");
        assert!(
            out.starts_with("---\ntitle: \"b\\\"c\\\\d: x\"\ndate: N\nlastmod: N\n---\n"),
            "{out}"
        );
    }
}
