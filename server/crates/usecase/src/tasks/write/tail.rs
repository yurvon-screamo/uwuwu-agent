use crate::tasks::md_section;

/// Хвост ленты комментов из полной копии карточки `task_get`.
///
/// Граница записи держит инвариант ADR-105: тело не несёт композит чтения.
/// Срез ограничен записями рендера, поэтому секции, дописанные после дампа,
/// остаются на месте. Возвращает владельца: префикс и сохранённый хвост
/// не образуют одного заимствованного среза.
pub(crate) fn strip_comments_tail(input: &str) -> String {
    let mut current = input.to_string();
    while let Some((from, to)) = comments_tail_cut(&current) {
        current = format!("{}{}", &current[..from], &current[to..]);
    }
    current
}

/// Строка открывает распознанную ленту task_get: маркер рендера карточки
/// с хотя бы одной записью ниже. Общий предикат среза (`comments_tail_cut`)
/// и гарда парности контента (`md_section::unclosed_fence_line`) — маркер
/// без записей остаётся в теле, и его фенсы — настоящий контент, а не хвост
/// (ревью #2156 Low); формат рендера задан в `api/tools.rs`.
pub(crate) fn comments_tail_starts_at(lines: &[&str], index: usize, fence: bool) -> bool {
    if fence {
        return false;
    }
    let Some(&line) = lines.get(index) else {
        return false;
    };
    if !line.starts_with("--- comments (latest") || !line.ends_with(") ---") {
        return false;
    }
    // та же проверка записи, что и `entry_starts_at` в срезе: разделитель
    // и штамп даты; без неё `comments_tail_end` возвращает None
    (index + 1..lines.len().saturating_sub(1))
        .any(|i| lines[i] == "---" && is_comment_stamp(lines[i + 1]))
}

/// Диапазон байт одной распознанной ленты: от пары переводов перед маркером
/// до конца последней записи (или до пустой строки перед H2).
fn comments_tail_cut(input: &str) -> Option<(usize, usize)> {
    let mut lines = Vec::new();
    let mut at = 0;
    for piece in input.split_inclusive('\n') {
        let body = piece.strip_suffix('\n').unwrap_or(piece);
        let body = body.strip_suffix('\r').unwrap_or(body);
        lines.push((at, body));
        at += piece.len();
    }
    let plain: Vec<&str> = lines.iter().map(|&(_, line)| line).collect();

    let mut fence = false;
    for index in 0..lines.len() {
        let (start, line) = lines[index];
        if comments_tail_starts_at(&plain, index, fence) {
            if let Some(end) = comments_tail_end(input.len(), &lines, index + 1) {
                let from = if input[..start].ends_with("\r\n\r\n") {
                    start - 4
                } else if input[..start].ends_with("\n\n") {
                    start - 2
                } else {
                    start
                };
                return Some((from, end));
            }
        }
        if md_section::toggles_fence(line) {
            fence = !fence;
        }
    }
    None
}

/// Конец ленты: последняя запись идёт до конца входа или до пустой строки
/// перед H2. Состояние блока кода не наследуется от предыдущего коммента.
fn comments_tail_end(len: usize, lines: &[(usize, &str)], from: usize) -> Option<usize> {
    let mut index = from;
    let mut found = false;
    while entry_starts_at(lines, index) {
        found = true;
        if let Some(end) = scan_entry(lines, index + 2) {
            return Some(end);
        }
        index += 2;
        while index < lines.len() && !entry_starts_at(lines, index) {
            index += 1;
        }
    }
    if found {
        Some(len)
    } else {
        None
    }
}

/// Тело записи заканчивается на пустой строке перед H2 вне блока кода.
fn scan_entry(lines: &[(usize, &str)], from: usize) -> Option<usize> {
    let mut fence = false;
    for index in from..lines.len() {
        let line = lines[index].1;
        if section_starts_at(lines, index, fence) {
            return Some(lines[index].0);
        }
        if entry_starts_at(lines, index) {
            return None;
        }
        if md_section::toggles_fence(line) {
            fence = !fence;
        }
    }
    None
}

fn entry_starts_at(lines: &[(usize, &str)], index: usize) -> bool {
    index + 1 < lines.len() && lines[index].1 == "---" && is_comment_stamp(lines[index + 1].1)
}

fn section_starts_at(lines: &[(usize, &str)], index: usize, fence: bool) -> bool {
    index + 1 < lines.len()
        && !fence
        && lines[index].1.is_empty()
        && lines[index + 1].1.starts_with("## ")
}

/// Штамп коммента рендера: `YYYY-MM-DDTHH:MM:SSZ` (UTC).
fn is_comment_stamp(line: &str) -> bool {
    // Рендер карточки (#2270) дописывает «  comment_id: <N>», а #2399 —
    // «  channel: <имя>» и «  actor: <роль>» после метки — штамп остаётся
    // первым токеном строки; суффикс обязан держаться этой грамматики
    // (группы «  метка: значение» через двойной пробел).
    let mut parts = line.split("  ");
    let stamp = parts.next().unwrap_or_default();
    let suffix_ok = parts.all(|group| {
        let Some((label, value)) = group.split_once(": ") else {
            return false;
        };
        !value.is_empty()
            && !value.contains(' ')
            && match label {
                "comment_id" => value.bytes().all(|b| b.is_ascii_digit()),
                "channel" | "actor" => true,
                _ => false,
            }
    });
    let line = if suffix_ok { stamp } else { line };
    let bytes = line.as_bytes();
    if bytes.len() != 20 {
        return false;
    }
    let separators = matches!(
        (bytes[4], bytes[7], bytes[10], bytes[13], bytes[16], bytes[19]),
        (b'-', b'-', b'T', b':', b':', b'Z')
    );
    if !separators {
        return false;
    }
    [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18]
        .iter()
        .all(|&i| bytes[i].is_ascii_digit())
}
