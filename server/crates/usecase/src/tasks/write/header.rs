/// Дисплей-шапка task_get — рендер MCP-карточки, не носитель: агенты
/// копируют вывод task_get назад в task_body, и шапка наслаивалась в
/// теле (fm-стек инцидента #1331, инстансы #1526). Состав рендера
/// (api/tools.rs task_get): тайтл-строка «#N title — status», пустая
/// строка, fm-блок с ключами одного из рендеров ниже. Срезается на
/// границе записи: инвариант ADR-105 «тело — чистый markdown» держит
/// сервер, не дисциплина агента (прецедент #1151). Консервативно:
/// строго набор/порядок ключей и форма карточки; срезаются все
/// подряд идущие слои (стек, #1632); переносы шапки — LF или CRLF
/// (#1637), тело не нормализуется. Любой посторонний контент
/// («--- fm ---» внутри текста) не трогается. Зеркало рендера: рендер
/// меняется — менять формы здесь; пин в tools_tests собран из
/// реального рендера и краснеет при расхождении (#1604 — body_bytes;
/// #1631 — fact_track; #2163 — depth).
pub(crate) fn strip_task_get_header(md: &str) -> &str {
    // Актуальный рендер (#2163): depth вместо fact_track, complexity
    // между depth и type; следом statement_bytes/result_bytes
    // (сплит statement/result, #2373) — зеркало рендера tools.rs.
    const KEYS: [&str; 11] = [
        "branch: ",
        "pr: ",
        "automerge: ",
        "direct: ",
        "depth: ",
        "complexity: ",
        "type: ",
        "body_hash: ",
        "body_bytes: ",
        "statement_bytes: ",
        "result_bytes: ",
    ];
    // Легаси-рендер #2163..#2373: depth/complexity, без statement/result_bytes
    const LEGACY_KEYS_DEPTH_9: [&str; 9] = [
        "branch: ",
        "pr: ",
        "automerge: ",
        "direct: ",
        "depth: ",
        "complexity: ",
        "type: ",
        "body_hash: ",
        "body_bytes: ",
    ];
    // Легаси-рендер #1689..#2163: девять ключей с fact_track и complexity.
    // Поколение, жившее до #2163, — карточки в контексте агентов ещё
    // цитируются; без набора такой вход не срезается (Common код-ревью
    // раунда 1 #2163), а embedded_card отвечает отказом на вставку.
    const LEGACY_KEYS_FACT_TRACK_9: [&str; 9] = [
        "branch: ",
        "pr: ",
        "automerge: ",
        "direct: ",
        "fact_track: ",
        "complexity: ",
        "type: ",
        "body_hash: ",
        "body_bytes: ",
    ];
    // Легаси-рендер #1604+#1631: без complexity, с body_bytes
    const LEGACY_KEYS_8: [&str; 8] = [
        "branch: ",
        "pr: ",
        "automerge: ",
        "direct: ",
        "fact_track: ",
        "type: ",
        "body_hash: ",
        "body_bytes: ",
    ];
    // Легаси-рендер #1631..#1604: fact_track без body_bytes
    const LEGACY_KEYS: [&str; 7] = [
        "branch: ",
        "pr: ",
        "automerge: ",
        "direct: ",
        "fact_track: ",
        "type: ",
        "body_hash: ",
    ];
    // Легаси-рендер #1271..#1631: type без fact_track/body_bytes
    const LEGACY_KEYS_6: [&str; 6] = [
        "branch: ",
        "pr: ",
        "automerge: ",
        "direct: ",
        "type: ",
        "body_hash: ",
    ];
    // Легаси-рендер до #1271: без type (старые выводы копируются
    // агентами из старых сессий и статей опыта — срезаются тоже)
    const LEGACY_KEYS_NO_TYPE: [&str; 5] =
        ["branch: ", "pr: ", "automerge: ", "direct: ", "body_hash: "];
    let mut pos = md;
    while let Some(rest) = strip_header_layer(
        pos,
        &[
            &KEYS[..],
            &LEGACY_KEYS_DEPTH_9[..],
            &LEGACY_KEYS_FACT_TRACK_9[..],
            &LEGACY_KEYS_8[..],
            &LEGACY_KEYS[..],
            &LEGACY_KEYS_6[..],
            &LEGACY_KEYS_NO_TYPE[..],
        ],
    ) {
        pos = rest;
    }
    pos
}

/// Один слой шапки в начале входа: fm-блок (форма A) либо полная
/// карточка рендера — тайтл-строка + пустая строка + fm-блок (форма B,
/// #1632). Ключи сверяются со всеми наборами рендеров (актуальный +
/// легаси). Переносы тайтла и пустой строки — LF или CRLF (#1637).
/// None — не слой шапки, вход не трогается.
fn strip_header_layer<'a>(md: &'a str, key_sets: &[&[&str]]) -> Option<&'a str> {
    if let Some(rest) = strip_fm_block(md, key_sets) {
        return Some(rest);
    }
    let (title_line, break_len) = header_line(md)?;
    if !is_render_title_line(title_line) {
        return None;
    }
    let after_title = &md[break_len..];
    let after_blank = after_title
        .strip_prefix("\r\n")
        .or_else(|| after_title.strip_prefix('\n'))?;
    strip_fm_block(after_blank, key_sets)
}

/// fm-блок рендера: маркер + ключи одного из наборов строго по
/// порядку; возврат — вход после шапки без ведущих пустых строк.
/// Маркер принимает оба переноса (#1637).
fn strip_fm_block<'a>(md: &'a str, key_sets: &[&[&str]]) -> Option<&'a str> {
    let rest = md
        .strip_prefix("--- fm ---\r\n")
        .or_else(|| md.strip_prefix("--- fm ---\n"))?;
    key_sets
        .iter()
        .find_map(|keys| strip_header_keys(rest, keys))
}

/// Строгое совпадение набора/порядка ключей одного рендера; частичные
/// шапки и посторонний контент — None. У последнего ключа хвостовой
/// перенос не обязателен: копия шапки проходит через .trim() скрипта
/// потребителя — без этого KEYS (актуальная форма) не матчится, а
/// короткая легаси-форма матчится на префиксе, и остаток последней
/// строки («body_bytes: N») уезжает эффективным контентом (#1604,
/// ревью раунд 2). Перенос строки — LF или CRLF, для всех ключей
/// независимо (#1637).
fn strip_header_keys<'a>(rest: &'a str, keys: &[&str]) -> Option<&'a str> {
    let mut pos = rest;
    for (index, key) in keys.iter().enumerate() {
        let (line, break_len) = match header_line(pos) {
            Some(parts) => parts,
            None if index + 1 == keys.len() => {
                return pos.starts_with(key).then_some("");
            }
            None => return None,
        };
        if !line.starts_with(key) {
            return None;
        }
        pos = &pos[break_len..];
    }
    Some(crate::fm_lite::trim_blank_lines(pos))
}

/// Строка с переносом: содержимое до CR/LF и длина переноса.
fn header_line(line: &str) -> Option<(&str, usize)> {
    let lf = line.find('\n')?;
    let end = if lf > 0 && line.as_bytes()[lf - 1] == b'\r' {
        lf - 1
    } else {
        lf
    };
    Some((&line[..end], lf + 1))
}

/// Тайтл-строка рендера карточки: «#<номер> <тайтл> — <статус>» —
/// решётка, цифры, пробел; разделитель « — » из рендера (статусы не
/// захардкожены — дрейф доски гард не ломает).
fn is_render_title_line(line: &str) -> bool {
    let Some(rest) = line.strip_prefix('#') else {
        return false;
    };
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    digits > 0 && rest[digits..].starts_with(' ') && line.contains(" — ")
}
