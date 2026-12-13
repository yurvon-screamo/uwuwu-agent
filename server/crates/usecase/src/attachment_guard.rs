//! Гард заявленного вложения без URL (#2114): имя файла — не носитель.
//! Тело говорит «скриншот приложен (image-….png)», но не несёт http(s)-URL —
//! доказательство утрачено, а ревью постановки засчитывает снимок по имени
//! файла. Правило в AGENTS.md доказанно не сработало: гард переносит его из
//! опыта в write-path (канон «правило в доке — не барьер для агента»).
//! Чистый предикат в usecase — по образцу fm_guard и slug_guard. Проводка —
//! tasks::write: create, set_body (секционный путь через него) и comment.
//! Триггер узкий: шаблон интейка `image-<8 hex>.png`, глагол заявления
//! (любая форма от семи основ — `прилож/прилаг/прикладыв/прикреп/влож/
//! вкладыв/attach`, включая возвратные частицы, 1–2-е лицо, имперфектив
//! и деепричастие, кроме причастий на `-енный/-ённый` — принятый ложный
//! пропуск; отглагольные существительные отсекаются по маркеру `ен+и/н`,
//! а не по полному списку падежей, с нормализацией «ё» в «е») или метка
//! с двоеточием: `скриншот:`, `screenshot:`, `attachment:`, `attachments:`.
//! Метки `скрин:`, `снимок:` и `вложение:` исключены: тексты о доках пишут
//! «Снимок: docs/ui-main.png устарел» и «Скрин: … устарел» — это обсуждение.
//! Существительные без двоеточия не триггеры ни в одной падежной форме,
//! включая архаичное «вложенье»: «вложения/вложений/приложения/приложении»
//! проходят; границы слова исключают подстрочное «вложен» внутри «вложение».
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
             upload the file with attachment_put and move its eternal URL next to the claim \
             in the body (a link in another section does not count; verify the URL with a GET \
             from the shell — 200 and PNG magic; blob_put with its presigned URL remains \
             the legacy fallback); if the \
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
/// шаблон интейка `image-<8 hex>.png`, глагол заявления от зафиксированных
/// основ (любая форма: лицо, число, время, возвратная частица; отглагольные
/// существительные отсекаются по суффиксу) либо метки с двоеточием:
/// `скриншот:`, `screenshot:`, `attachment:`. Метки `скрин:`, `снимок:`,
/// `вложение:` и существительные без двоеточия не триггеры: обсуждение файла
/// в доке, тесте или репозитории проходит — контроль ложных отказов.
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

/// Глагол заявления классом, а не перечислением окончаний: любое слово от
/// основы заявления считается глаголом, если после основы есть буква и нет
/// маркера отглагольного существительного. Маркер структурный: причастная
/// основа `ен/лен` плюс `и` или `н` (`ение/ения/ений/ению/ении/енный/
/// енность`) либо `ани/атель/ment` — так все косвенные падежи закрываются
/// одним правилом, а не перечислением падежных окончаний. Глагольные формы
/// `ен+а/о/ы`, лица, времена, возвратные частицы и деепричастие `ая`
/// остаются заявлениями.
const VERB_STEMS: [&str; 7] = [
    "прилож",
    "прилаг",
    "прикладыв",
    "прикреп",
    "влож",
    "вкладыв",
    "attach",
];
/// Маркеры отглагольных существительных/прилагательных после основы.
/// `ени`/`енн` и `лени`/`ленн` покрывают все падежи: ение, ения, ений,
/// ению, ении, енный, енность, ление, ления…; `ень` — архаичное «вложенье»;
/// `ани` — прикладывание; `атель` — прилагательное; `ment` — attachment.
/// Деепричастие `ая` намеренно не маркер: «прилагая» — глагол.
/// Сравнение идёт по нормализованной форме (ё → е), поэтому «прикреплённый»
/// проходит наравне с «вложенный».
const NOUN_MARKERS: [&str; 8] = ["ени", "енн", "лени", "ленн", "ень", "ани", "атель", "ment"];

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

/// Всё, что начинается с основы буквой и не несёт маркер существительного,
/// — форма глагола заявления (все лица, числа, времена, возвратность).
/// «Ё» нормализуется в «е»: одна грамматическая форма не зависит от написания.
fn has_verb_ending(rest: &str) -> bool {
    let normalized = rest.replace('ё', "е");
    normalized
        .chars()
        .next()
        .is_some_and(|c| c.is_alphanumeric())
        && !NOUN_MARKERS
            .iter()
            .any(|marker| normalized.starts_with(marker))
}

/// Метки с двоеточием — заявление: `Скриншот:`, `Screenshot:`, `Attachment:`,
/// `Attachments:` (множественное число добавлено). `Скрин:` исключён наравне
/// с `Снимок:`/`Вложение:`: в текстах о доках сокращение означает то же
/// обсуждение («Скрин: … устарел — обновить»).
fn has_claim_label(before: &str, after: &str) -> bool {
    const LABELS: [&str; 4] = ["скриншот", "screenshot", "attachment", "attachments"];
    LABELS.iter().any(|label| {
        let with_colon = format!("{label}:");
        contains_label(before, &with_colon) || contains_label(after, &with_colon)
    })
}

/// Метка с двоеточием (#2270, п. 11): правая граница слова после `:` не
/// требуется — путь после двоеточия начинается буквой
/// (`Attachment:out/report.png`). Левая граница — как у слова.
fn contains_label(text: &str, label: &str) -> bool {
    text.match_indices(label).any(|(at, _)| {
        text[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric())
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
            // Common пятого круга: возвратная частица, лица, имперфектив
            "Скриншот прилагается к задаче (out/report.png)\n",
            "Скриншоты прилагаются ниже: out/report.png\n",
            "Скрин прикрепляется к задаче: out/report.png\n",
            "Скрины прикрепятся к задаче: out/report.png\n",
            "Скрин приложится позже: out/report.png\n",
            "Скриншоты приложатся позже: out/report.png\n",
            "Приложу картинку позже: out/report.png\n",
            "Приложим картинки позже: out/report.png\n",
            "Приложите картинку к задаче: out/report.png\n",
            "Приложишь картинку позже: out/report.png\n",
            "Прикладываю картинку: out/report.png\n",
            "Вкладываю скрин в отчёт: out/report.png\n",
            // Low шестого круга: деепричастие не отсекается маркером
            "Прилагая скрин: out/report.png\n",
        ] {
            assert!(claims_attachment_without_url(body), "тело: {body}");
        }
    }

    #[test]
    fn claim_label_with_colon_is_refused() {
        // Метки с двоеточием — заявление; скрин:/снимок:/вложение: намеренно нет
        for body in [
            "Скриншот: screen.png\n",
            "Screenshot: screen.png\n",
            "Attachment: out/report.png\n",
            "Attachments: out/report.png\n",
        ] {
            assert!(claims_attachment_without_url(body), "тело: {body}");
        }
    }

    /// #2270 (п. 11): метка с двоеточием без пробела — путь начинается
    /// буквой, правая граница слова после «:» не требуется.
    #[test]
    fn claim_label_without_space_after_colon_is_refused() {
        for body in [
            "Attachment:out/report.png\n",
            "Attachments:out/report.png\n",
            "Скриншот:out/report.png\n",
            "Screenshot:out/report.png\n",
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
            // Low четвёртого/пятого круга: `снимок:` и `скрин:` — обсуждение,
            // а не заявление. Accepted false negative: без глагола метка
            // «Скрин: out/report.png» гард не ловит (пин ниже).
            "Снимок: docs/ui-main.png устарел — обновить\n",
            "Скрин: docs/ui-main.png устарел — обновить\n",
            "Скрин: out/report.png\n",
            // Common шестого круга: косвенные падежи «вложение/приложение»
            // — существительные, а не глаголы; ни один не должен отказываться
            "## Вложения\n\nout/report.png\n",
            "Список вложений: out/report.png\n",
            "Вложения задачи: screen-final.png\n",
            "Приложения падают: ui/login.png\n",
            "Баг в приложении: out/report.png\n",
            "Приложению нужен снимок: docs/ui-main.png\n",
            "Прикрепления в README: docs/ui-main.png\n",
            // Common седьмого круга: «ё» нормализуется в маркере
            "Прикреплённый к README снимок docs/ui-main.png устарел — обновить\n",
            // Low: архаичная форма и принятый false negative на причастиях
            "Вложенье снимка в README: docs/ui-main.png\n",
            "Приложенный к задаче снимок: screen-final.png\n",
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
