//! Гард заявленного вложения без URL (#2114): имя файла — не носитель.
//! Тело говорит «скриншот приложен (image-….png)», но не несёт http(s)-URL —
//! доказательство утрачено, а ревью постановки засчитывает снимок по имени
//! файла. Правило в AGENTS.md доказанно не сработало: гард переносит его из
//! опыта в write-path (канон «правило в доке — не барьер для агента»).
//! Чистый предикат в usecase — по образцу fm_guard и slug_guard. Проводка —
//! tasks::write: create, set_body (секционный путь через него) и comment.
//! Триггер узкий: шаблон интейка `image-<8 hex>.png`, глагол заявления
//! (основа + окончание, все числа и времена) или одна из меток с двоеточием:
//! `скриншот:`, `screenshot:`, `скрин:`, `attachment:` — рядом с именем файла.
//! Метки `снимок:` и `вложение:` исключены: тексты о доках пишут
//! «Снимок: docs/ui-main.png устарел» — это обсуждение, не заявление.
//! Существительные без двоеточия триггерами не являются: тексты о доках,
//! README и kittest-снимках заявлений не делают; подстрочное совпадение
//! «вложен» внутри «вложение» исключено границами слова.
//! URL считается только рядом (окно 96 символов); имя внутри http(s)-URL —
//! часть ссылки, а не заявление.

use crate::error::{UsecaseError, UsecaseResult};

/// Отказ до записи с рецептом (ADR-065): отказ учит контракт, молчаливый
/// стрип маскировал бы потерю навсегда. Ни одной мутации носителя к моменту
/// вызова: create — до create_issue, set_body — до replace_body.
pub(crate) fn guard(body: &str) -> UsecaseResult<()> {
    if claims_attachment_without_url(body) {
        return Err(UsecaseError::Board(
            "attachment claim without a URL nearby — a file name is not a carrier: no http(s) \
             URL within about 96 characters of the claim means the screenshot cannot be checked; \
             upload the file with blob_put, GET the receipt URL (200 and PNG magic), move that URL \
             next to the claim in the body (a link in another section does not count); if the \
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
/// шаблон интейка `image-<8 hex>.png`, глагол заявления классом основ
/// и окончаний (все числа и времена) либо метки с двоеточием: `скриншот:`,
/// `screenshot:`, `скрин:`, `attachment:`. Метки `снимок:`/`вложение:` и
/// существительные без двоеточия не триггеры: обсуждение файла в доке,
/// тесте или репозитории проходит — контроль ложных отказов.
/// URL — буквально в окне 96 символов до/после имени (не где угодно в теле):
/// ссылка непосредственно перед заявлением тоже снимает гард — проксимити
/// интент не различает, это принятый остаточный обход. Имя внутри http(s)-URL
/// (пресайн blob_put/GET) не считается заявлением.
pub(crate) fn claims_attachment_without_url(body: &str) -> bool {
    for (dot, _) in body.match_indices('.') {
        let Some((start, end)) = image_filename_at(body, dot) else {
            continue;
        };
        // имя внутри http(s)-URL — часть ссылки, даже если схема дальше окна
        if in_url_token(body, start, end) {
            continue;
        }
        // «рядом» — окно по 96 символов до и после имени: заявление в той
        // же строке ловится, упоминание файла в другой секции — нет.
        let before = window_before(body, start);
        let after = window_after(body, end);
        let lower_before = before.to_lowercase();
        let lower_after = after.to_lowercase();
        // честная потеря снимает только то заявление, рядом с которым стоит
        if is_honest_loss(&lower_before, &lower_after) {
            continue;
        }
        // URL рядом с вложением — носитель; GET-сверка остаётся за ревью
        if has_url(&before) || has_url(&after) {
            continue;
        }
        if is_intake_image_name(&body[start..end]) {
            return true;
        }
        if has_claim_word(&lower_before, &lower_after)
            || has_claim_label(&lower_before, &lower_after)
        {
            return true;
        }
    }
    false
}

/// Глагол заявления классом, а не перечислением словоформ: основа плюс
/// допустимое окончание. Так покрываются множественное число и будущее время
/// («приложены», «прикрепят», «вложат») без следующего круга дописывания.
/// Границы слова не пускают подстрочные совпадения внутри «вложение/
/// приложение/вложенный» — ложных отказов на текстах о доках.
const VERB_STEMS: [&str; 5] = ["прилож", "прилаг", "прикреп", "влож", "attach"];
const VERB_ENDINGS: [&str; 27] = [
    "ен", "ена", "ено", "ены", "ил", "ила", "или", "ит", "ат", "ят", "аю", "ают", "ал", "ала",
    "али", "лен", "лена", "лено", "лены", "лён", "ляю", "ляют", "ить", "ать", "ed", "es", "ing",
];

fn has_claim_word(before: &str, after: &str) -> bool {
    VERB_STEMS
        .iter()
        .any(|stem| verb_stem_in(before, stem) || verb_stem_in(after, stem))
}

fn verb_stem_in(text: &str, stem: &str) -> bool {
    text.match_indices(stem).any(|(at, _)| {
        text[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric())
            && has_verb_ending(&text[at + stem.len()..])
    })
}

fn has_verb_ending(rest: &str) -> bool {
    VERB_ENDINGS.iter().any(|end| {
        rest.strip_prefix(end)
            .is_some_and(|tail| tail.chars().next().is_none_or(|c| !c.is_alphanumeric()))
    })
}

/// Метки с двоеточием — заявление: `Скриншот:`, `Screenshot:`, `Скрин:`,
/// `Attachment:`. `Снимок:`/`Вложение:` намеренно исключены: в текстах о
/// доках это обсуждение («Снимок: docs/ui-main.png устарел — обновить»).
fn has_claim_label(before: &str, after: &str) -> bool {
    const LABELS: [&str; 4] = ["скриншот", "screenshot", "скрин", "attachment"];
    LABELS.iter().any(|label| {
        let with_colon = format!("{label}:");
        contains_word(before, &with_colon) || contains_word(after, &with_colon)
    })
}

/// Оба написания («ё» и «е») — рядовая форма одного и того же смысла.
fn is_honest_loss(before: &str, after: &str) -> bool {
    const PHRASES: [&str; 2] = ["снимок не сохранён", "снимок не сохранен"];
    PHRASES
        .iter()
        .any(|phrase| before.contains(phrase) || after.contains(phrase))
}

/// Имя внутри http(s)-URL — не заявление: пресайн из blob_put/GET может быть
/// длинным, схема `https://` выпадает из окна до имени, поэтому смотрим на
/// весь токен ссылки (границы — пробел или кавычка/скобка/бэктик), а не на
/// окно. Возвращает true, если токен несёт http(s)-схему.
fn in_url_token(body: &str, start: usize, end: usize) -> bool {
    let is_edge = |c: char| {
        c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '<' | '>' | '"' | '\'' | '`')
    };
    let from = body[..start]
        .char_indices()
        .rev()
        .find(|(_, c)| is_edge(*c))
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    let to = body[end..]
        .char_indices()
        .find(|(_, c)| is_edge(*c))
        .map(|(i, _)| end + i)
        .unwrap_or(body.len());
    has_url(&body[from..to])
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

/// Границы слова: «вложен» внутри «вложение/вложенный/вложенность» не считается
/// заявлениями, равно как «приложен» внутри «приложение». Алфавитно-цифровой
/// символ — по Unicode, кириллица в границах не ломает матч.
fn contains_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        before.is_none_or(|c| !c.is_alphanumeric()) && after.is_none_or(|c| !c.is_alphanumeric())
    })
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
    fn claim_verb_next_to_image_filename_is_refused() {
        for body in [
            "Скриншот приложен: screen-final.png\n",
            "Прилагаю:SCREEN.PNG\n",
            "Прикрепляю скрин: out/report.png\n",
            "Screenshot attached — assets/pic.jpeg\n",
            "Скриншот: приложен к задаче (`image-27fb40c0.png`)\n",
            // Common третьего круга: совершенный вид — та же форма заявления
            "Прикрепил скрин: out/report.png\n",
            "Скрин прикреплён: out/report.png\n",
            "Скриншот вложил в задачу: screen.png\n",
            "Скрин приложила: shot.png\n",
            // Common четвёртого круга: класс основ+окончаний, не список форм
            "Файлы приложены: out/report.png\n",
            "Скрины прикреплены ниже: out/report.png\n",
            "Скриншоты вложены в задачу: screen.png\n",
            "Скриншоты приложат позже: out/report.png\n",
            "Файлы прикрепят к задаче: out/report.png\n",
            "Скриншоты вложат в отчёт: screen.png\n",
        ] {
            assert!(claims_attachment_without_url(body), "тело: {body}");
        }
    }

    #[test]
    fn claim_label_with_colon_is_refused() {
        // Метки с двоеточием — заявление; снимок:/вложение: намеренно нет
        for body in [
            "Скриншот: screen.png\n",
            "Screenshot: screen.png\n",
            "Скрин: out/report.png\n",
            "Attachment: out/report.png\n",
        ] {
            assert!(claims_attachment_without_url(body), "тело: {body}");
        }
    }

    #[test]
    fn filename_without_claim_is_kept() {
        for body in [
            "Обсуждаем файл assets/screen-final.png в репозитории.\n",
            "В репозитории лежит screen-final.png, он не доказательство.\n",
            // Существительные без двоеточия — не заявление; подстрочное
            // совпадение «вложен» в «вложение/приложение» тоже не заявление.
            "Скриншот-тест пишет out/step-1.png, сравниваем побайтово\n",
            "Скриншот в README (docs/ui-main.png) устарел — обновить\n",
            "Приложение пишет kittest-снимок ui/login.png\n",
            "Вложенный в README снимок docs/ui-main.png устарел\n",
            "Вложение docs/ui-main.png в README устарело\n",
            // Low четвёртого круга: `снимок:` не метка заявления
            "Снимок: docs/ui-main.png устарел — обновить\n",
        ] {
            assert!(!claims_attachment_without_url(body), "тело: {body}");
        }
    }

    #[test]
    fn filename_inside_presigned_url_is_not_a_claim() {
        // схема https:// дальше 96 символов до имени — решается по токену URL
        let url = "https://uwuwu-blobs-long-bucket-name.tigrisstorage.example/blobs/uwuwu/1/a1b2c3d4-image-27fb40c0.png";
        assert!(!claims_attachment_without_url(&format!(
            "Ссылка на снимок: {url}\n"
        )));
        assert!(!claims_attachment_without_url(&format!(
            "![скрин]({url})\n"
        )));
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
        // «е» вместо «ё» — рядовая форма того же честного заявления
        assert!(!claims_attachment_without_url(
            "Скриншот приложен (скрин.png), снимок не сохранен\n"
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
