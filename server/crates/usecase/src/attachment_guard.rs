//! Гард заявленного вложения без URL (#2114): имя файла — не носитель.
//! Тело говорит «скриншот приложен (image-….png)», но не несёт http(s)-URL —
//! доказательство утрачено, а ревью постановки засчитывает снимок по имени
//! файла. Правило в AGENTS.md доказанно не сработало: гард переносит его из
//! опыта в write-path (канон «правило в доке — не барьер для агента»).
//! Чистый предикат в usecase, как fm_guard и slug_guard: Проводка —
//! tasks::write (create и set_body, секционный путь через set_body).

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

/// Тело заявляет вложение именем файла-картинки и не несёт http(s)-URL.
/// Доказательство только URL, проверенный GET: blob_get подписывает
/// отсутствующий объект в течение TTL, «есть URL» само по себе доказательством
/// не становится. Узкий триггер: шаблон интейка `image-<8 hex>.png` либо слово
/// заявления рядом с именем файла. Обсуждение файла без заявления и честная
/// потеря («снимок не сохранён») проходят — контроли от ложных отказов.
pub(crate) fn claims_attachment_without_url(body: &str) -> bool {
    if body.contains("http://") || body.contains("https://") {
        return false;
    }
    if body.to_lowercase().contains("снимок не сохранён") {
        return false;
    }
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
    for (dot, _) in body.match_indices('.') {
        let Some((start, end)) = image_filename_at(body, dot) else {
            continue;
        };
        if is_intake_image_name(&body[start..end]) {
            return true;
        }
        // «рядом» — окно по 96 символов до и после имени: заявление в той
        // же строке ловится, упоминание файла в другой секции — нет.
        let before: String = body[..start]
            .chars()
            .rev()
            .take(96)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let after: String = body[end..].chars().take(96).collect();
        let before = before.to_lowercase();
        let after = after.to_lowercase();
        if CLAIM_WORDS
            .iter()
            .any(|word| before.contains(word) || after.contains(word))
        {
            return true;
        }
    }
    false
}

/// Имя файла-картинки с точкой в `dot`: границы имени и расширения.
/// Расширение — полное, после имени не продолжается (не `x.png.bak`);
/// префикс имени — ascii-символы пути/файла, кириллица в имени не режет
/// границу (`скрин.png` и `screen-final.png` оба ловятся).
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
        if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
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
    fn honest_loss_is_kept() {
        assert!(!claims_attachment_without_url(
            "Снимок не сохранён, доказательств нет.\n"
        ));
    }

    #[test]
    fn url_in_body_closes_both_triggers() {
        for body in [
            "Скриншот приложен: image-27fb40c0.png\nhttp://host/x.png\n",
            "Screenshot attached (screen-final.png) — https://host/y.png\n",
        ] {
            assert!(!claims_attachment_without_url(body), "тело: {body}");
        }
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
