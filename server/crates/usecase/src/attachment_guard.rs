//! Гард заявленного вложения без URL (#2114): имя файла — не носитель.
//! Тело говорит «скриншот приложен (image-….png)», но не несёт http(s)-URL —
//! доказательство утрачено, а ревью постановки засчитывает снимок по имени
//! файла. Правило в AGENTS.md доказанно не сработало: гард переносит его из
//! опыта в write-path (канон «правило в доке — не барьер для агента»).
//! Чистый предикат в usecase — по образцу fm_guard и slug_guard. Проводка —
//! tasks::write: create, set_body (секционный путь через него) и comment.

use crate::error::{UsecaseError, UsecaseResult};

/// Отказ до записи с рецептом (ADR-065): отказ учит контракт, молчаливый
/// стрип маскировал бы потерю навсегда. Ни одной мутации носителя к моменту
/// вызова: create — до create_issue, set_body — до replace_body.
pub(crate) fn guard(body: &str) -> UsecaseResult<()> {
    if claims_attachment_without_url(body) {
        return Err(UsecaseError::Board(
            "attachment claim without a URL — a file name is not a carrier: no http(s) URL in \
             the body means the screenshot cannot be checked; upload the file with blob_put, \
             GET the receipt URL (200 and PNG magic), then put that URL in the body; if the \
             screenshot is lost, say «снимок не сохранён» honestly. No write was performed"
                .into(),
        ));
    }
    Ok(())
}

/// Тело заявляет вложение именем файла-картинки, и рядом с этим именем нет
/// ни URL, ни честной строки «снимок не сохранён». Доказательство только URL,
/// проверенный GET: blob_get подписывает отсутствующий объект в течение TTL,
/// «есть URL» само по себе доказательством не становится. Узкий триггер:
/// шаблон интейка `image-<8 hex>.png` либо слово заявления рядом с именем
/// файла. Обсуждение файла без заявления проходит — контроль ложных отказов.
/// Посторонняя ссылка (PR, issue, цитата) в другом месте тела гард НЕ снимает:
/// носитель должен быть рядом с заявлением, иначе доминирующая форма агентского
/// тела «… PR: https://…» обходила бы барьер.
pub(crate) fn claims_attachment_without_url(body: &str) -> bool {
    const CLAIM_WORDS: [&str; 8] = [
        "приложен",
        "приложена",
        "приложено",
        "прилагаю",
        "вложен",
        "вложение",
        "attached",
        "скриншот",
    ];
    const LOSS_PHRASE: &str = "снимок не сохранён";
    for (dot, _) in body.match_indices('.') {
        let Some((start, end)) = image_filename_at(body, dot) else {
            continue;
        };
        // «рядом» — окно по 96 символов до и после имени: заявление в той
        // же строке ловится, упоминание файла в другой секции — нет.
        let before = window_before(body, start);
        let after = window_after(body, end);
        let lower_before = before.to_lowercase();
        let lower_after = after.to_lowercase();
        // честная потеря снимает только то заявление, рядом с которым стоит;
        // фраза в другом месте тела не прикрывает второе вложение без URL
        if lower_before.contains(LOSS_PHRASE) || lower_after.contains(LOSS_PHRASE) {
            continue;
        }
        // URL рядом с вложением — носитель; GET-сверка остаётся за ревью
        if has_url(&before) || has_url(&after) {
            continue;
        }
        if is_intake_image_name(&body[start..end]) {
            return true;
        }
        if CLAIM_WORDS
            .iter()
            .any(|word| lower_before.contains(word) || lower_after.contains(word))
        {
            return true;
        }
    }
    false
}

/// Окно в 96 символов до и после имени файла (границы по символам,
/// не по байтам — кириллица в теле не сдвигает окно).
fn window_before(body: &str, at: usize) -> String {
    body[..at]
        .chars()
        .rev()
        .take(WINDOW_CHARS)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

fn window_after(body: &str, at: usize) -> String {
    body[at..].chars().take(WINDOW_CHARS).collect()
}

fn has_url(window: &str) -> bool {
    window.contains("http://") || window.contains("https://")
}

const WINDOW_CHARS: usize = 96;

/// Имя файла-картинки с точкой в `dot`: границы имени и расширения.
/// Расширение — полное, после имени не продолжается (не `x.png.bak`);
/// префикс имени — любые алфавитно-цифровые символы (включая кириллицу),
/// дефис, подчёркивание и точка: `скрин.png`, `скрин-final.png` и
/// `screen-final.png` ловятся одинаково.
fn image_filename_at(body: &str, dot: usize) -> Option<(usize, usize)> {
    let rest = &body[dot + 1..];
    let ext = ["png", "jpg", "jpeg", "gif", "webp", "bmp"]
        .iter()
        .find(|ext| {
            rest.get(..ext.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(ext))
        })?;
    let end = dot + 1 + ext.len();
    if body[end..]
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return None;
    }
    let mut start = dot;
    for (i, c) in body[..dot].char_indices().rev() {
        if c.is_alphanumeric() || matches!(c, '_' | '-' | '.') {
            start = i;
        } else {
            break;
        }
    }
    (start < dot).then_some((start, end))
}

/// Ровно шаблон интейка: `image-` + восемь hex + `.png` (без заявления
/// словом — самый узкий и самый надёжный признак потерянного доказательства).
fn is_intake_image_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some(hex) = lower
        .strip_prefix("image-")
        .and_then(|rest| rest.strip_suffix(".png"))
    else {
        return false;
    };
    hex.len() == 8 && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intake_filename_alone_is_refused() {
        assert!(claims_attachment_without_url(
            "## Постановка\n\n`image-27fb40c0.png`\n"
        ));
        // только восемь hex и только .png — шаблон узкий
        assert!(!claims_attachment_without_url("файл image-abc.png"));
        assert!(!claims_attachment_without_url("файл image-27fb40c0.jpg"));
    }

    #[test]
    fn claim_word_next_to_image_filename_is_refused() {
        for body in [
            "Скриншот приложен: screen-final.png\n",
            "Вложение:SCREEN.PNG\n",
            "Screenshot attached — assets/pic.jpeg\n",
            "Скриншот: приложен к задаче (`image-27fb40c0.png`)\n",
        ] {
            assert!(claims_attachment_without_url(body), "тело: {body}");
        }
    }

    #[test]
    fn filename_without_claim_is_kept() {
        for body in [
            "Обсуждаем файл assets/screen-final.png в репозитории.\n",
            "В репозитории лежит screen-final.png, он не доказательство.\n",
        ] {
            assert!(!claims_attachment_without_url(body), "тело: {body}");
        }
    }

    #[test]
    fn cyrillic_filename_with_claim_is_refused() {
        for body in [
            "Скриншот приложен (скрин.png)\n",
            "Скриншот приложен: скрин-final.png\n",
            "Скриншот приложен: screen-final.png\n",
        ] {
            assert!(claims_attachment_without_url(body), "тело: {body}");
        }
        // имя без заявления всё ещё проходит
        assert!(!claims_attachment_without_url(
            "В репозитории лежит скрин.png, он не доказательство.\n"
        ));
    }

    #[test]
    fn honest_loss_is_kept_only_next_to_its_claim() {
        assert!(!claims_attachment_without_url(
            "Снимок не сохранён, доказательств нет.\n"
        ));
        assert!(!claims_attachment_without_url(
            "Скриншот приложен (image-27fb40c0.png), но снимок не сохранён.\n"
        ));
        // честная фраза при одном заявлении не прикрывает другое в другой части тела
        let body = format!(
            "Скриншот приложен (image-27fb40c0.png), но снимок не сохранён.\n\n\
             ## Отчёт\n\n{}\n\nСкриншот приложен: screen-final.png\n",
            "x".repeat(120)
        );
        assert!(
            claims_attachment_without_url(&body),
            "второе заявление: {body}"
        );
    }

    #[test]
    fn url_near_claim_closes_both_triggers() {
        for body in [
            "Скриншот приложен: image-27fb40c0.png\nhttp://host/x.png\n",
            "Screenshot attached (screen-final.png) — https://host/y.png\n",
        ] {
            assert!(!claims_attachment_without_url(body), "тело: {body}");
        }
    }

    #[test]
    fn unrelated_url_does_not_hide_a_claim() {
        // доминирующая форма агентского тела: заявление без URL + ссылка на PR
        // в другом месте — ссылка не доказательство вложения
        let body = format!(
            "Скриншот приложен: image-27fb40c0.png\n\n## Отчёт\n\n{}\n\nPR: https://github.com/o/r/pull/1\n",
            "x".repeat(120)
        );
        assert!(
            claims_attachment_without_url(&body),
            "посторонний URL: {body}"
        );
    }

    #[test]
    fn refusal_carries_the_recipe() {
        let err = guard("Скриншот приложен: image-27fb40c0.png").unwrap_err();
        let text = err.to_string();
        assert!(text.contains("blob_put"), "рецепт: {text}");
        assert!(text.contains("GET"), "GET-сверка: {text}");
        assert!(
            text.contains("снимок не сохранён"),
            "честная строка: {text}"
        );
        assert!(text.contains("No write was performed"), "no-write: {text}");
    }
}
