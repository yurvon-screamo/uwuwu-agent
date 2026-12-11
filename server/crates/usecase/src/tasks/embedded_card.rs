//! Детектор вставки композитной карточки `task_get` (#2149, инстанс
//! #1798). Здесь собраны срез ведущей обёртки и хвоста, расчёт номера
//! строки, формирование места отказа и рецепт — в `set_body` остаётся
//! один вызов `clean`.

use super::write::{strip_comments_tail, strip_task_get_header};
use crate::error::{UsecaseError, UsecaseResult};
use crate::tasks::md_section::{heading_of, toggles_fence};

/// Срезает ведущую обёртку и хвостовую ленту, проверяет остаток на след
/// карточки и возвращает чистый контент. Отказ до сети называет секцию,
/// строку исходного ввода и рецепт.
pub(crate) fn clean(input: &str, number: u64) -> UsecaseResult<String> {
    clean_labeled(input, &format!("body of #{number}"))
}

/// Тот же детектор с параметризованной меткой носителя (#2270): у create
/// номера ещё нет — метка «new task body» без номера.
pub(crate) fn clean_labeled(input: &str, label: &str) -> UsecaseResult<String> {
    let no_card = strip_task_get_header(input);
    let no_fm = crate::fm_lite::strip(no_card);
    // Номер строки считается по вводу агента: ведущие обёртки срезаны,
    // но их переводы строк учтены.
    let header_lines = input[..input.len() - no_fm.len()]
        .bytes()
        .filter(|&byte| byte == b'\n')
        .count();
    let stripped = strip_comments_tail(no_fm);
    if let Some((line, section)) = signature(&stripped, header_lines) {
        let place = match section {
            Some(name) => format!("section «{name}», line {line}"),
            None => format!("line {line}"),
        };
        return Err(refusal_labeled(label, &place));
    }
    Ok(stripped)
}

/// След вставленной карточки внутри контента: fm-шапка с ключами рендера
/// либо маркер ленты комментов на верхнем уровне, вне код-фенсов.
/// Возврат: номер строки с единицы (с учётом срезанных ведущих обёрток)
/// и ближайший h2 как секция находки — без ATX-префикса.
pub(crate) fn signature(content: &str, line_offset: usize) -> Option<(usize, Option<String>)> {
    let lines: Vec<&str> = content.lines().collect();
    let mut fence = false;
    let mut section = None;
    for (index, line) in lines.iter().enumerate() {
        let bare = line.trim_end_matches('\r');
        if toggles_fence(bare) {
            fence = !fence;
            continue;
        }
        if fence {
            continue;
        }
        // Нормализованный текст заголовка — тот же, по которому `md_section`
        // матчит секцию: без ATX-префикса, двойных пробелов и `^block-id`.
        if let Some((level, text)) = heading_of(bare) {
            if level == 2 {
                section = Some(text);
            }
        }
        let fm_card = bare == "--- fm ---" && fm_card_keys_follow(&lines, index);
        let comments_card = bare.starts_with("--- comments (latest") && bare.ends_with(") ---");
        if fm_card || comments_card {
            return Some((index + 1 + line_offset, section));
        }
    }
    None
}

/// Ключи рендера под маркером `--- fm ---`: три якоря, общие всем формам
/// карточки, включая легаси (ADR-065, ADR-109). Частичная или посторонняя
/// fm-шапка («--- fm ---» в прозе задачи про сам гард) карточкой не считается.
fn fm_card_keys_follow(lines: &[&str], marker: usize) -> bool {
    const KEYS: [&str; 3] = ["branch: ", "pr: ", "body_hash: "];
    let mut found = [false; 3];
    for line in lines.iter().skip(marker + 1).take(16) {
        let bare = line.trim_end_matches('\r');
        if bare.is_empty() || bare.starts_with('#') || bare == "--- fm ---" {
            break;
        }
        for (index, key) in KEYS.iter().enumerate() {
            if bare.starts_with(key) {
                found[index] = true;
            }
        }
    }
    found.iter().all(|seen| *seen)
}

/// Отказ с местом находки и рецептом (ADR-065: отказ учит контракт):
/// вычистить вставленный фрагмент, повторить запись; легитимную цитату
/// обернуть в код-фенс. Метка носителя готова у вызывающего: «body of #N»
/// у записи существующей строки, «new task body» у create (#2270).
pub(crate) fn refusal_labeled(label: &str, place: &str) -> UsecaseError {
    UsecaseError::Board(format!(
        "{label}: write refused — a pasted task_get card (fm header / comments tail) \
         is embedded at {place} outside a code fence; remove the pasted fragment and repeat the \
         write; a legitimate quote belongs inside a ``` fence"
    ))
}
