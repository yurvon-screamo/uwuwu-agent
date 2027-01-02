//! Текстовые пины поверхности MCP (#1167, допокрытие тестировщика):
//! армы вне тест-покрытия tools_tests.rs (task_create/task_edit/task_list/
//! task_get/docs_*/search/session_export + ветка unknown диспетчера).
//! Рефакторинг #1167 переносил тела байт-в-байт; пины держат наблюдаемые
//! тексты отказов и ответов, чтобы дрейф вернуть нечем. Пробы через живой
//! диспетчер на MemoryHub — без GitHub, как в tools_tests.rs.

use super::test_support::{blob_usecase, blob_usecase_missing, mcp_call, tool_hub, StubCronState};
use super::tools::ToolHub;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// ToolHub фабрики test_support: MemoryHub как вики (docs_* армы пинов
/// читают живой носитель) + memory-blob.
fn hub() -> Arc<ToolHub> {
    let (tools, _memory) = tool_hub(
        Arc::new(crate::mockhub::MemoryHub::from_env()),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    tools
}

/// Живой вызов диспетчера: Ok — текст контента, Err — текст отказа.
/// docs_write без явного base_hash получает пустой (ожидание отсутствующего
/// дока, #3149) — пины формы отказов не про предусловие.
async fn call(tools: &ToolHub, name: &str, args: Value) -> Result<String, String> {
    let mut args = args;
    if name == "docs_write" {
        if let Some(obj) = args.as_object_mut() {
            obj.entry("base_hash".to_string())
                .or_insert_with(|| Value::String(String::new()));
        }
    }
    let msg = json!({ "params": { "name": name, "arguments": args } });
    match tools.call(&msg).await {
        Ok(v) => Ok(v[0]["text"].as_str().unwrap_or_default().to_string()),
        Err(e) => Err(e),
    }
}

/// Значение `lastmod` из живой шапки: штамп времени динамический, сравнение
/// полного блоба строится по прочитанному значению.
fn lastmod_value(md: &str) -> Option<&str> {
    md.lines().find_map(|line| line.strip_prefix("lastmod: "))
}

/// Баг-пин дрейфа ревью-раунда 1 (H-1): множественное «обязательны»
/// из require_args не должно подменять мастерский текст tuла search.
#[tokio::test]
async fn search_without_query_keeps_master_error_text() {
    let tools = hub();
    let err = call(&tools, "search", json!({})).await.expect_err("отказ");
    assert_eq!(err, "query is required");
}

#[tokio::test]
async fn docs_append_requires_slug_and_line() {
    let tools = hub();
    let err = call(&tools, "docs_append", json!({}))
        .await
        .expect_err("отказ");
    assert_eq!(err, "slug and line are required");
}

/// Гард append-семантики docs_append (#1353): дописывание сохраняет
/// тело существующего дока (fm + контент), строка — в конец. Сид несёт
/// fm явно (#1444: вход с fm пишется дословно — append-пин фиксирует
/// append-семантику на fm-доке).
#[tokio::test]
async fn docs_append_keeps_body_of_existing_doc() {
    let tools = hub();
    let slug = "Experience/devops/Опыт (srv, #1248)";
    let seeded = "---\ntitle: Опыт (srv, #1248)\ndate: 2026-11-19\n---\n\nстрока A\n";
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": seeded }),
    )
    .await
    .expect("write");
    let answer = call(
        &tools,
        "docs_append",
        json!({ "slug": slug, "line": "строка B" }),
    )
    .await
    .expect("append");
    assert!(
        answer.contains("appended to") && answer.contains("lines in the doc: 8"),
        "ответ append без факта операции: {answer}"
    );
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    // #2154: fm-шапка без lastmod получает штамп момента записи; тело
    // (включая завершающий перенос) и все прежние ключи — байт в байт.
    let stamp = lastmod_value(&stored).expect("lastmod добавлен");
    assert_eq!(
        stored,
        format!("---\ntitle: Опыт (srv, #1248)\ndate: 2026-11-19\nlastmod: {stamp}\n---\n\nстрока A\nстрока B\n")
    );
}

/// #1986: тул-путь `docs_append` отделяет заголовок пустой строкой.
/// Проверка идёт через мок-хаб, но дубль делит с продом одну
/// append-конкатенацию — старая семантика здесь больше не маскируется.
#[tokio::test]
async fn docs_append_separates_heading_from_previous_body() {
    let tools = hub();
    let slug = "Experience/devops/Опыт (append-separator)";
    let seeded =
        "---\ntitle: Опыт (append-separator)\ndate: 2026-11-19\n---\n\n## Старый раздел\n\n- пункт\n";
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": seeded }),
    )
    .await
    .expect("write");
    call(
        &tools,
        "docs_append",
        json!({ "slug": slug, "line": "## Новый раздел" }),
    )
    .await
    .expect("append");
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    let stamp = lastmod_value(&stored).expect("lastmod добавлен");
    let with_stamp = seeded.replace(
        "date: 2026-11-19\n---",
        &format!("date: 2026-11-19\nlastmod: {stamp}\n---"),
    );
    assert_eq!(stored, format!("{with_stamp}\n## Новый раздел\n"));
}

/// #2332: многострочный блок одним вызовом пишется дословно — fence и
/// внутренние пустые строки без изменений, квитанция считает строки
/// результата, разделитель действует только на стыке.
#[tokio::test]
async fn docs_append_multiline_block_with_fence_is_verbatim() {
    let wiki = Arc::new(CountingWiki::new());
    let (tools, _) = tool_hub(
        wiki.clone(),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let slug = "Experience/devops/Блок fence (#2332)";
    let seeded = "# Журнал\n\n- пункт\n";
    uwuwu_usecase::WikiRepo::write_doc(wiki.as_ref(), slug, seeded, "seed")
        .await
        .expect("seed verbatim");
    let block = "## Новый раздел\n\nабзац\n\n```rust\nfn x() {}\n\n- внутри fence\n```";
    let answer = call(
        &tools,
        "docs_append",
        json!({ "slug": slug, "line": block }),
    )
    .await
    .expect("append block");
    assert!(
        answer.contains("lines in the doc: 13"),
        "квитанция без числа строк блока: {answer}"
    );
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert_eq!(
        stored,
        "# Журнал\n\n- пункт\n\n## Новый раздел\n\nабзац\n\n```rust\nfn x() {}\n\n- внутри fence\n```\n"
    );
}

/// #2332: пустой и пробельный блок — громкий отказ append-empty без
/// записи: содержимое дока байт-в-байт прежнее, включая буквальный
/// fm-штамп lastmod сида.
#[tokio::test]
async fn docs_append_refuses_empty_block_without_writing() {
    let wiki = Arc::new(CountingWiki::new());
    let (tools, _) = tool_hub(
        wiki.clone(),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let slug = "Experience/devops/Пустой блок (#2332)";
    let seeded = "---\ntitle: Журнал\nlastmod: 2026-11-16T04:00:00+09:00\n---\n\n# Журнал\n\nпервая запись\n";
    uwuwu_usecase::WikiRepo::write_doc(wiki.as_ref(), slug, seeded, "seed")
        .await
        .expect("seed verbatim");
    for line in ["", "  \n\t \n"] {
        let err = call(&tools, "docs_append", json!({ "slug": slug, "line": line }))
            .await
            .expect_err("отказ пустого блока");
        assert_eq!(
            err,
            "refused: append-empty — line is empty or whitespace-only; nothing was written"
        );
        let stored = call(&tools, "docs_read", json!({ "slug": slug }))
            .await
            .expect("read");
        assert_eq!(stored, seeded, "док изменён отказом пустого блока");
        assert_eq!(
            lastmod_value(&stored),
            Some("2026-11-16T04:00:00+09:00"),
            "fm-штамп lastmod тронут отказом пустого блока"
        );
    }
}

/// #2332 (Low-1 ревью результата): slug пустой строкой проверяется
/// раньше гарда append-empty при любом line и получает
/// empty_slug_error; отсутствующий ключ slug — прежний combined
/// текст (пин пустого вызова выше).
#[tokio::test]
async fn docs_append_empty_slug_string_precedes_append_empty_guard() {
    let tools = hub();
    for line in ["", "строка"] {
        let err = call(&tools, "docs_append", json!({ "slug": "", "line": line }))
            .await
            .expect_err("отказ пустого slug");
        assert_eq!(err, "slug is required (nothing left after sanitization)");
    }
}

/// #2332: пустой блок проверяется до писателя — по отсутствующему slug
/// ответ append-empty, а не append-nonexistent; гард стоит также до
/// cron-гарда снесённого журнала. Файл при этом не создаётся.
#[tokio::test]
async fn docs_append_empty_block_precedes_missing_and_cron_refusals() {
    let tools = hub();
    let slug = "Experience/platform/нет-дока-2332";
    let err = call(
        &tools,
        "docs_append",
        json!({ "slug": slug, "line": "   " }),
    )
    .await
    .expect_err("отказ пустого блока");
    assert_eq!(
        err,
        "refused: append-empty — line is empty or whitespace-only; nothing was written"
    );
    assert!(
        call(&tools, "docs_read", json!({ "slug": slug }))
            .await
            .is_err(),
        "пустой append создал файл"
    );
    let cron_err = call(
        &tools,
        "docs_append",
        json!({
            "slug": "cron/Loop-надёжность-конвейера/Журнал",
            "line": ""
        }),
    )
    .await
    .expect_err("отказ пустого блока на cron-slug");
    assert_eq!(
        cron_err,
        "refused: append-empty — line is empty or whitespace-only; nothing was written"
    );
}

/// #2332 (тестировщик): блок с завершающим переносом на тул-слое стоит
/// дословно — после него завершающая пустая строка, квитанция считает
/// строки результата как есть (нормализация хвоста запрещена планом).
#[tokio::test]
async fn docs_append_block_with_trailing_newline_is_verbatim_at_tool_layer() {
    let wiki = Arc::new(CountingWiki::new());
    let (tools, _) = tool_hub(
        wiki.clone(),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let slug = "Experience/devops/Блок с хвостом (#2332)";
    uwuwu_usecase::WikiRepo::write_doc(wiki.as_ref(), slug, "# Журнал\n", "seed")
        .await
        .expect("seed verbatim");
    let answer = call(
        &tools,
        "docs_append",
        json!({ "slug": slug, "line": "строка B\nстрока C\n" }),
    )
    .await
    .expect("append block");
    assert!(
        answer.contains("lines in the doc: 4"),
        "квитанция без числа строк результата: {answer}"
    );
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert_eq!(stored, "# Журнал\nстрока B\nстрока C\n\n");
}

/// #2332 (тестировщик): CRLF внутри блока и на его хвосте не
/// нормализуются на тул-слое; хвост — CRLF плюс добавленный LF.
#[tokio::test]
async fn docs_append_crlf_block_is_verbatim_at_tool_layer() {
    let wiki = Arc::new(CountingWiki::new());
    let (tools, _) = tool_hub(
        wiki.clone(),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let slug = "Experience/devops/Блок CRLF (#2332)";
    uwuwu_usecase::WikiRepo::write_doc(wiki.as_ref(), slug, "# Журнал\n", "seed")
        .await
        .expect("seed verbatim");
    let answer = call(
        &tools,
        "docs_append",
        json!({ "slug": slug, "line": "строка B\r\nстрока C\r\n" }),
    )
    .await
    .expect("append block");
    assert!(
        answer.contains("lines in the doc: 4"),
        "квитанция без числа строк результата: {answer}"
    );
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert_eq!(stored, "# Журнал\nстрока B\r\nстрока C\r\n\n");
}

/// #2332 (тестировщик): многострочный блок без ведущего заголовка
/// остаётся смежным с предыдущей строкой дока (пункт списка не
/// разрывается пустой строкой), внутренние строки дословны.
#[tokio::test]
async fn docs_append_multiline_block_without_heading_stays_adjacent() {
    let wiki = Arc::new(CountingWiki::new());
    let (tools, _) = tool_hub(
        wiki.clone(),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let slug = "Experience/devops/Блок смежно (#2332)";
    uwuwu_usecase::WikiRepo::write_doc(wiki.as_ref(), slug, "# Журнал\n\n- пункт\n", "seed")
        .await
        .expect("seed verbatim");
    call(
        &tools,
        "docs_append",
        json!({ "slug": slug, "line": "абзац\n- второй" }),
    )
    .await
    .expect("append block");
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert_eq!(stored, "# Журнал\n\n- пункт\nабзац\n- второй\n");
}

/// #2332 (тестировщик): отсутствующий ключ line, нестроковый line
/// (число, null) и отсутствующий slug получают прежний combined
/// отказ присутствия — не append-empty и не молчаливую запись;
/// док при этом неизменен.
#[tokio::test]
async fn docs_append_missing_or_nonstring_line_keys_are_refused_without_writing() {
    let wiki = Arc::new(CountingWiki::new());
    let (tools, _) = tool_hub(
        wiki.clone(),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let slug = "Experience/devops/Кривые аргументы (#2332)";
    let seeded = "# Журнал\n";
    uwuwu_usecase::WikiRepo::write_doc(wiki.as_ref(), slug, seeded, "seed")
        .await
        .expect("seed verbatim");
    for args in [
        json!({ "slug": slug }),
        json!({ "slug": slug, "line": 123 }),
        json!({ "slug": slug, "line": null }),
        json!({ "line": "строка" }),
    ] {
        let err = call(&tools, "docs_append", args)
            .await
            .expect_err("отказ кривого аргумента");
        assert_eq!(err, "slug and line are required");
    }
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert_eq!(stored, seeded, "док изменён отказом кривого аргумента");
}

/// #2332 (тестировщик): блок, начинающийся с пробельной строки, но
/// несущий содержимое, гард не режет: ведущие пробелы и пустая
/// строка внутри блока стоят дословно.
#[tokio::test]
async fn docs_append_block_with_leading_whitespace_line_and_content_is_verbatim() {
    let wiki = Arc::new(CountingWiki::new());
    let (tools, _) = tool_hub(
        wiki.clone(),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let slug = "Experience/devops/Блок с отступом (#2332)";
    uwuwu_usecase::WikiRepo::write_doc(wiki.as_ref(), slug, "# Журнал\n", "seed")
        .await
        .expect("seed verbatim");
    call(
        &tools,
        "docs_append",
        json!({ "slug": slug, "line": "  \nреальный текст" }),
    )
    .await
    .expect("append block");
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert_eq!(stored, "# Журнал\n  \nреальный текст\n");
}

/// #2154 — третья ветка записи дока: `docs_append` освежает `lastmod`
/// моментом записи, остальные ключи fm и тело — байт в байт.
#[tokio::test]
async fn docs_append_refreshes_lastmod_and_keeps_other_bytes() {
    let tools = hub();
    let slug = "Experience/devops/Журнал lastmod";
    let seeded = "---\ntitle: Журнал\ndate: 2026-11-16T04:00:00+09:00\nlastmod: 2026-11-16T04:00:00+09:00\n---\n\n# Журнал\n\nпервая запись\n";
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": seeded }),
    )
    .await
    .expect("seed");

    let answer = call(
        &tools,
        "docs_append",
        json!({ "slug": slug, "line": "вторая запись" }),
    )
    .await
    .expect("append");

    assert!(
        answer.contains("lastmod refreshed"),
        "ветка освежения не названа в ответе: {answer}"
    );
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    let stamp = lastmod_value(&stored).expect("lastmod");
    assert_ne!(
        stamp, "2026-11-16T04:00:00+09:00",
        "lastmod не сдвинут: {stored}"
    );
    assert_eq!(
        stored,
        format!("---\ntitle: Журнал\ndate: 2026-11-16T04:00:00+09:00\nlastmod: {stamp}\n---\n\n# Журнал\n\nпервая запись\nвторая запись\n")
    );
}

/// #2154: fm без ключа lastmod получает его последней строкой блока —
/// та же логика, что у ветки Carried `docs_write`.
#[tokio::test]
async fn docs_append_adds_lastmod_to_fm_without_it() {
    let tools = hub();
    let slug = "Experience/devops/Журнал без lastmod";
    let seeded = "---\ntitle: Журнал\ndate: 2026-11-16\n---\n\nпервая запись\n";
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": seeded }),
    )
    .await
    .expect("seed");

    let answer = call(
        &tools,
        "docs_append",
        json!({ "slug": slug, "line": "вторая запись" }),
    )
    .await
    .expect("append");
    assert!(
        answer.contains("lastmod refreshed"),
        "ветка освежения не названа в ответе: {answer}"
    );

    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    let stamp = lastmod_value(&stored).expect("lastmod");
    assert_eq!(
        stored,
        format!("---\ntitle: Журнал\ndate: 2026-11-16\nlastmod: {stamp}\n---\n\nпервая запись\nвторая запись\n")
    );
}

/// #2154: док без fm не обрастает шапкой — аппенд пишет строку, квитанция
/// честно называет, что lastmod не обновлялся.
#[tokio::test]
async fn docs_append_without_fm_does_not_invent_header() {
    // сид мимо docs_write: его Created-ветка сама добавила бы шапку
    let wiki = Arc::new(CountingWiki::new());
    let (tools, _) = tool_hub(
        wiki.clone(),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let slug = "Experience/devops/Журнал без fm";
    let seeded = "# Журнал\n\nпервая запись\n";
    uwuwu_usecase::WikiRepo::write_doc(wiki.as_ref(), slug, seeded, "seed")
        .await
        .expect("seed verbatim");

    let answer = call(
        &tools,
        "docs_append",
        json!({ "slug": slug, "line": "вторая запись" }),
    )
    .await
    .expect("append");
    assert!(
        answer.contains("no fm header") && answer.contains("lastmod not refreshed"),
        "пропуск обновления не назван в ответе: {answer}"
    );
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert_eq!(stored, format!("{seeded}вторая запись\n"));
}

/// #2154: нечитаемый fm-блок не блокирует аппенд; квитанция называет
/// причину, по которой lastmod не тронут.
#[tokio::test]
async fn docs_append_with_unreadable_fm_still_writes_line() {
    // сид мимо docs_write: fm-гвард заменил бы битый блок на канонический
    let wiki = Arc::new(CountingWiki::new());
    let (tools, _) = tool_hub(
        wiki.clone(),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let slug = "Experience/devops/Журнал с битым fm";
    let seeded = "---\nзаголовок без key-value\n---\n\nпервая запись\n";
    uwuwu_usecase::WikiRepo::write_doc(wiki.as_ref(), slug, seeded, "seed")
        .await
        .expect("seed verbatim");

    let answer = call(
        &tools,
        "docs_append",
        json!({ "slug": slug, "line": "вторая запись" }),
    )
    .await
    .expect("append");
    assert!(
        answer.contains("fm block unreadable") && answer.contains("lastmod not refreshed"),
        "пропуск обновления не назван в ответе: {answer}"
    );
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert_eq!(stored, format!("{seeded}вторая запись\n"));
}

/// #2839: точечная правка `docs_edit` освежает `lastmod` моментом записи —
/// тот же контракт, что у `docs_append` (#2154); прочие ключи fm и тело
/// (кроме самой правки) — байт в байт. Удаление фрагмента (пустой `new`)
/// освежает так же.
#[tokio::test]
async fn docs_edit_refreshes_lastmod_and_keeps_other_bytes_2839() {
    let tools = hub();
    let slug = "Experience/devops/Док правки lastmod";
    let seeded = "---\ntitle: Журнал\ndate: 2026-11-16T04:00:00+09:00\nlastmod: 2026-11-16T04:00:00+09:00\n---\n\n# Журнал\n\nпервая запись\n";
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": seeded }),
    )
    .await
    .expect("seed");

    let answer = call(
        &tools,
        "docs_edit",
        json!({ "slug": slug, "old": "первая запись", "new": "первая правка" }),
    )
    .await
    .expect("edit");
    assert!(
        answer.contains("; lastmod refreshed"),
        "ветка освежения не названа в квитанции: {answer}"
    );
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    let stamp = lastmod_value(&stored).expect("lastmod");
    assert_ne!(
        stamp, "2026-11-16T04:00:00+09:00",
        "lastmod не сдвинут: {stored}"
    );
    assert_eq!(
        stored,
        format!("---\ntitle: Журнал\ndate: 2026-11-16T04:00:00+09:00\nlastmod: {stamp}\n---\n\n# Журнал\n\nпервая правка\n")
    );

    let answer2 = call(
        &tools,
        "docs_edit",
        json!({ "slug": slug, "old": "первая правка", "new": "" }),
    )
    .await
    .expect("edit-delete");
    assert!(
        answer2.contains("; lastmod refreshed"),
        "удаление фрагмента не освежает lastmod: {answer2}"
    );
}

/// #2839: fm без ключа `lastmod` получает его при точечной правке.
#[tokio::test]
async fn docs_edit_adds_lastmod_to_fm_without_it_2839() {
    let tools = hub();
    let slug = "Experience/devops/Док правки без lastmod";
    let seeded = "---\ntitle: Журнал\ndate: 2026-11-16\n---\n\nпервая запись\n";
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": seeded }),
    )
    .await
    .expect("seed");

    let answer = call(
        &tools,
        "docs_edit",
        json!({ "slug": slug, "old": "первая запись", "new": "первая правка" }),
    )
    .await
    .expect("edit");
    assert!(
        answer.contains("; lastmod refreshed"),
        "ветка освежения не названа в квитанции: {answer}"
    );
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    let stamp = lastmod_value(&stored).expect("lastmod");
    assert_eq!(
        stored,
        format!("---\ntitle: Журнал\ndate: 2026-11-16\nlastmod: {stamp}\n---\n\nпервая правка\n")
    );
}

/// #2839: док без fm не обрастает шапкой при точечной правке; квитанция
/// честно называет, что lastmod не обновлялся.
#[tokio::test]
async fn docs_edit_without_fm_does_not_invent_header_2839() {
    let wiki = Arc::new(CountingWiki::new());
    let (tools, _) = tool_hub(
        wiki.clone(),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let slug = "Experience/devops/Док правки без fm";
    let seeded = "# Журнал\n\nпервая запись\n";
    uwuwu_usecase::WikiRepo::write_doc(wiki.as_ref(), slug, seeded, "seed")
        .await
        .expect("seed verbatim");

    let answer = call(
        &tools,
        "docs_edit",
        json!({ "slug": slug, "old": "первая запись", "new": "первая правка" }),
    )
    .await
    .expect("edit");
    assert!(
        answer.contains("no fm header") && answer.contains("lastmod not refreshed"),
        "пропуск обновления не назван в квитанции: {answer}"
    );
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert_eq!(stored, "# Журнал\n\nпервая правка\n");
}

/// #2839: нечитаемый fm-блок не блокирует точечную правку; квитанция
/// называет причину, по которой lastmod не тронут.
#[tokio::test]
async fn docs_edit_with_unreadable_fm_still_writes_2839() {
    let wiki = Arc::new(CountingWiki::new());
    let (tools, _) = tool_hub(
        wiki.clone(),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let slug = "Experience/devops/Док правки с битым fm";
    let seeded = "---\nзаголовок без key-value\n---\n\nпервая запись\n";
    uwuwu_usecase::WikiRepo::write_doc(wiki.as_ref(), slug, seeded, "seed")
        .await
        .expect("seed verbatim");

    let answer = call(
        &tools,
        "docs_edit",
        json!({ "slug": slug, "old": "первая запись", "new": "первая правка" }),
    )
    .await
    .expect("edit");
    assert!(
        answer.contains("fm block unreadable") && answer.contains("lastmod not refreshed"),
        "пропуск обновления не назван в квитанции: {answer}"
    );
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert_eq!(
        stored,
        "---\nзаголовок без key-value\n---\n\nпервая правка\n"
    );
}

/// #2839: замена всех вхождений (`replace_all`) освежает `lastmod` так же.
#[tokio::test]
async fn docs_edit_replace_all_refreshes_lastmod_2839() {
    let tools = hub();
    let slug = "Experience/devops/Док правки replace_all";
    let seeded = "---\ntitle: Журнал\nlastmod: 2026-11-16T04:00:00+09:00\n---\n\nзапись\nзапись\n";
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": seeded }),
    )
    .await
    .expect("seed");

    let answer = call(
        &tools,
        "docs_edit",
        json!({ "slug": slug, "old": "запись", "new": "правка", "replace_all": true }),
    )
    .await
    .expect("edit");
    assert!(
        answer.contains("; lastmod refreshed"),
        "replace_all не освежает lastmod: {answer}"
    );
}

/// Слаг-гард (#1613, развилка Б): append на несуществующем доке —
/// громкий отказ append-nonexistent со строкой-лекарством; файл не
/// создаётся (класс «ловится только docs_ls после записи» умер).
#[tokio::test]
async fn docs_append_refuses_missing_doc_with_creation_hint() {
    let tools = hub();
    let slug = "Experience/platform/нет-дока";
    let err = call(
        &tools,
        "docs_append",
        json!({ "slug": slug, "line": "строка" }),
    )
    .await
    .expect_err("отказ");
    assert!(
        err.contains("append-nonexistent"),
        "ветка не названа в отказе: {err}"
    );
    assert!(
        err.contains("create it via docs_write"),
        "лекарство не названо в отказе: {err}"
    );
    let read = call(&tools, "docs_read", json!({ "slug": slug })).await;
    assert!(read.is_err(), "append создал файл: {read:?}");
}

/// Append по пути-суффиксу живой статьи: отказ называет кандидата
/// (suffix_candidates), файл-сирота не создаётся.
#[tokio::test]
async fn docs_append_refuses_suffix_of_live_article_with_candidate() {
    let tools = hub();
    let live_slug = "Experience/cli/статья";
    call(
        &tools,
        "docs_write",
        json!({ "slug": live_slug, "content": "# статья\n" }),
    )
    .await
    .expect("seed");
    let err = call(
        &tools,
        "docs_append",
        json!({ "slug": "cli/статья", "line": "строка" }),
    )
    .await
    .expect_err("отказ");
    assert!(
        err.contains("append-nonexistent"),
        "ветка не названа в отказе: {err}"
    );
    assert!(
        err.contains(live_slug),
        "кандидат не назван в отказе: {err}"
    );
    let read = call(&tools, "docs_read", json!({ "slug": "cli/статья" })).await;
    assert!(read.is_err(), "append создал файл-сироту: {read:?}");
}

/// Миграция слага (#2722): префикс сменился, имя файла сохранено —
/// отказы append/edit-nonexistent называют живой слаг redirect-кандидатом
/// по последнему сегменту; дубль-призрак по старому слагу не создаётся.
#[tokio::test]
async fn docs_missing_refusals_name_migrated_candidate_by_last_segment() {
    let tools = hub();
    let live_slug = "Projects/uwuwu/мигрировавшая2722";
    let old_slug = "Experience/cli/мигрировавшая2722";
    call(
        &tools,
        "docs_write",
        json!({ "slug": live_slug, "content": "# статья\n" }),
    )
    .await
    .expect("seed");
    let err = call(
        &tools,
        "docs_append",
        json!({ "slug": old_slug, "line": "строка" }),
    )
    .await
    .expect_err("отказ append");
    assert!(
        err.contains("append-nonexistent"),
        "ветка не названа в отказе: {err}"
    );
    assert!(
        err.contains(&format!("possibly migrated: {live_slug}")),
        "redirect-кандидат не назван в отказе: {err}"
    );
    let err = call(
        &tools,
        "docs_edit",
        json!({ "slug": old_slug, "old": "a", "new": "b" }),
    )
    .await
    .expect_err("отказ edit");
    assert!(
        err.contains("edit-nonexistent"),
        "ветка не названа в отказе: {err}"
    );
    assert!(
        err.contains(&format!("possibly migrated: {live_slug}")),
        "redirect-кандидат не назван в отказе: {err}"
    );
    let read = call(&tools, "docs_read", json!({ "slug": old_slug })).await;
    assert!(
        read.is_err(),
        "отказ создал дубль-призрак по старому слагу: {read:?}"
    );
}

/// #2270 (п. 4): docs_edit правит фрагмент через checked-путь; соседние
/// разделы целы (регресс #2241); нет якоря / множественный якорь / no-op —
/// отказы без записи; квитанция несёт счётчики и хеши до/после.
#[tokio::test]
async fn docs_edit_fragment_roundtrip_and_refusals() {
    let tools = hub();
    let slug = "Experience/platform/Правка2270";
    call(
        &tools,
        "docs_write",
        json!({
            "slug": slug,
            "content": "# Док\n\n## Раздел А\n\nстарый фрагмент\n\n## Раздел Б\n\nне трогать\n\nповтор\n\nповтор\n"
        }),
    )
    .await
    .expect("seed");
    let receipt = call(
        &tools,
        "docs_edit",
        json!({ "slug": slug, "old": "старый фрагмент", "new": "новый фрагмент" }),
    )
    .await
    .expect("edit");
    assert!(receipt.contains("replacements: 1"), "квитанция: {receipt}");
    assert!(receipt.contains("doc_hash "), "хеши в квитанции: {receipt}");
    // #2839: после хэша квитанция может нести fm-хвост (`; lastmod …`) —
    // хэш берётся первым токеном после стрелки.
    let after_hash = receipt
        .split("doc_hash ")
        .nth(1)
        .and_then(|s| s.split("→").nth(1))
        .and_then(|s| s.split_whitespace().next().map(|t| t.trim_end_matches(';')))
        .unwrap_or_default()
        .to_string();
    assert_eq!(after_hash.len(), 40, "doc_hash после — 40 hex: {receipt}");
    let doc = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert!(doc.contains("новый фрагмент"), "фрагмент заменён: {doc}");
    assert!(
        doc.contains("## Раздел Б\n\nне трогать"),
        "соседний раздел цел (#2241): {doc}"
    );
    // Нет якоря — отказ с doc_hash, без записи.
    let err = call(
        &tools,
        "docs_edit",
        json!({ "slug": slug, "old": "отсутствует", "new": "x" }),
    )
    .await
    .expect_err("нет якоря");
    assert!(err.contains("anchor-not-found"), "ветка: {err}");
    // Множественный якорь без replace_all — отказ с номерами строк.
    let err = call(
        &tools,
        "docs_edit",
        json!({ "slug": slug, "old": "повтор", "new": "x" }),
    )
    .await
    .expect_err("множественный якорь");
    assert!(
        err.contains("anchor-multi") && err.contains("lines"),
        "ветка и строки: {err}"
    );
    // replace_all проходит.
    let receipt = call(
        &tools,
        "docs_edit",
        json!({ "slug": slug, "old": "повтор", "new": "x", "replace_all": true }),
    )
    .await
    .expect("replace_all");
    assert!(receipt.contains("replacements: 2"), "квитанция: {receipt}");
    // no-op — отказ (NFT-1).
    let err = call(
        &tools,
        "docs_edit",
        json!({ "slug": slug, "old": "новый фрагмент", "new": "новый фрагмент" }),
    )
    .await
    .expect_err("no-op");
    assert!(err.contains("no-op"), "ветка: {err}");
    // Пустой old — отказ; отсутствующий new — отказ; пустой new удаляет.
    let err = call(
        &tools,
        "docs_edit",
        json!({ "slug": slug, "old": "", "new": "x" }),
    )
    .await
    .expect_err("пустой old");
    assert!(err.contains("old is required"), "ветка: {err}");
    let err = call(&tools, "docs_edit", json!({ "slug": slug, "old": "новый" }))
        .await
        .expect_err("нет new");
    assert!(err.contains("new is required"), "ветка: {err}");
    call(
        &tools,
        "docs_edit",
        json!({ "slug": slug, "old": "новый фрагмент\n\n", "new": "" }),
    )
    .await
    .expect("удаление пустым new");
    // Отсутствующий док — отказ с веткой и лекарством.
    let err = call(
        &tools,
        "docs_edit",
        json!({ "slug": "Experience/platform/нет-2270", "old": "a", "new": "b" }),
    )
    .await
    .expect_err("нет дока");
    assert!(
        err.contains("edit-nonexistent") && err.contains("create it via docs_write"),
        "ветка и лекарство: {err}"
    );
}

/// #2614: docs_insert_row выдаёт ID атомарно на носителе стенда; явный
/// номер и чужой класс — отказы до записи; дифф-гард ловит дубль на
/// docs_edit/docs_append/docs_write, предсуществующий дубль не блокирует.
#[tokio::test]
async fn docs_insert_row_issues_id_and_duplicate_guards_refuse() {
    let tools = hub();
    let slug = "Experience/platform/Insert2614";
    let seed = "# Спека\n\n| ID | Рамка |\n|---|---|\n\
                | UC-1 | а |\n| UC-2 | б |\n| NFT-5 | в |\n";
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": seed }),
    )
    .await
    .expect("seed");
    let receipt = call(
        &tools,
        "docs_insert_row",
        json!({
            "slug": slug, "anchor": "| UC-2 |", "id_class": "UC",
            "row": "| {id} | новая |"
        }),
    )
    .await
    .expect("insert");
    assert!(receipt.contains("inserted UC-3"), "квитанция: {receipt}");
    assert!(receipt.contains("after line"), "строка якоря: {receipt}");
    let doc = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert!(
        doc.contains("| UC-2 | б |\n| UC-3 | новая |"),
        "строка после якоря: {doc}"
    );
    // Второй вызов тем же якорем — следующий номер, без коллизии.
    let receipt2 = call(
        &tools,
        "docs_insert_row",
        json!({
            "slug": slug, "anchor": "| UC-3 |", "id_class": "UC",
            "row": "| {id} | ещё |"
        }),
    )
    .await
    .expect("insert2");
    assert!(receipt2.contains("inserted UC-4"), "квитанция2: {receipt2}");
    // Явный существующий номер — отказ плейсхолдера, док неизменен.
    let before = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    let err = call(
        &tools,
        "docs_insert_row",
        json!({
            "slug": slug, "anchor": "| UC-4 |", "id_class": "UC",
            "row": "| UC-4 | дубль |"
        }),
    )
    .await
    .expect_err("явный дубль");
    assert!(err.contains("id-placeholder"), "ветка: {err}");
    // Чужой класс — отказ до чтения.
    let err = call(
        &tools,
        "docs_insert_row",
        json!({
            "slug": slug, "anchor": "| UC-4 |", "id_class": "XX",
            "row": "| {id} | дубль |"
        }),
    )
    .await
    .expect_err("чужой класс");
    assert!(err.contains("id-class"), "ветка: {err}");
    // Дифф-гард: docs_edit в существующий ID, docs_append дублем,
    // docs_write полной перезаписью с дублем — все отказы до записи.
    let err = call(
        &tools,
        "docs_edit",
        json!({ "slug": slug, "old": "| UC-4 | ещё |", "new": "| UC-1 | подмена |" }),
    )
    .await
    .expect_err("edit дубль");
    assert!(err.contains("duplicate-id"), "edit ветка: {err}");
    let err = call(
        &tools,
        "docs_append",
        json!({ "slug": slug, "line": "| UC-1 | дубль |" }),
    )
    .await
    .expect_err("append дубль");
    assert!(err.contains("duplicate-id"), "append ветка: {err}");
    let err = call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": format!("{before}| UC-2 | дубль |\n"), "base_hash": format!("{:x}", before.len()) }),
    )
    .await
    .expect_err("write дубль");
    assert!(err.contains("duplicate-id"), "write ветка: {err}");
    // Ни одна из трёх попыток док не тронула.
    let after = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert_eq!(after, before, "отказы не пишут");
}

/// #2614 (тестер): docs_insert_row в несуществующий док — громкий отказ
/// insert-nonexistent с лекарством, док не создаётся молча.
#[tokio::test]
async fn docs_insert_row_refuses_nonexistent_doc() {
    let tools = hub();
    let slug = "Experience/platform/InsertAbsent2614";
    let err = call(
        &tools,
        "docs_insert_row",
        json!({
            "slug": slug, "anchor": "| UC-1 |", "id_class": "UC",
            "row": "| {id} | новая |"
        }),
    )
    .await
    .expect_err("нет дока");
    assert!(
        err.contains("insert-nonexistent") && err.contains("create it via docs_write"),
        "ветка и лекарство: {err}"
    );
    let read = call(&tools, "docs_read", json!({ "slug": slug })).await;
    assert!(read.is_err(), "док не появился: {read:?}");
}

/// #2614 (тестер): якорь — последняя строка дока без завершающего
/// перевода строки: вставка становится новой последней строкой без
/// пустой строки-разрыва (ветка sep-is-empty чистой функции).
#[tokio::test]
async fn docs_insert_row_after_eof_anchor_without_newline() {
    let tools = hub();
    let slug = "Experience/platform/InsertEof2614";
    // Сид адаптером дословно: docs_write мог бы нормализовать хвост.
    uwuwu_usecase::WikiRepo::write_doc(
        tools.wiki.as_ref(),
        slug,
        "# Спека\n\n| UC-1 | а |\n| UC-2 | б |",
        "seed",
    )
    .await
    .expect("seed");
    let receipt = call(
        &tools,
        "docs_insert_row",
        json!({
            "slug": slug, "anchor": "| UC-2 |", "id_class": "UC",
            "row": "| {id} | в |"
        }),
    )
    .await
    .expect("insert");
    assert!(receipt.contains("inserted UC-3"), "квитанция: {receipt}");
    let doc = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert!(
        doc.ends_with("| UC-2 | б |\n| UC-3 | в |"),
        "строка в конец без пустой строки: {doc:?}"
    );
}

/// #2614 (тестер, тест-ревью Common): шаблон с {id} во второй ячейке
/// отказывается веткой IdPlaceholder — ассерт держит тег отказа и точную
/// фразу ветки, а не общую подстроку «first cell» (её несёт и вторая
/// линия RowShape). Снятие условия `at < s` в validate_template тег
/// меняет на row-shape — тест обязан покраснеть.
#[tokio::test]
async fn docs_insert_row_placeholder_in_second_cell_refused() {
    let tools = hub();
    let slug = "Experience/platform/InsertShape2614";
    let seed = "# Спека\n\n| UC-1 | а |\n";
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": seed }),
    )
    .await
    .expect("seed");
    let before = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    let err = call(
        &tools,
        "docs_insert_row",
        json!({
            "slug": slug, "anchor": "| UC-1 |", "id_class": "UC",
            "row": "| текст | {id} |"
        }),
    )
    .await
    .expect_err("плейсхолдер не в первой ячейке");
    assert!(
        err.contains("id-placeholder") && err.contains("must lie inside the first cell"),
        "ветка IdPlaceholder: {err}"
    );
    let after = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert_eq!(after, before, "отказ формы не пишет");
}

/// #2614 (тестер, тест-ревью Low): многострочный шаблон отказывается
/// веткой RowShape до записи, док неизменен. Отдельный тест — падение
/// соседнего концепта не маскирует этот.
#[tokio::test]
async fn docs_insert_row_multiline_template_refused() {
    let tools = hub();
    let slug = "Experience/platform/InsertShapeMl2614";
    let seed = "# Спека\n\n| UC-1 | а |\n";
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": seed }),
    )
    .await
    .expect("seed");
    let before = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    let err = call(
        &tools,
        "docs_insert_row",
        json!({
            "slug": slug, "anchor": "| UC-1 |", "id_class": "UC",
            "row": "| {id} | а |\n| UC-99 | б |"
        }),
    )
    .await
    .expect_err("многострочный шаблон");
    assert!(
        err.contains("row-shape") && err.contains("single line"),
        "ветка RowShape: {err}"
    );
    let after = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert_eq!(after, before, "отказ формы не пишет");
}

/// #2614 (тестер): предсуществующий дубль (данные до гарда) не
/// блокирует правку, не меняющую счёт копий: гард запрещает
/// ухудшение, а не чистку. Сид — адаптером в обход юзкейса записи.
#[tokio::test]
async fn docs_edit_keeping_preexisting_duplicate_count_passes() {
    let tools = hub();
    let slug = "Experience/platform/PreexistingDup2614";
    uwuwu_usecase::WikiRepo::write_doc(
        tools.wiki.as_ref(),
        slug,
        "# Спека\n\n| UC-1 | первая |\n| UC-1 | вторая |\n| UC-2 | б |\n",
        "seed",
    )
    .await
    .expect("seed");
    let answer = call(
        &tools,
        "docs_edit",
        json!({
            "slug": slug,
            "old": "| UC-1 | вторая |",
            "new": "| UC-1 | вторая правка |"
        }),
    )
    .await
    .expect("правка с тем же счётом дубля проходит");
    assert!(answer.contains("edited"), "квитанция: {answer}");
    let doc = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert!(doc.contains("| UC-1 | вторая правка |"), "{doc}");
    assert_eq!(doc.matches("| UC-1 |").count(), 2, "{doc}");
}

/// #2270 (п. 7): секция через content_blob одним вызовом; оба источника —
/// отказ; пустой блоб не чистит секцию.
#[tokio::test]
async fn task_body_section_content_blob_roundtrip() {
    use base64::Engine as _;
    let tools = hub();
    let created = call(
        &tools,
        "task_create",
        json!({
            "title": "пин секции 2270",
            "body": "## Постановка\n\nбыло\n\n## План\n\nстарая секция\n"
        }),
    )
    .await
    .expect("create");
    let number = serde_json::from_str::<Value>(&created).expect("квитанция")["number"]
        .as_u64()
        .expect("number");
    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    let base_hash = card
        .lines()
        .find_map(|l| l.strip_prefix("body_hash: "))
        .expect("body_hash в fm")
        .to_string();
    let put = call(
        &tools,
        "blob_put",
        json!({
            "filename": "section.md",
            "number": number,
            "data_base64": base64::engine::general_purpose::STANDARD.encode("новая секция из блоба\n".as_bytes())
        }),
    )
    .await
    .expect("blob_put");
    let key = put
        .lines()
        .next()
        .and_then(|l| l.strip_prefix("key: "))
        .expect("ключ блоба")
        .to_string();
    // Оба источника — отказ.
    let err = call(
        &tools,
        "task_body_section",
        json!({
            "number": number, "section": "План", "content": "inline",
            "content_blob": key, "base_hash": base_hash
        }),
    )
    .await
    .expect_err("оба источника");
    assert!(err.contains("not both"), "ветка: {err}");
    let receipt = call(
        &tools,
        "task_body_section",
        json!({
            "number": number, "section": "План", "content_blob": key, "base_hash": base_hash
        }),
    )
    .await
    .expect("секция по блобу");
    assert!(
        receipt.contains("section «План» replaced"),
        "квитанция секции: {receipt}"
    );
    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    assert!(
        card.contains("новая секция из блоба"),
        "секция записана: {card}"
    );
}

/// #2270 (пп. 2): дельта тела одним вызовом — блок после карточки,
/// заголовок shown/of, дифф по возрастанию, предшественник окна,
/// earliest recorded только у старейшей правки; без history блока нет.
#[tokio::test]
async fn task_get_history_delta_roundtrip() {
    let tools = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "title": "пин истории 2270", "body": "## Постановка\n\nпервая версия\n" }),
    )
    .await
    .expect("create");
    let number = serde_json::from_str::<Value>(&created).expect("квитанция")["number"]
        .as_u64()
        .expect("number");
    call(
        &tools,
        "task_body",
        json!({ "number": number, "body": "## Постановка\n\nвторая версия\n" }),
    )
    .await
    .expect("body 2");
    call(
        &tools,
        "task_body",
        json!({ "number": number, "body": "## Постановка\n\nтретья версия\n" }),
    )
    .await
    .expect("body 3");
    let plain = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get без history");
    assert!(
        !plain.contains("--- body history ---"),
        "без history блока нет"
    );
    let card = call(
        &tools,
        "task_get",
        json!({ "number": number, "history": true }),
    )
    .await
    .expect("get с history");
    assert!(
        card.contains("--- body history ---\n"),
        "блок истории: {card}"
    );
    assert!(
        card.contains("history: shown 3 of 3 edits; truncated: no"),
        "заголовок: {card}"
    );
    assert!(
        card.contains("(earliest recorded)"),
        "старейшая правка помечена: {card}"
    );
    assert!(
        card.contains("+## Постановка") && card.contains("+первая версия"),
        "earliest — полный после-образ плюсами: {card}"
    );
    assert!(
        card.contains("-первая версия") && card.contains("+вторая версия"),
        "diff соседних образов: {card}"
    );
    // Окно limit=2: truncated yes, предшественник — база первой показанной.
    let windowed = call(
        &tools,
        "task_get",
        json!({ "number": number, "history": true, "limit": 2 }),
    )
    .await
    .expect("get с окном");
    assert!(
        windowed.contains("history: shown 2 of 3 edits; truncated: yes"),
        "окно: {windowed}"
    );
    assert!(
        !windowed.contains("earliest recorded"),
        "у окна предшественник есть: {windowed}"
    );
    assert!(
        windowed.contains("-первая версия") && windowed.contains("+вторая версия"),
        "первая показанная diff'ится от предшественника: {windowed}"
    );
    // limit вне диапазона — отказ с границами.
    let err = call(
        &tools,
        "task_get",
        json!({ "number": number, "history": true, "limit": 51 }),
    )
    .await
    .expect_err("limit 51");
    assert!(err.contains("1..=50"), "границы в отказе: {err}");
}

// --- слаг-гард docs_write (#1613): ветки отказа на достоверно новом доке ---

#[tokio::test]
async fn docs_write_refuses_unknown_root_without_file() {
    // подкласс «уникальная статья в чужом корне» #1219/#1575: хвост не совпал
    let tools = hub();
    let err = call(
        &tools,
        "docs_write",
        json!({ "slug": "cli/уникальная", "content": "# x\n" }),
    )
    .await
    .expect_err("отказ");
    assert!(
        err.contains("root-prefix"),
        "ветка не названа в отказе: {err}"
    );
    assert!(
        err.contains("Experience, Projects, cron, person"),
        "канонический набор корня не назван: {err}"
    );
    let read = call(&tools, "docs_read", json!({ "slug": "cli/уникальная" })).await;
    assert!(read.is_err(), "файл вне структуры создан: {read:?}");
}

#[tokio::test]
async fn docs_write_root_refusal_carries_suffix_candidates() {
    // класс «совпавший тайтл» #1219: кандидат называет живую статью
    let tools = hub();
    let live_slug = "Experience/platform/ops-mechanics";
    call(
        &tools,
        "docs_write",
        json!({ "slug": live_slug, "content": "# om\n" }),
    )
    .await
    .expect("seed");
    let err = call(
        &tools,
        "docs_write",
        json!({ "slug": "platform/ops-mechanics", "content": "# om\n" }),
    )
    .await
    .expect_err("отказ");
    assert!(
        err.contains("root-prefix"),
        "ветка не названа в отказе: {err}"
    );
    assert!(
        err.contains(&format!("suffix candidates: {live_slug}")),
        "кандидаты не названы в отказе: {err}"
    );
    let read = call(
        &tools,
        "docs_read",
        json!({ "slug": "platform/ops-mechanics" }),
    )
    .await;
    assert!(read.is_err(), "файл-двойник создан: {read:?}");
}

#[tokio::test]
async fn docs_write_refuses_single_segment_target() {
    // L-5 р3: файл в корне вики — та же семья «файл рядом с папкой»
    let tools = hub();
    let err = call(
        &tools,
        "docs_write",
        json!({ "slug": "Experience", "content": "# x\n" }),
    )
    .await
    .expect_err("отказ");
    assert!(
        err.contains("root-prefix"),
        "ветка не названа в отказе: {err}"
    );
    let read = call(&tools, "docs_read", json!({ "slug": "Experience" })).await;
    assert!(read.is_err(), "файл в корне вики создан: {read:?}");
}

#[tokio::test]
async fn docs_write_refuses_plain_file_parent() {
    let tools = hub();
    call(
        &tools,
        "docs_write",
        json!({ "slug": "Projects/uwuwu/Design Spec", "content": "# ds\n" }),
    )
    .await
    .expect("seed");
    let err = call(
        &tools,
        "docs_write",
        json!({ "slug": "Projects/uwuwu/Design Spec/док", "content": "# d\n" }),
    )
    .await
    .expect_err("отказ");
    assert!(
        err.contains("parent-collision"),
        "ветка не названа в отказе: {err}"
    );
    assert!(
        err.contains("Projects/uwuwu/Design Spec"),
        "родитель не назван в отказе: {err}"
    );
    let read = call(
        &tools,
        "docs_read",
        json!({ "slug": "Projects/uwuwu/Design Spec/док" }),
    )
    .await;
    assert!(read.is_err(), "файл под файлом создан: {read:?}");
}

#[tokio::test]
async fn docs_write_allows_legacy_stem_parent() {
    // H-1 р1: 20 живых пар «ADR.md + ADR/» — файл и папка одновременно;
    // новый док под легаси-стемом пишется, отказ запрещён. Сеяние пары —
    // ребёнок до файла: иначе ребёнок честно ловит parent-collision
    // (родитель ещё файл без детей).
    let tools = hub();
    call(
        &tools,
        "docs_write",
        json!({ "slug": "Projects/uwuwu/ADR/ADR-001", "content": "# A1\n" }),
    )
    .await
    .expect("seed ребёнка");
    call(
        &tools,
        "docs_write",
        json!({ "slug": "Projects/uwuwu/ADR", "content": "# ADR\n" }),
    )
    .await
    .expect("seed файла");
    let answer = call(
        &tools,
        "docs_write",
        json!({ "slug": "Projects/uwuwu/ADR/ADR-114: Новый", "content": "# A114\n" }),
    )
    .await
    .expect("легаси-стем не должен отказывать");
    assert!(answer.contains("written"), "запись не состоялась: {answer}");
}

#[tokio::test]
async fn docs_write_refuses_suffix_collision_under_canonical_root() {
    // вырожденный класс вложенного корнеимени (SuffixCollision-ветка)
    let tools = hub();
    call(
        &tools,
        "docs_write",
        json!({ "slug": "Experience/Projects/x", "content": "# x\n" }),
    )
    .await
    .expect("seed");
    let err = call(
        &tools,
        "docs_write",
        json!({ "slug": "Projects/x", "content": "# x\n" }),
    )
    .await
    .expect_err("отказ");
    assert!(
        err.contains("suffix-collision"),
        "ветка не названа в отказе: {err}"
    );
    assert!(
        err.contains("Experience/Projects/x"),
        "кандидат не назван в отказе: {err}"
    );
    let read = call(&tools, "docs_read", json!({ "slug": "Projects/x" })).await;
    assert!(read.is_err(), "файл-двойник создан: {read:?}");
}

#[tokio::test]
async fn docs_write_sanitizes_slug_like_docs_read() {
    // C-2 р1: асимметрия read/write закрыта — таргет нормализуется тем
    // же sanitize_slug; двойник x.md.md не рождается
    let tools = hub();
    let answer = call(
        &tools,
        "docs_write",
        json!({ "slug": "docs/Experience/platform/x.md", "content": "# x\n" }),
    )
    .await
    .expect("нормализованный слаг не должен отказывать");
    assert!(
        answer.contains("«Experience/platform/x»"),
        "ответ не называет нормализованный слаг: {answer}"
    );
    let ls = call(&tools, "docs_ls", json!({ "path": "Experience/platform" }))
        .await
        .expect("ls");
    // адрес записи: слаг «x» жив под каноничным префиксом; сырой слаг
    // («docs/Experience/platform/x.md» → docs/docs/…md.md) под ним не виден
    assert!(
        ls.lines().any(|l| l == "Experience/platform/x"),
        "док по нормализованному слагу отсутствует: {ls}"
    );
    assert!(
        !ls.lines().any(|l| l.ends_with(".md")),
        "двойник .md.md создан: {ls}"
    );
}

#[tokio::test]
async fn docs_write_degraded_tree_keeps_root_check_and_flags_skip() {
    // деградационная строка таблицы сбоев: root жив без дерева,
    // parent/suffix пропущены, клоза называет пропуск честно
    let (_serial, _guard, records) = scoped_trap().await;
    let (tools, _) = tool_hub(
        Arc::new(TreeFailingWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let err = call(
        &tools,
        "docs_write",
        json!({ "slug": "cli/x", "content": "# x\n" }),
    )
    .await
    .expect_err("отказ");
    assert!(
        err.contains("root-prefix"),
        "root-проверка не пережила деградацию дерева: {err}"
    );
    let answer = call(
        &tools,
        "docs_write",
        json!({ "slug": "Experience/platform/y", "content": "# y\n" }),
    )
    .await
    .expect("запись в шторм не должна блокироваться");
    assert!(
        answer.contains("collision checks skipped (tree unavailable)"),
        "клоза деградации не названа в ответе: {answer}"
    );
    assert_event(&records.lock().expect("trap lock"), "slug_guard.degraded");
}

/// Вики с мёртвым деревом: list_docs рвётся транспортом (502-шторм,
/// инцидент 22–23.11) — read/write живы; append-таргет мока отсутствует
/// (писатель авторитетен), деградация только коллизий.
struct TreeFailingWiki;
#[async_trait::async_trait]
impl uwuwu_usecase::WikiRepo for TreeFailingWiki {
    async fn doc_shas(&self) -> uwuwu_usecase::UsecaseResult<Vec<(String, String)>> {
        Ok(vec![])
    }
    async fn read_doc(&self, _slug: &str) -> uwuwu_usecase::UsecaseResult<Option<String>> {
        Ok(None)
    }
    async fn list_docs(&self, _prefix: &str) -> uwuwu_usecase::UsecaseResult<Vec<String>> {
        Err(uwuwu_usecase::UsecaseError::Board(
            "wiki transport down: tree".into(),
        ))
    }
    async fn read_doc_with_sha(
        &self,
        slug: &str,
    ) -> uwuwu_usecase::UsecaseResult<Option<uwuwu_usecase::DocSnapshot>> {
        Ok(Some(uwuwu_usecase::DocSnapshot {
            content: "# dead tree\n".into(),
            blob_sha: format!("stub-{slug}"),
        }))
    }
    async fn delete_doc(
        &self,
        _slug: &str,
        _old_blob_sha: &str,
        _message: &str,
    ) -> uwuwu_usecase::UsecaseResult<uwuwu_usecase::DocDeleteCommit> {
        Err(uwuwu_usecase::UsecaseError::PrecheckUnavailable(
            "tree: HTTP 502".into(),
        ))
    }
    async fn write_doc(&self, _: &str, _: &str, _: &str) -> uwuwu_usecase::UsecaseResult<()> {
        Ok(())
    }
    async fn append_doc(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _now: &str,
    ) -> uwuwu_usecase::UsecaseResult<uwuwu_usecase::AppendOutcome> {
        Err(uwuwu_usecase::UsecaseError::AppendMissing(
            "doc does not exist (tree-failing wiki)".into(),
        ))
    }
}

#[tokio::test]
async fn docs_write_existing_doc_skips_tree() {
    // горячий путь write (существующий док): быстрый путь без пробы дерева
    let wiki = Arc::new(CountingWiki::new());
    let (tools, _) = tool_hub(
        wiki.clone(),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    call(
        &tools,
        "docs_write",
        json!({ "slug": "Experience/x", "content": "# x\n" }),
    )
    .await
    .expect("seed");
    wiki.reset_lists();
    let stored = call(&tools, "docs_read", json!({ "slug": "Experience/x" }))
        .await
        .expect("read seeded");
    let answer = call(
        &tools,
        "docs_write",
        json!({ "slug": "Experience/x", "content": "# x2\n", "base_hash": format!("{:x}", stored.len()) }),
    )
    .await
    .expect("write");
    assert!(answer.contains("written"), "запись не состоялась: {answer}");
    assert_eq!(
        wiki.list_calls(),
        0,
        "быстрый путь существующего дока запросил дерево"
    );
}

#[tokio::test]
async fn docs_append_existing_doc_skips_tree() {
    // горячий путь append (живой док): дерево в append не участвует
    let wiki = Arc::new(CountingWiki::new());
    let (tools, _) = tool_hub(
        wiki.clone(),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    call(
        &tools,
        "docs_write",
        json!({ "slug": "Experience/y", "content": "# y\n" }),
    )
    .await
    .expect("seed");
    wiki.reset_lists();
    let answer = call(
        &tools,
        "docs_append",
        json!({ "slug": "Experience/y", "line": "строка" }),
    )
    .await
    .expect("append");
    assert!(
        answer.contains("appended to"),
        "append не состоялся: {answer}"
    );
    assert_eq!(wiki.list_calls(), 0, "горячий путь append запросил дерево");
}

/// Счётчик обращений к дереву вики: пины «дерево не запрашивается» на
/// горячих путях (быстрый путь write существующего, append к живому).
struct CountingWiki {
    inner: crate::mockhub::MemoryHub,
    lists: std::sync::atomic::AtomicUsize,
}

impl CountingWiki {
    fn new() -> Self {
        Self {
            inner: crate::mockhub::MemoryHub::from_env(),
            lists: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn list_calls(&self) -> usize {
        self.lists.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn reset_lists(&self) {
        self.lists.store(0, std::sync::atomic::Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl uwuwu_usecase::WikiRepo for CountingWiki {
    async fn doc_shas(&self) -> uwuwu_usecase::UsecaseResult<Vec<(String, String)>> {
        self.inner.doc_shas().await
    }
    async fn read_doc(&self, slug: &str) -> uwuwu_usecase::UsecaseResult<Option<String>> {
        self.inner.read_doc(slug).await
    }
    async fn read_doc_snapshot(
        &self,
        slug: &str,
    ) -> uwuwu_usecase::UsecaseResult<Option<uwuwu_usecase::DocSnapshot>> {
        self.inner.read_doc_snapshot(slug).await
    }
    async fn read_doc_with_sha(
        &self,
        slug: &str,
    ) -> uwuwu_usecase::UsecaseResult<Option<uwuwu_usecase::DocSnapshot>> {
        self.inner.read_doc_with_sha(slug).await
    }
    async fn write_doc_checked(
        &self,
        slug: &str,
        content: &str,
        message: &str,
        expected_sha: Option<&str>,
    ) -> uwuwu_usecase::UsecaseResult<()> {
        self.inner
            .write_doc_checked(slug, content, message, expected_sha)
            .await
    }
    async fn list_docs(&self, prefix: &str) -> uwuwu_usecase::UsecaseResult<Vec<String>> {
        self.lists.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.list_docs(prefix).await
    }
    async fn write_doc(
        &self,
        slug: &str,
        content: &str,
        message: &str,
    ) -> uwuwu_usecase::UsecaseResult<()> {
        self.inner.write_doc(slug, content, message).await
    }
    async fn append_doc(
        &self,
        slug: &str,
        line: &str,
        message: &str,
        now: &str,
    ) -> uwuwu_usecase::UsecaseResult<uwuwu_usecase::AppendOutcome> {
        self.inner.append_doc(slug, line, message, now).await
    }
}

/// #1576: снесённый журнал крона не воскресает через docs_append —
/// create-on-missing (#1353) превращал удаление носителя в тихую запись.
#[tokio::test]
async fn docs_append_refuses_removed_cron_journal() {
    let tools = hub();
    let slug = "cron/Loop-надёжность-конвейера/Журнал";
    let err = call(
        &tools,
        "docs_append",
        json!({ "slug": slug, "line": "ПРОБА #1576" }),
    )
    .await
    .expect_err("запись в снесённый журнал обязана отказать");
    assert!(
        err.contains("writing refused") && err.contains("#1576"),
        "отказ без причины: {err}"
    );
    let err_read = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect_err("журнал не должен создаться заново");
    assert!(
        err_read.contains("not found"),
        "неожиданный док: {err_read}"
    );
}

/// #1576: тот же запрет для docs_write — slug_guard #1613 разрешает корень
/// `cron`, поэтому снесённый журнал мог создаваться полной перезаписью.
#[tokio::test]
async fn docs_write_refuses_removed_cron_journal() {
    let tools = hub();
    let slug = "cron/Sentry-ночной-просмотр/Журнал";
    let err = call(
        &tools,
        "docs_write",
        json!({
            "slug": slug,
            "content": "---\ntitle: X\ndate: 2026-11-25\n---\nПРОБА #1576",
        }),
    )
    .await
    .expect_err("запись в снесённый журнал обязана отказать");
    assert!(
        err.contains("writing refused") && err.contains("#1576"),
        "отказ без причины: {err}"
    );
    // код-ревью Low-1 (#1576): «отказ до мутации» для docs_write
    // закреплён так же, как для docs_append — гард не должен переехать
    // после write_doc и оставить созданный файл при громком отказе.
    let err_read = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect_err("журнал не должен создаться заново через docs_write");
    assert!(
        err_read.contains("not found"),
        "неожиданный док: {err_read}"
    );
}

/// #2270 (п. 10): валидная CRLF-шапка — Refreshed: квитанция называет
/// обновление lastmod, блок пересобран с LF, тело — байт-в-байт.
#[tokio::test]
async fn docs_append_crlf_header_receipt_names_unreadable_fm() {
    let wiki = Arc::new(CountingWiki::new());
    let (tools, _) = tool_hub(
        wiki.clone(),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let slug = "Experience/devops/Журнал CRLF";
    let seeded = "---\r\ntitle: Журнал\r\nlastmod: 2026-11-16\r\n---\r\nпервая запись\r\n";
    uwuwu_usecase::WikiRepo::write_doc(wiki.as_ref(), slug, seeded, "seed")
        .await
        .expect("seed verbatim");

    let answer = call(
        &tools,
        "docs_append",
        json!({ "slug": slug, "line": "вторая запись" }),
    )
    .await
    .expect("append");
    assert!(
        answer.contains("lastmod refreshed"),
        "CRLF-шапка названа неверно: {answer}"
    );
    assert!(
        !answer.contains("not refreshed"),
        "ложного «не освежена» нет: {answer}"
    );
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert!(
        stored.starts_with("---\ntitle: Журнал\nlastmod: "),
        "блок пересобран с LF: {stored}"
    );
    assert!(
        stored.contains("---\r\nпервая запись\r\nвторая запись\n"),
        "тело сохранено байт-в-байт и строка дописана: {stored}"
    );
}

/// Low-фикс ревью: тематический разрыв в начале документа — не fm,
/// квитанция называет отсутствие шапки, а не «нечитаемый fm».
#[tokio::test]
async fn docs_append_thematic_break_receipt_names_no_header() {
    let wiki = Arc::new(CountingWiki::new());
    let (tools, _) = tool_hub(
        wiki.clone(),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let slug = "Experience/devops/Журнал с разрывом";
    let seeded = "---\n\n# Журнал\n\nпервая запись\n";
    uwuwu_usecase::WikiRepo::write_doc(wiki.as_ref(), slug, seeded, "seed")
        .await
        .expect("seed verbatim");

    let answer = call(
        &tools,
        "docs_append",
        json!({ "slug": slug, "line": "вторая запись" }),
    )
    .await
    .expect("append");
    assert!(
        answer.contains("no fm header") && answer.contains("lastmod not refreshed"),
        "тематический разрыв назван неверно: {answer}"
    );
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert_eq!(stored, format!("{seeded}вторая запись\n"));
}

/// #1576 приёмка на проводе MCP: то, что видит живой агент-писатель —
/// оба мутационных тула вики отвечают isError с текстом гарда, и носитель
/// цел (тем же проводом journal-слаг не читается). Маршрутная интеграция
/// in-memory (роутер + MemoryHub, без сокета), по образцу пина `mcp.rs`
/// `contentless_mutations_refuse_loudly_over_the_wire_and_carrier_survives`.
#[tokio::test]
async fn removed_cron_journal_refuses_loudly_over_mcp_wire() {
    let tools = hub();
    let (gate, token, _oauth_dir) = super::test_support::oauth_gate_and_token().await;
    let state = Arc::new(super::McpState {
        tools,
        oauth: Some(gate),
    });
    let app = super::mcp_router(state);

    for (name, args, slug) in [
        (
            "docs_append",
            json!({"slug": "cron/Loop-надёжность-конвейера/Журнал", "line": "провода"}),
            "cron/Loop-надёжность-конвейера/Журнал",
        ),
        (
            "docs_write",
            json!({
                "slug": "cron/Sentry-ночной-просмотр/Журнал",
                "content": "---\ntitle: X\ndate: 2026-11-25\n---\nпровода",
            }),
            "cron/Sentry-ночной-просмотр/Журнал",
        ),
    ] {
        let answer = mcp_call(&app, &token, name, args).await;
        assert_eq!(
            answer["result"]["isError"],
            Value::Bool(true),
            "{name}: {answer}"
        );
        let text = answer["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default();
        assert!(
            text.contains("writing refused") && text.contains("#1576"),
            "{name}: {text}"
        );
        let read = mcp_call(&app, &token, "docs_read", json!({ "slug": slug })).await;
        assert_eq!(
            read["result"]["isError"],
            Value::Bool(true),
            "журнал создан: {read}"
        );
        let read_text = read["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default();
        assert!(read_text.contains("not found"), "{read_text}");
    }
}

/// #1576 / Common-1 тест-ревью: инвариант развязки конфликта с мастером
/// (#509 normalizes slug на write-путях). Гард обязан смотреть на слаг
/// ПОСЛЕ нормализации: если при развязке `refuse` останется на сыром
/// аргументе, формы `docs/cron/<имя>/Журнал`, с пробелами по краям, с
/// ведущим `/` и с пустым сегментом станут каноническим журналом — пин
/// краснеет чтением канонического слага. На ветке без #509 эти формы
/// пишут по другим путям — пин зелёный и не ловит ложных срабатываний.
#[tokio::test]
async fn normalized_journal_slugs_do_not_recreate_removed_journal() {
    let tools = hub();
    let fm = "---\ntitle: X\ndate: 2026-11-25\n---\nPIN #1576";

    // Чистая форма и .md-вариант отказывают текстом гарда.
    for raw in ["cron/Нормализация/Журнал", "cron/Нормализация/Журнал.md"]
    {
        let err = call(&tools, "docs_write", json!({ "slug": raw, "content": fm }))
            .await
            .expect_err("журнал обязан отказать в любой форме");
        assert!(
            err.contains("writing refused") && err.contains("#1576"),
            "{raw}: {err}"
        );
    }
    let read = call(
        &tools,
        "docs_read",
        json!({ "slug": "cron/Нормализация/Журнал" }),
    )
    .await
    .expect_err("чистая форма создала журнал");
    assert!(read.contains("not found"), "{read}");

    // Нормализуемые формы: сам write может отказать или уйти по другому
    // пути — важен инвариант: канонический журнал не читается.
    for (i, shape) in [
        "docs/cron/{name}/Журнал",
        " cron/{name}/Журнал ",
        "/cron/{name}/Журнал",
        "cron//{name}/Журнал",
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("Нормализация2-{i}");
        let raw = shape.replace("{name}", &name);
        let canonical = format!("cron/{name}/Журнал");
        let _ = call(&tools, "docs_write", json!({ "slug": raw, "content": fm })).await;
        match call(&tools, "docs_read", json!({ "slug": canonical })).await {
            Ok(doc) => panic!("{raw}: канонический журнал создан: {doc}"),
            Err(e) => assert!(e.contains("not found"), "{raw}: {e}"),
        }
    }
}

#[tokio::test]
async fn docs_write_requires_slug_and_content() {
    let tools = hub();
    let err = call(&tools, "docs_write", json!({ "slug": "x/y" }))
        .await
        .expect_err("отказ");
    assert_eq!(err, "slug and content are required");
}

// --- слаг-гард: вырожденные входы и окна источников (Low р1-кода) ---

#[tokio::test]
async fn docs_write_refuses_slug_empty_after_sanitization() {
    // план-ревью р3 L-5: слаг, пустой после санитайза, — отказ входа
    let tools = hub();
    let err = call(
        &tools,
        "docs_write",
        json!({ "slug": "   ", "content": "# x\n" }),
    )
    .await
    .expect_err("отказ");
    assert!(
        err.contains("nothing left after sanitization"),
        "вырожденный слаг не назван: {err}"
    );
}

#[tokio::test]
async fn docs_write_docs_prefixed_foreign_root_refused() {
    // гиркин-сценарий: docs/-форма с неканоничным корнем (санитайз стрипит
    // только ведущий docs/) — отказ root-prefix, не запись
    let tools = hub();
    let err = call(
        &tools,
        "docs_write",
        json!({ "slug": "docs/platform/x", "content": "# x\n" }),
    )
    .await
    .expect_err("отказ");
    assert!(
        err.contains("root-prefix"),
        "ветка не названа в отказе: {err}"
    );
    let read = call(&tools, "docs_read", json!({ "slug": "platform/x" })).await;
    assert!(read.is_err(), "файл вне структуры создан: {read:?}");
}

#[tokio::test]
async fn docs_append_sanitizes_slug_like_docs_read() {
    // нормализация таргета на append: docs/+.md-форма попадает в живой док
    let tools = hub();
    let live_slug = "Experience/platform/x";
    call(
        &tools,
        "docs_write",
        json!({ "slug": live_slug, "content": "# x\n" }),
    )
    .await
    .expect("seed");
    let answer = call(
        &tools,
        "docs_append",
        json!({ "slug": "docs/Experience/platform/x.md", "line": "строка" }),
    )
    .await
    .expect("нормализованный append");
    assert!(
        answer.contains("«Experience/platform/x»"),
        "ответ не называет нормализованный слаг: {answer}"
    );
}

#[tokio::test]
async fn docs_append_degraded_tree_refuses_without_candidates() {
    // строка 4 таблицы сбоев: дерево Err + append на несуществующем —
    // отказ append-nonexistent без кандидатов (отказ-факт от дерева
    // не зависит, писатель авторитетен)
    let (_serial, _guard, records) = scoped_trap().await;
    let (tools, _) = tool_hub(
        Arc::new(TreeFailingWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let err = call(
        &tools,
        "docs_append",
        json!({ "slug": "cli/x", "line": "строка" }),
    )
    .await
    .expect_err("отказ");
    assert!(
        err.contains("append-nonexistent"),
        "ветка не названа в отказе: {err}"
    );
    assert!(
        !err.contains("suffix candidates") && !err.contains("possibly migrated"),
        "кандидаты из мёртвого дерева: {err}"
    );
    assert_event(&records.lock().expect("trap lock"), "slug_guard.degraded");
}

// --- fm-гвард docs_write (#1444): шапка вики-дока переживает replace ---

/// Ветка Carried: шапка существующего дока переносится при правке без fm
/// во входе; date и прочие ключи целы, lastmod освежается, тело — из входа.
#[tokio::test]
async fn docs_write_carries_fm_header_of_existing_doc() {
    let tools = hub();
    let slug = "Experience/platform/ops-mechanics";
    let seeded = "---\ntitle: ops-mechanics\ndate: 2026-11-04T22:41:07+09:00\nlastmod: 2026-11-20T20:50:00+09:00\n---\n\n# ops-mechanics\n\nстарое тело\n";
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": seeded }),
    )
    .await
    .expect("seed: вход с fm пишется дословно");
    let seeded_now = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read seeded");
    let answer = call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": "# ops-mechanics\n\nновое тело\n", "base_hash": format!("{:x}", seeded_now.len()) }),
    )
    .await
    .expect("write");
    assert!(
        answer.contains("carried over"),
        "ветка переноса не названа в ответе: {answer}"
    );
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert!(
        stored.starts_with("---\ntitle: ops-mechanics\n"),
        "шапка снесена: {stored}"
    );
    assert!(
        stored.contains("date: 2026-11-04T22:41:07+09:00"),
        "date потерян: {stored}"
    );
    assert!(
        !stored.contains("lastmod: 2026-11-20T20:50"),
        "lastmod не освежён моментом записи: {stored}"
    );
    assert!(
        stored.contains("lastmod: 2"),
        "lastmod отсутствует: {stored}"
    );
    assert!(
        stored.contains("новое тело") && !stored.contains("старое тело"),
        "тело не заменено: {stored}"
    );
}

/// Ветка Carried без lastmod в блоке (системный случай C-2: крон-мастера
/// и бот-доки): ключ дописывается последней строкой блока, операционные
/// ключи переносится байт-в-байт.
#[tokio::test]
async fn docs_write_appends_lastmod_to_fm_block_without_it() {
    let tools = hub();
    let slug = "cron/QA-ночной-аудит-кода/README";
    let seeded = "---\ntitle: QA: ночной аудит\nschedule: 30 1 * * *\nagent: tester\nmigrated-from: '#114'\nproject: uwuwu\n---\n\n## Инструкция\n\nтело\n";
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": seeded }),
    )
    .await
    .expect("seed");
    let seeded_now = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read seeded");
    let answer = call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": "## Инструкция\n\nновое тело\n", "base_hash": format!("{:x}", seeded_now.len()) }),
    )
    .await
    .expect("write");
    assert!(
        answer.contains("carried over"),
        "ветка переноса не названа в ответе: {answer}"
    );
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    for key in [
        "title: QA: ночной аудит",
        "schedule: 30 1 * * *",
        "agent: tester",
        "migrated-from: '#114'",
        "project: uwuwu",
    ] {
        assert!(stored.contains(key), "ключ «{key}» потерян: {stored}");
    }
    assert!(
        stored.contains("project: uwuwu\nlastmod: 2"),
        "lastmod дописан не последней строкой блока: {stored}"
    );
}

/// Ветка Created: новый док без шапки получает каноническую; title с «: »
/// в значении сериализуется в двойных кавычках (C-3, канон ADR #1225).
#[tokio::test]
async fn docs_write_creates_canonical_header_with_quoted_title_on_colon() {
    let tools = hub();
    let slug = "Projects/uwuwu/ADR/ADR-test-guard: Заголовок решения";
    let answer = call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": "# ADR-test-guard\n\nтекст\n" }),
    )
    .await
    .expect("write");
    assert!(
        answer.contains("canonical"),
        "ветка создания не названа в ответе: {answer}"
    );
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert!(
        stored.starts_with("---\ntitle: \"ADR-test-guard: Заголовок решения\"\n"),
        "каноническая шапка без кавычек в title с «: »: {stored}"
    );
    assert!(
        stored.contains("\ndate: 2") && stored.contains("\nlastmod: 2"),
        "date/lastmod отсутствуют: {stored}"
    );
}

/// Ветка Verbatim: вход с собственным fm пишется дословно, байт-в-байт.
#[tokio::test]
async fn docs_write_keeps_fm_from_payload_verbatim() {
    let tools = hub();
    let slug = "Projects/uwuwu/Fixture-verbatim";
    let payload = "---\ntitle: фикстура\ncustom: true\n---\n\nтело\n";
    let answer = call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": payload }),
    )
    .await
    .expect("write");
    assert!(
        answer.contains("verbatim"),
        "ветка дословной записи не названа в ответе: {answer}"
    );
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read");
    assert_eq!(stored, payload, "вход с fm искажён");
}

/// Сбой чтения существующего дока: вход без fm — громкий отказ (гварду
/// нечего переносить, молчаливая запись канонической шапки поверх
/// операционной недопустима); вход с fm — дословно, от чтения не зависит.
#[tokio::test]
async fn docs_write_read_failure_is_loud_without_fm_payload() {
    let (tools, _) = tool_hub(
        Arc::new(ReadFailingWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let err = call(
        &tools,
        "docs_write",
        json!({ "slug": "Experience/y", "content": "тело без шапки\n" }),
    )
    .await
    .expect_err("отказ");
    assert!(
        err.contains("fm-guard"),
        "отказ без вменяемого текста гварда: {err}"
    );
    let payload = "---\ntitle: y\n---\n\nтело с шапкой\n";
    let answer = call(
        &tools,
        "docs_write",
        json!({ "slug": "Experience/y", "content": payload }),
    )
    .await
    .expect("вход с fm не зависит от сбоя чтения");
    assert!(answer.contains("verbatim"), "ветка не названа: {answer}");
}

/// Окно сбоя чтения (#1613, ревью Low-1): существование неизвестно,
/// полный гард невозможен — но root-проверка (ни от чтения, ни от
/// дерева) остаётся: тихого пути семьи не остаётся.
#[tokio::test]
async fn docs_write_read_failure_keeps_root_check_with_fm() {
    let (tools, _) = tool_hub(
        Arc::new(ReadFailingWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let err = call(
        &tools,
        "docs_write",
        json!({ "slug": "platform/x", "content": "---\ntitle: x\n---\n\nтело\n" }),
    )
    .await
    .expect_err("отказ");
    assert!(
        err.contains("root-prefix"),
        "root-проверка не пережила сбой чтения: {err}"
    );
}

/// Вики-носитель с мёртвым чтением: write проходит, read рвётся транспортом.
struct ReadFailingWiki;
#[async_trait::async_trait]
impl uwuwu_usecase::WikiRepo for ReadFailingWiki {
    async fn doc_shas(&self) -> uwuwu_usecase::UsecaseResult<Vec<(String, String)>> {
        Ok(vec![])
    }
    async fn read_doc(&self, slug: &str) -> uwuwu_usecase::UsecaseResult<Option<String>> {
        Err(uwuwu_usecase::UsecaseError::Board(format!(
            "wiki transport down: {slug}"
        )))
    }
    async fn list_docs(&self, _prefix: &str) -> uwuwu_usecase::UsecaseResult<Vec<String>> {
        Ok(vec![])
    }
    async fn write_doc(
        &self,
        _slug: &str,
        _content: &str,
        _message: &str,
    ) -> uwuwu_usecase::UsecaseResult<()> {
        Ok(())
    }
    async fn append_doc(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _now: &str,
    ) -> uwuwu_usecase::UsecaseResult<uwuwu_usecase::AppendOutcome> {
        Ok(uwuwu_usecase::AppendOutcome {
            lines: 0,
            fm: uwuwu_usecase::fm_guard::AppendFm::NoHeader,
        })
    }
}

/// Гвард пустого патча через диспетчер: TaskPatch::is_empty в домене.
#[tokio::test]
async fn task_edit_empty_patch_is_loudly_rejected() {
    let tools = hub();
    let err = call(&tools, "task_edit", json!({ "number": 1 }))
        .await
        .expect_err("отказ");
    assert_eq!(err, "empty patch: set at least one field");
}

#[tokio::test]
async fn task_get_requires_number() {
    let tools = hub();
    let err = call(&tools, "task_get", json!({}))
        .await
        .expect_err("отказ");
    assert_eq!(err, "number is required (an integer)");
}

/// need_number принимает и число, и строку-число — наблюдаемое удобство.
#[tokio::test]
async fn task_get_accepts_number_as_string() {
    let tools = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "title": "пин", "body": "## Постановка\n\nтело" }),
    )
    .await
    .expect("create");
    let number: u64 = serde_json::from_str::<Value>(&created).expect("квитанция — JSON-объект")
        ["number"]
        .as_u64()
        .expect("поле number");
    let text = call(&tools, "task_get", json!({ "number": number.to_string() }))
        .await
        .expect("get строкой");
    assert!(text.starts_with(&format!("#{number} пин — Analys")));
    assert!(text.contains("body_hash: "));
}

/// Метка времени коммента в выводе task_get (#1432): строка после «---»
/// — ISO 8601 UTC ровно формата YYYY-MM-DDTHH:MM:SSZ (контракт
/// тайминг-разборов дримера); тело коммента следует за меткой.
#[tokio::test]
async fn task_get_comment_carries_iso_utc_stamp() {
    let tools = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "title": "пин метки", "body": "## Постановка\n\nтело" }),
    )
    .await
    .expect("create");
    let number: u64 = serde_json::from_str::<Value>(&created).expect("квитанция — JSON-объект")
        ["number"]
        .as_u64()
        .expect("поле number");
    call(
        &tools,
        "task_comment",
        json!({ "number": number, "text": "вербатим" }),
    )
    .await
    .expect("comment");
    let text = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    let block = text
        .split("--- comments (latest 1 of 1) ---\n")
        .nth(1)
        .expect("хвост комментов");
    let stamp = block
        .trim_start_matches("---\n")
        .lines()
        .next()
        .expect("строка метки");
    // Метка — первые 20 символов; после неё рендер дописывает
    // «  comment_id: <database_id>» (#2270) для reply_to.
    let (stamp, comment_id) = stamp
        .split_once("  comment_id: ")
        .expect("database_id в строке метки (#2270)");
    assert_eq!(stamp.len(), 20, "метка YYYY-MM-DDTHH:MM:SSZ ровно: {stamp}");
    // После id рендер дописывает канал/актора (#2399): id — первый токен.
    let id_token = comment_id.split("  ").next().unwrap_or_default();
    assert!(
        !id_token.is_empty() && id_token.bytes().all(|b| b.is_ascii_digit()),
        "comment_id — число: {comment_id}"
    );
    assert!(
        comment_id.contains("  channel: user"),
        "коммент без канала и сессии — пользовательский (#2399): {comment_id}"
    );
    let separators = [
        (4, '-'),
        (7, '-'),
        (10, 'T'),
        (13, ':'),
        (16, ':'),
        (19, 'Z'),
    ];
    for (i, ch) in stamp.chars().enumerate() {
        match separators.iter().find(|(pos, _)| *pos == i) {
            Some((_, expected)) => assert_eq!(ch, *expected, "позиция {i} в «{stamp}»"),
            None => assert!(ch.is_ascii_digit(), "позиция {i} в «{stamp}» — не цифра"),
        }
    }
    let body_line = block
        .trim_start_matches("---\n")
        .lines()
        .nth(1)
        .expect("тело за меткой");
    assert_eq!(body_line, "вербатим");
}

#[tokio::test]
async fn task_create_rejects_unknown_type_with_canonical_list() {
    let tools = hub();
    let err = call(
        &tools,
        "task_create",
        json!({ "title": "пин", "type": "супер" }),
    )
    .await
    .expect_err("отказ");
    assert_eq!(
        err,
        "unknown type «супер»: bug|spike|docs|other|feature|refactoring|qa|infrastructure"
    );
}

/// #2270 (п. 3): компакт выбрасывает reasoning и метит усечения;
/// полный режим — прежний дамп целиком.
#[tokio::test]
async fn session_export_compact_drops_reasoning_and_marks_truncation() {
    use crate::api::test_support::ExportStubSessions;
    let base = hub();
    let long_out = "y".repeat(2500);
    let long_arg = "x".repeat(3000);
    let export = json!({
        "info": { "id": "ses_x" },
        "messages": [
            { "info": { "role": "user" }, "parts": [
                { "type": "text", "text": "привет" },
                { "type": "reasoning", "text": "скрытое-рассуждение" }
            ]},
            { "info": { "role": "assistant" }, "parts": [
                { "type": "text", "text": "ответ" },
                { "type": "tool", "tool": "bash", "state": {
                    "input": { "command": long_arg },
                    "output": long_out,
                    "native": { "reasoningEncryptedContent": "enc-value" }
                }}
            ]}
        ]
    })
    .to_string();
    let tools = Arc::new(ToolHub {
        tasks: base.tasks.clone(),
        docs: base.docs.clone(),
        person: base.person.clone(),
        writer: base.writer.clone(),
        wiki: base.wiki.clone(),
        sessions: Arc::new(uwuwu_usecase::SessionRouter::uniform(Arc::new(
            ExportStubSessions {
                text: export.clone(),
            },
        ))),
        search: base.search.clone(),
        crons: base.crons.clone(),
        blobs: base.blobs.clone(),
        attachments: base.attachments.clone(),
        secrets: base.secrets.clone(),
        goals: base.goals.clone(),
        questions: base.questions.clone(),
        grep: base.grep.clone(),
        prs: base.prs.clone(),
        project_repos: base.project_repos.clone(),
    });
    let full = call(&tools, "session_export", json!({ "session": "ses_x" }))
        .await
        .expect("полный экспорт");
    assert!(
        full.contains("скрытое-рассуждение") && full.contains(&"y".repeat(2500)),
        "полный режим — дамп целиком: {}",
        &full[..200.min(full.len())]
    );
    let compact = call(
        &tools,
        "session_export",
        json!({ "session": "ses_x", "compact": true }),
    )
    .await
    .expect("компактный экспорт");
    let parsed: Value = serde_json::from_str(&compact).expect("компакт — JSON-объект");
    assert_eq!(parsed["info"]["id"], "ses_x", "info сохранён");
    assert!(parsed.get("data").is_none(), "без обёртки data");
    assert!(
        !compact.contains("скрытое-рассуждение"),
        "reasoning выброшен: {compact}"
    );
    assert!(
        !compact.contains("reasoningEncryptedContent") && !compact.contains("enc-value"),
        "зашифрованное рассуждение выброшено: {compact}"
    );
    assert!(
        compact.contains("привет") && compact.contains("ответ"),
        "тексты целы"
    );
    assert!(compact.contains("\"bash\""), "имя инструмента сохранено");
    assert!(
        compact.contains("[truncated: showing 2000 of 2500 chars]"),
        "вывод инструмента обрезан с пометкой: {compact}"
    );
    assert!(
        compact.contains("[truncated: showing 2000 of 3000 chars]"),
        "аргумент обрезан с пометкой: {compact}"
    );
    assert!(!compact.contains(&"y".repeat(2001)), "хвост вывода срезан");
}

#[tokio::test]
async fn session_export_requires_ses_prefix() {
    let tools = hub();
    let err = call(&tools, "session_export", json!({ "session": "мусор" }))
        .await
        .expect_err("отказ");
    assert_eq!(err, "session must be ses_…");
}

/// #2496: тот же ToolHub, что у базы, с подменённым роутером сессий —
/// единая точка сборки gone-пинов (все-404, смешанный веер, мёртвый
/// lookup): поля копируются здесь один раз, пины различаются роутером.
fn hub_with_sessions(base: &ToolHub, sessions: Arc<uwuwu_usecase::SessionRouter>) -> Arc<ToolHub> {
    Arc::new(ToolHub {
        tasks: base.tasks.clone(),
        docs: base.docs.clone(),
        person: base.person.clone(),
        writer: base.writer.clone(),
        wiki: base.wiki.clone(),
        sessions,
        search: base.search.clone(),
        crons: base.crons.clone(),
        blobs: base.blobs.clone(),
        attachments: base.attachments.clone(),
        secrets: base.secrets.clone(),
        goals: base.goals.clone(),
        questions: base.questions.clone(),
        grep: base.grep.clone(),
        prs: base.prs.clone(),
        project_repos: base.project_repos.clone(),
    })
}

/// #2496 срез 3: ToolHub с гейтвеем «сессии нет нигде» (all-404) на
/// MemoryHub-доске, чья вторая половинка — носитель задач пина.
fn gone_hub() -> (Arc<ToolHub>, Arc<crate::mockhub::MemoryHub>) {
    use crate::api::test_support::NotFoundStubSessions;
    let (base, memory) = tool_hub(
        Arc::new(crate::mockhub::MemoryHub::from_env()),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let tools = hub_with_sessions(
        &base,
        Arc::new(uwuwu_usecase::SessionRouter::uniform(Arc::new(
            NotFoundStubSessions,
        ))),
    );
    (tools, memory)
}

async fn gone_hub_task(tools: &ToolHub, memory: &crate::mockhub::MemoryHub, session: &str) -> u64 {
    use uwuwu_usecase::TaskBoardRepo as _;
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    let created = call(
        tools,
        "task_create",
        json!({ "title": format!("строка {session} #{seq}"), "body": "## Постановка\n\nтело" }),
    )
    .await
    .expect("create строки пина");
    let number = serde_json::from_str::<Value>(&created).expect("квитанция create")["number"]
        .as_u64()
        .expect("number");
    memory
        .set_session("Задачи uwuwu", number, uwuwu_domain::Slot::Dev, session)
        .await
        .expect("клейм сессии в журнал");
    number
}

/// #2496 срез 3: снесённая сессия, известная задаче, — успешный JSON-
/// вердикт session_gone (не isError/отказ), по полному id и по
/// уникальному префиксу; неизвестный id — прежний громкий отказ.
#[tokio::test]
async fn session_export_gone_session_returns_verdict() {
    let (tools, memory) = gone_hub();
    let number = gone_hub_task(&tools, &memory, "ses_goneaaaa1111").await;

    let full = call(
        &tools,
        "session_export",
        json!({ "session": "ses_goneaaaa1111" }),
    )
    .await
    .expect("вердикт — успешный ответ, не отказ");
    let verdict: Value = serde_json::from_str(&full).expect("вердикт — JSON-объект");
    assert_eq!(verdict["verdict"], "session_gone", "{full}");
    assert_eq!(verdict["session"], "ses_goneaaaa1111");
    assert_eq!(verdict["requested"], "ses_goneaaaa1111");
    assert_eq!(verdict["task"], number);
    assert_eq!(verdict["slot"], "dev");
    assert!(verdict["claimed_at"]
        .as_str()
        .is_some_and(|s| !s.is_empty()));
    assert!(verdict["cleared_at"].is_null(), "активный клейм не cleared");
    assert!(verdict["snapshot"].is_null(), "снимка дампа нет: {full}");
    assert_eq!(verdict["executors_404"], json!(["default"]));

    let by_prefix = call(
        &tools,
        "session_export",
        json!({ "session": "ses_goneaaaa" }),
    )
    .await
    .expect("префиксный вердикт");
    let verdict: Value = serde_json::from_str(&by_prefix).expect("JSON");
    assert_eq!(verdict["verdict"], "session_gone");
    assert_eq!(
        verdict["session"], "ses_goneaaaa1111",
        "полный id из журнала"
    );
    assert_eq!(verdict["requested"], "ses_goneaaaa");

    let unknown = call(
        &tools,
        "session_export",
        json!({ "session": "ses_unknown9999" }),
    )
    .await
    .expect_err("неизвестный id — прежний отказ");
    assert!(unknown.contains("session not found"), "{unknown}");
    assert!(unknown.contains("«default»"), "{unknown}");
}

/// #2496 срез 3: префикс, однозначный для исполнителей, но
/// неоднозначный в журнале сессий, — громкий отказ с кандидатами.
#[tokio::test]
async fn session_export_gone_ambiguous_journal_prefix_refused() {
    let (tools, memory) = gone_hub();
    gone_hub_task(&tools, &memory, "ses_goneaaaa1111").await;
    gone_hub_task(&tools, &memory, "ses_goneaaaa2222").await;
    let err = call(
        &tools,
        "session_export",
        json!({ "session": "ses_goneaaaa" }),
    )
    .await
    .expect_err("неоднозначный журнальный префикс отказывает");
    assert!(err.contains("ambiguous"), "{err}");
    assert!(err.contains("ses_goneaaaa1111"), "{err}");
    assert!(err.contains("ses_goneaaaa2222"), "{err}");
}

/// #2496 Low-2: одна сессия — две строки журнала (переклейм другой
/// строке): вердикт называет новейшую строку (id DESC).
#[tokio::test]
async fn session_export_gone_verdict_names_newest_owner_row() {
    let (tools, memory) = gone_hub();
    gone_hub_task(&tools, &memory, "ses_gonebbbb3333").await;
    let second = gone_hub_task(&tools, &memory, "ses_gonebbbb3333").await;
    let out = call(
        &tools,
        "session_export",
        json!({ "session": "ses_gonebbbb3333" }),
    )
    .await
    .expect("вердикт по точному id");
    let verdict: Value = serde_json::from_str(&out).expect("JSON");
    assert_eq!(verdict["verdict"], "session_gone");
    assert_eq!(verdict["task"], second, "новейший клейм побеждает");
}

/// #2496 (тестер): снятая (cleared) строка журнала — вердикт строится и
/// по ней: cleared_at в вердикте равен значению журнала после снятия
/// (не claimed_at и не формат-гадание), задача/слот те же.
#[tokio::test]
async fn session_export_gone_cleared_session_still_returns_verdict() {
    use uwuwu_usecase::TaskBoardRepo as _;
    let (tools, memory) = gone_hub();
    let number = gone_hub_task(&tools, &memory, "ses_goneclear7777").await;
    // Журнал стенда пишет claimed/cleared с секундной точностью: без
    // разрыва во времени подмена cleared_at на claimed_at неотличима.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    memory
        .clear_session("Задачи uwuwu", number, uwuwu_domain::Slot::Dev)
        .await
        .expect("снятие слота в журнале");
    let journal = memory
        .session_owner_by_id_or_prefix("ses_goneclear7777")
        .await
        .expect("lookup журнала после снятия");
    assert_eq!(journal.len(), 1, "строка журнала одна: {journal:?}");
    let journal_cleared_at = journal[0]
        .cleared_at
        .clone()
        .expect("снятая строка журнала несёт cleared_at");
    assert_ne!(
        journal_cleared_at, journal[0].claimed_at,
        "предусловие различаемости: cleared позже claimed"
    );

    let out = call(
        &tools,
        "session_export",
        json!({ "session": "ses_goneclear7777" }),
    )
    .await
    .expect("вердикт по cleared-строке");
    let verdict: Value = serde_json::from_str(&out).expect("JSON-вердикт");
    assert_eq!(verdict["verdict"], "session_gone", "{out}");
    assert_eq!(verdict["task"], number);
    assert_eq!(verdict["slot"], "dev");
    assert_eq!(
        verdict["cleared_at"].as_str(),
        Some(journal_cleared_at.as_str()),
        "cleared_at вердикта — значение журнала после снятия слота"
    );
}

/// #2496 (тестер): смешанный веер (один исполнитель 404, второй —
/// транспортный отказ) по известной задаче сессии вердикта НЕ строит:
/// прежний громкий агрегат с именами обоих исполнителей.
#[tokio::test]
async fn session_export_gone_mixed_fan_refused_without_verdict() {
    use crate::api::test_support::{NotFoundStubSessions, TransportStubSessions};
    let (base, memory) = tool_hub(
        Arc::new(crate::mockhub::MemoryHub::from_env()),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let tools = hub_with_sessions(
        &base,
        Arc::new(uwuwu_usecase::SessionRouter::new(
            "gonebox",
            Arc::new(NotFoundStubSessions),
            vec![("deadbox".to_string(), Arc::new(TransportStubSessions))],
            std::collections::HashMap::new(),
        )),
    );
    gone_hub_task(&tools, &memory, "ses_mixedfan88888").await;

    let err = call(
        &tools,
        "session_export",
        json!({ "session": "ses_mixedfan88888" }),
    )
    .await
    .expect_err("смешанный веер — громкий отказ, не вердикт");
    assert!(err.contains("gonebox"), "{err}");
    assert!(err.contains("deadbox"), "{err}");
    assert!(err.contains("502"), "{err}");
    assert!(!err.contains("session_gone"), "{err}");
}

/// #2496 (тестер): префикс короче 8 символов после ses_ по известной
/// задаче сессии вердикта не строит — прежний отказ «prefix too short».
#[tokio::test]
async fn session_export_gone_short_prefix_refused_without_verdict() {
    let (tools, memory) = gone_hub();
    gone_hub_task(&tools, &memory, "ses_short7777777").await;

    let err = call(&tools, "session_export", json!({ "session": "ses_short" }))
        .await
        .expect_err("короткий префификс — прежний громкий отказ");
    assert!(err.contains("prefix too short"), "{err}");
    assert!(!err.contains("session_gone"), "{err}");
}

/// #2496 (тестер): lookup журнала недоступен (carrier без реализации —
/// дефолт порта Err) при all-404 веере: вердикт не выдумывается,
/// пользователю уходит исходный not-found отказ исполнителей.
#[tokio::test]
async fn session_export_gone_lookup_failure_keeps_loud_refusal() {
    use crate::api::test_support::NotFoundStubSessions;
    let memory = Arc::new(crate::mockhub::MemoryHub::from_env());
    let board: Arc<dyn uwuwu_usecase::TaskBoardRepo> = Arc::new(UnverifiedStatusBoard {
        inner: memory.clone(),
    });
    let (base, _aux) = super::test_support::tool_hub_on_board(
        Arc::new(crate::mockhub::MemoryHub::from_env()),
        blob_usecase(),
        Arc::new(StubCronState::default()),
        board,
        memory.clone(),
    );
    let tools = hub_with_sessions(
        &base,
        Arc::new(uwuwu_usecase::SessionRouter::uniform(Arc::new(
            NotFoundStubSessions,
        ))),
    );
    gone_hub_task(&tools, &memory, "ses_lookupfail9999").await;

    let err = call(
        &tools,
        "session_export",
        json!({ "session": "ses_lookupfail9999" }),
    )
    .await
    .expect_err("lookup недоступен — прежний отказ, вердикт не выдумывается");
    assert!(err.contains("session not found"), "{err}");
    assert!(err.contains("«default»"), "{err}");
    assert!(!err.contains("session_gone"), "{err}");
}

/// #2270 (пп. 1, 5): квитанция task_comment несёт comment_id (database_id)
/// и html_url; reply_to по database_id цитирует нужный комментарий.
#[tokio::test]
async fn task_comment_receipt_carries_id_and_reply_to_by_database_id_quotes() {
    let tools = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "title": "пин коммента", "body": "## Постановка\n\nтело" }),
    )
    .await
    .expect("create");
    let number = serde_json::from_str::<Value>(&created).expect("квитанция create")["number"]
        .as_u64()
        .expect("number");
    let receipt = call(
        &tools,
        "task_comment",
        json!({ "number": number, "text": "первый коммент-цитата" }),
    )
    .await
    .expect("comment");
    assert!(
        receipt.contains("comment posted to #1"),
        "прежняя фраза сохранена: {receipt}"
    );
    let comment_id = receipt
        .split("comment_id: ")
        .nth(1)
        .and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next())
        .expect("comment_id в квитанции");
    assert!(!comment_id.is_empty(), "comment_id не пуст: {receipt}");
    assert!(
        receipt.contains(&format!("#issuecomment-{comment_id}")),
        "html_url с тем же id: {receipt}"
    );
    // reply_to по database_id: тело второго коммента цитирует первый.
    call(
        &tools,
        "task_comment",
        json!({ "number": number, "text": "ответ в тред", "reply_to": comment_id }),
    )
    .await
    .expect("reply comment");
    let card = call(&tools, "task_get", json!({ "number": number }))
        .await
        .expect("get");
    assert!(
        card.contains("> первый коммент-цитата"),
        "цитата по database_id: {card}"
    );
    assert!(
        card.contains(&format!("comment_id: {comment_id}")),
        "database_id в карточке: {card}"
    );
    // Неизвестный числовой якорь — громкий отказ без поста.
    let err = call(
        &tools,
        "task_comment",
        json!({ "number": number, "text": "x", "reply_to": "424242" }),
    )
    .await
    .expect_err("неизвестный database_id отказывается");
    assert!(err.contains("424242"), "отказ называет якорь: {err}");
}

#[tokio::test]
async fn task_body_section_requires_base_hash() {
    let tools = hub();
    let err = call(
        &tools,
        "task_body_section",
        json!({ "number": 1, "section": "Постановка", "content": "x" }),
    )
    .await
    .expect_err("отказ");
    assert_eq!(
        err,
        "base_hash is required (body_hash from the fm of task_get)"
    );
}

/// Ветка `_` match-таблицы диспетчера: неизвестное имя — громкий отказ.
#[tokio::test]
async fn unknown_tool_is_loud_at_dispatcher() {
    let tools = hub();
    let err = call(&tools, "нет_такого_тула", json!({}))
        .await
        .expect_err("отказ");
    assert_eq!(err, "unknown tool: нет_такого_тула");
}

/// Главный сценарий через живой диспетчер: create → квитанция Analys,
/// get → fm с body_hash и телом; task_list показывает строку.
#[tokio::test]
async fn create_get_list_roundtrip_reports_analys_receipt() {
    let tools = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "title": "круговерть", "body": "## Постановка\n\nтело" }),
    )
    .await
    .expect("create");
    let receipt: Value = serde_json::from_str(&created).expect("create receipt is a JSON object");
    assert_eq!(receipt["number"], 1);
    assert_eq!(receipt["status"], "Analys");
    assert_eq!(receipt["project"], "uwuwu");
    assert_eq!(receipt["url"], "https://mock.invalid/issues/1");
    assert_eq!(receipt["kind"], "full");
    assert_eq!(
        receipt["text"],
        "task #1 created (Analys) on the uwuwu board"
    );
    let get = call(&tools, "task_get", json!({ "number": 1 }))
        .await
        .expect("get");
    assert!(get.starts_with("#1 круговерть — Analys"));
    assert!(get.contains("body_hash: "));
    assert!(get.contains("## Постановка"));
    let list = call(&tools, "task_list", json!({})).await.expect("list");
    assert!(list.contains("круговерть"));
    assert!(list.contains("Analys"));
}

// ---- Пины статуса Wait на живом диспетчере (#1441) ----
// (tester #1383: пины восстановлены из master — ребейз унёс файл целиком
// по --theirs, и четыре пина #1441 выпали из контура.)

/// task_edit ставит Wait, чтение возвращает канон Wait (create → edit →
/// get → list на живом диспетчере, не юнит).
#[tokio::test]
async fn status_wait_edit_reads_back_canon_wait() {
    let tools = hub();
    // #2608: вход в Wait — только из Draft/Todo; драфт — легальная
    // стартовая точка пина (Draft → Wait — ребро базы).
    let created = call(
        &tools,
        "task_create",
        json!({ "title": "wait-прогон", "draft": true }),
    )
    .await
    .expect("create draft");
    let receipt: Value = serde_json::from_str(&created).expect("create receipt is a JSON object");
    assert_eq!(receipt["number"], 1);
    assert_eq!(receipt["kind"], "draft");
    assert_eq!(
        receipt["text"],
        "draft task #1 created (Draft) on the uwuwu board — outside the pipeline until the owner promotes it"
    );
    let edited = call(
        &tools,
        "task_edit",
        json!({ "number": 1, "status": "Wait" }),
    )
    .await
    .expect("edit Wait");
    assert_eq!(edited, "task #1 updated, carrier confirms: \"Wait\"");
    let get = call(&tools, "task_get", json!({ "number": 1 }))
        .await
        .expect("get");
    assert!(get.starts_with("#1 wait-прогон — Wait"));
    let list = call(&tools, "task_list", json!({})).await.expect("list");
    assert!(list.contains("Wait"), "строка в Wait видна в списке");
}

/// Алиас «Вейт» — мост совместимости (#1441): парсится в Wait и ставит
/// канон-опцию Wait идемпотентно (повторная установка не отказ).
#[tokio::test]
async fn status_weit_alias_sets_canon_wait() {
    let tools = hub();
    call(
        &tools,
        "task_create",
        json!({ "title": "wait-алиас", "draft": true }),
    )
    .await
    .expect("create draft");
    let edited = call(
        &tools,
        "task_edit",
        json!({ "number": 1, "status": "Вейт" }),
    )
    .await
    .expect("edit алиасом");
    assert_eq!(edited, "task #1 updated, carrier confirms: \"Wait\"");
    let get = call(&tools, "task_get", json!({ "number": 1 }))
        .await
        .expect("get");
    assert!(
        get.starts_with("#1 wait-алиас — Wait"),
        "алиас ставит канон Wait"
    );
}

/// Нераспознанный статус — громкий отказ гарда канона, состояние строки
/// не меняется (Empty не ставится молча).
#[tokio::test]
async fn status_garbage_is_loud_guard_reject() {
    let tools = hub();
    call(
        &tools,
        "task_create",
        json!({ "title": "wait-мусор", "draft": true }),
    )
    .await
    .expect("create draft");
    call(
        &tools,
        "task_edit",
        json!({ "number": 1, "status": "Wait" }),
    )
    .await
    .expect("edit Wait");
    let err = call(
        &tools,
        "task_edit",
        json!({ "number": 1, "status": "Ерунда" }),
    )
    .await
    .expect_err("отказ");
    assert_eq!(
        err,
        "board: transition Wait → Empty outside the pipeline canon"
    );
    let get = call(&tools, "task_get", json!({ "number": 1 }))
        .await
        .expect("get");
    assert!(
        get.starts_with("#1 wait-мусор — Wait"),
        "статус не изменился"
    );
}

/// Контракт тула task_edit (#1441): строка канона статусов несёт «Wait»,
/// старое имя «Вейт» из описания убрано — агент видит новый канон.
#[tokio::test]
async fn task_edit_descriptor_carries_wait_canon() {
    let desc = super::tools::tool_descriptors();
    let edit = desc
        .as_array()
        .expect("дескрипторы — массив")
        .iter()
        .find(|t| t["name"] == "task_edit")
        .expect("task_edit в дескрипторах");
    let status = edit["inputSchema"]["properties"]["status"]["description"]
        .as_str()
        .expect("status description");
    assert!(status.contains("/Wait"), "канон в описании тула: {status}");
    assert!(!status.contains("Вейт"), "старое имя не в контракте тула");
}

// ---- Форма квитанции Unverified на поверхности MCP (тест-ревью C2 #1437) ----

/// Причина фейка — каноничный текст Unverified из hub.rs: rate limit на
/// verify-риде (единственная ветка, где задача принята, а применения
/// свежие чтения не показали).
const UNVERIFIED_REASON: &str = "GraphQL rate limit — confirmation not performed";

/// Фейк доски пина: всё делегирует MemoryHub, кроме set_status — запись
/// ПРИМЕНЯЕТСЯ (носитель сдвинулся, write-through жив — как PATCH на
/// бою), а исход отвечает Unverified. Точная имитация rate-limit ветки
/// verify (#1437): GitHub принял, квитанция успеха не заявляет.
struct UnverifiedStatusBoard {
    inner: Arc<crate::mockhub::MemoryHub>,
}

#[async_trait::async_trait]
impl uwuwu_usecase::TaskBoardRepo for UnverifiedStatusBoard {
    async fn read_board(
        &self,
        board: &str,
    ) -> uwuwu_usecase::UsecaseResult<Vec<uwuwu_domain::Task>> {
        self.inner.read_board(board).await
    }

    async fn set_status(
        &self,
        board: &str,
        number: u64,
        status: uwuwu_domain::Status,
    ) -> uwuwu_usecase::UsecaseResult<uwuwu_usecase::StatusDelivery> {
        self.inner.set_status(board, number, status).await?;
        Ok(uwuwu_usecase::StatusDelivery::Unverified {
            reason: UNVERIFIED_REASON.into(),
        })
    }

    async fn row_status(
        &self,
        board: &str,
        number: u64,
    ) -> uwuwu_usecase::UsecaseResult<Option<uwuwu_domain::Status>> {
        self.inner.row_status(board, number).await
    }

    async fn row_exists(&self, board: &str, number: u64) -> uwuwu_usecase::UsecaseResult<bool> {
        self.inner.row_exists(board, number).await
    }

    async fn set_session(
        &self,
        board: &str,
        number: u64,
        slot: uwuwu_domain::Slot,
        session: &str,
    ) -> uwuwu_usecase::UsecaseResult<()> {
        self.inner.set_session(board, number, slot, session).await
    }

    async fn set_branch(
        &self,
        board: &str,
        number: u64,
        branch: &uwuwu_domain::BranchName,
    ) -> uwuwu_usecase::UsecaseResult<()> {
        self.inner.set_branch(board, number, branch).await
    }
    async fn set_pr(
        &self,
        board: &str,
        number: u64,
        pr_url: &uwuwu_domain::PrUrl,
    ) -> uwuwu_usecase::UsecaseResult<()> {
        self.inner.set_pr(board, number, pr_url).await
    }

    async fn set_board_cells(
        &self,
        board: &str,
        number: u64,
        priority: Option<&str>,
        automerge: Option<bool>,
        direct: Option<bool>,
        depth: Option<&str>,
        complexity: Option<&str>,
    ) -> uwuwu_usecase::UsecaseResult<()> {
        self.inner
            .set_board_cells(
                board, number, priority, automerge, direct, depth, complexity,
            )
            .await
    }

    async fn clear_session(
        &self,
        board: &str,
        number: u64,
        slot: uwuwu_domain::Slot,
    ) -> uwuwu_usecase::UsecaseResult<()> {
        self.inner.clear_session(board, number, slot).await
    }

    async fn post_comment(
        &self,
        number: u64,
        body: &str,
    ) -> uwuwu_usecase::UsecaseResult<uwuwu_usecase::PostedComment> {
        self.inner.post_comment(number, body).await
    }

    async fn issue_html_url(&self, number: u64) -> Option<String> {
        self.inner.issue_html_url(number).await
    }

    async fn close_issue(&self, number: u64) -> uwuwu_usecase::UsecaseResult<()> {
        self.inner.close_issue(number).await
    }

    async fn latest_comments(
        &self,
        number: u64,
    ) -> uwuwu_usecase::UsecaseResult<Vec<uwuwu_usecase::CommentRef>> {
        self.inner.latest_comments(number).await
    }

    async fn read_issue(
        &self,
        board: &str,
        number: u64,
    ) -> uwuwu_usecase::UsecaseResult<uwuwu_usecase::IssueView> {
        self.inner.read_issue(board, number).await
    }

    async fn issue_fields(
        &self,
        number: u64,
    ) -> uwuwu_usecase::UsecaseResult<uwuwu_domain::TaskFields> {
        self.inner.issue_fields(number).await
    }

    async fn create_issue(
        &self,
        board: &str,
        project: &str,
        title: &str,
        body: &str,
        kind_name: Option<&str>,
    ) -> uwuwu_usecase::UsecaseResult<u64> {
        self.inner
            .create_issue(board, project, title, body, kind_name)
            .await
    }

    async fn set_issue_type(
        &self,
        number: u64,
        kind_name: &str,
    ) -> uwuwu_usecase::UsecaseResult<()> {
        self.inner.set_issue_type(number, kind_name).await
    }

    async fn rename_issue(&self, number: u64, title: &str) -> uwuwu_usecase::UsecaseResult<()> {
        self.inner.rename_issue(number, title).await
    }

    async fn patch_cells(
        &self,
        number: u64,
        mutate: uwuwu_usecase::FmMutator,
    ) -> uwuwu_usecase::UsecaseResult<()> {
        self.inner.patch_cells(number, mutate).await
    }

    async fn close_issue_ext(
        &self,
        number: u64,
        not_planned: bool,
    ) -> uwuwu_usecase::UsecaseResult<()> {
        self.inner.close_issue_ext(number, not_planned).await
    }

    async fn archive_row(&self, board: &str, number: u64) -> uwuwu_usecase::UsecaseResult<()> {
        self.inner.archive_row(board, number).await
    }

    async fn issues_with_title(&self, title: &str) -> uwuwu_usecase::UsecaseResult<Vec<u64>> {
        self.inner.issues_with_title(title).await
    }

    async fn replace_body(&self, number: u64, body_md: &str) -> uwuwu_usecase::UsecaseResult<()> {
        self.inner.replace_body(number, body_md).await
    }
}

/// Диспетчер на подменённой доске: сборка фабрики та же, writer/tasks
/// смотрят на UnverifiedStatusBoard; aux — та же память, что под фейком
/// (носитель, куда фейк применяет запись).
fn hub_unverified() -> Arc<ToolHub> {
    let memory = Arc::new(crate::mockhub::MemoryHub::from_env());
    let board: Arc<dyn uwuwu_usecase::TaskBoardRepo> = Arc::new(UnverifiedStatusBoard {
        inner: memory.clone(),
    });
    let (tools, _aux) = super::test_support::tool_hub_on_board(
        Arc::new(crate::mockhub::MemoryHub::from_env()),
        blob_usecase(),
        Arc::new(StubCronState::default()),
        board,
        memory,
    );
    tools
}

/// Форма квитанции Unverified (тест-ревью C2 #1437): статусная запись
/// принята GitHub (носитель сдвинулся), свежее чтение применение не
/// подтвердило (rate limit на verify-риде). Ответ MCP НЕ заявляет
/// success: «did NOT confirm» + предписание контрольного чтения
/// НОСИТЕЛЯ, слепой ретрай осуждён. Сквозь настоящий TaskWriteUseCase
/// (исход проходит write.rs насквозь до текста тула). Второй смысл
/// пина: «accepted, not confirmed» ≠ «не применено» — носитель несёт
/// записанный статус.
#[tokio::test]
async fn task_edit_status_unverified_receipt_does_not_claim_success() {
    let tools = hub_unverified();
    let created = call(
        &tools,
        "task_create",
        json!({ "title": "unverified-прогон", "direct": true }),
    )
    .await
    .expect("create direct");
    let receipt: Value = serde_json::from_str(&created).expect("create receipt is a JSON object");
    assert_eq!(receipt["number"], 1);
    assert_eq!(receipt["kind"], "direct");
    assert_eq!(
        receipt["text"],
        "direct task #1 created (In Progress) on the uwuwu board"
    );
    let edited = call(
        &tools,
        "task_edit",
        json!({ "number": 1, "status": "Result review" }),
    )
    .await
    .expect("edit Result review — исход Unverified не Err, задача принята");
    assert_eq!(
        edited,
        format!(
            "task #1: status accepted by GitHub, carrier read did NOT confirm \
             ({UNVERIFIED_REASON}) — verify the CARRIER (gh, board) yourself, do not retry blindly"
        )
    );
    // write-through жив: носитель (внутренность фейка) несёт Wait —
    // «accepted, not confirmed» ≠ «не применено»; task_get идёт через
    // TaskView → фейк → тот же носитель, куда писала запись
    let get = call(&tools, "task_get", json!({ "number": 1 }))
        .await
        .expect("get");
    assert!(
        get.starts_with("#1 unverified-прогон — Result review"),
        "запись применена несмотря на Unverified: {get}"
    );
}

// --- docs_delete (#1658): квитанция, гард, бэкап ---

#[tokio::test]
async fn docs_delete_reports_backup_and_removes_live_doc() {
    let tools = hub();
    call(
        &tools,
        "docs_write",
        json!({ "slug": "Projects/uwuwu/Удаляемый", "content": "# док\n" }),
    )
    .await
    .expect("seed");

    let answer = call(
        &tools,
        "docs_delete",
        json!({ "slug": "Projects/uwuwu/Удаляемый" }),
    )
    .await
    .expect("delete");

    assert!(
        answer.starts_with("deleted: «Projects/uwuwu/Удаляемый»"),
        "{answer}"
    );
    assert!(answer.contains("version "), "{answer}");
    assert!(answer.contains("revision "), "{answer}");
    assert!(answer.contains("\nbackup: blobs/uwuwu/misc/"), "{answer}");
    assert!(
        answer.contains(&format!(
            "TTL {} s",
            crate::api::test_support::PRESIGN_TTL_SECS
        )),
        "{answer}"
    );
    assert!(
        answer.contains("\npost-check: absent at revision "),
        "{answer}"
    );
    let ls = call(&tools, "docs_ls", json!({ "path": "Projects/uwuwu" }))
        .await
        .expect("ls");
    assert!(!ls.contains("Удаляемый"), "док остался в листинге: {ls}");
}

#[tokio::test]
async fn docs_delete_absent_doc_is_not_silent_success() {
    let tools = hub();

    let error = call(
        &tools,
        "docs_delete",
        json!({ "slug": "Projects/uwuwu/Нет" }),
    )
    .await
    .expect_err("absent");

    assert_eq!(
        error,
        "absent: doc «Projects/uwuwu/Нет» does not exist (no backup, no mutation)"
    );
}

#[tokio::test]
async fn docs_delete_refuses_outside_wiki_roots() {
    let tools = hub();

    let error = call(&tools, "docs_delete", json!({ "slug": "cli/x" }))
        .await
        .expect_err("root-prefix");

    assert!(error.contains("refused: root-prefix"), "{error}");
}

#[tokio::test]
async fn docs_delete_keeps_suffix_twin_as_information() {
    let tools = hub();
    for slug in ["Projects/foo", "Experience/uwuwu/Projects/foo"] {
        call(
            &tools,
            "docs_write",
            json!({ "slug": slug, "content": "# x\n" }),
        )
        .await
        .expect("seed");
    }

    let answer = call(&tools, "docs_delete", json!({ "slug": "Projects/foo" }))
        .await
        .expect("delete");

    assert!(answer.starts_with("deleted: «Projects/foo»"), "{answer}");
    assert!(
        answer.contains("suffix twins: Experience/uwuwu/Projects/foo"),
        "{answer}"
    );
    let ls = call(&tools, "docs_ls", json!({ "path": "Experience/uwuwu" }))
        .await
        .expect("ls");
    assert!(ls.contains("Projects/foo"), "тёзка пострадала: {ls}");
}

#[tokio::test]
async fn docs_delete_without_backup_refuses_before_mutation() {
    let (tools, _) = tool_hub(
        Arc::new(crate::mockhub::MemoryHub::from_env()),
        blob_usecase_missing(&["UWUWU_S3_BUCKET"]),
        Arc::new(StubCronState::default()),
    );
    call(
        &tools,
        "docs_write",
        json!({ "slug": "Projects/uwuwu/БезБэкапа", "content": "# док\n" }),
    )
    .await
    .expect("seed");

    let error = call(
        &tools,
        "docs_delete",
        json!({ "slug": "Projects/uwuwu/БезБэкапа" }),
    )
    .await
    .expect_err("backup-failed");

    assert!(error.contains("refused: backup-failed"), "{error}");
    let doc = call(
        &tools,
        "docs_read",
        json!({ "slug": "Projects/uwuwu/БезБэкапа" }),
    )
    .await
    .expect("док цел");
    assert!(doc.contains("# док"), "док тронут при отказе бэкапа: {doc}");
}

#[tokio::test]
async fn docs_delete_refusal_is_error_over_mcp_wire() {
    let tools = hub();
    let (gate, token, _oauth_dir) = super::test_support::oauth_gate_and_token().await;
    let state = Arc::new(super::McpState {
        tools,
        oauth: Some(gate),
    });
    let app = super::mcp_router(state);

    let answer = mcp_call(&app, &token, "docs_delete", json!({ "slug": "cli/x" })).await;

    assert_eq!(answer["result"]["isError"], Value::Bool(true), "{answer}");
    let text = answer["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(text.contains("refused: root-prefix"), "{text}");
}

#[tokio::test]
async fn docs_delete_refuses_unknown_mutation_argument() {
    let tools = hub();
    let error = call(
        &tools,
        "docs_delete",
        json!({ "slug": "Projects/foo", "content": "x" }),
    )
    .await
    .expect_err("unknown arg");
    assert!(error.contains("unknown argument(s) content"), "{error}");
}

/// Пин тестировщика (#1658, uwuwu#1658 UC-1): слаг прогоняется тем же
/// sanitize_slug, что и у чтения/записи — «docs/…md» сносит тот же док.
#[tokio::test]
async fn docs_delete_normalizes_docs_prefix_and_md_suffix() {
    let tools = hub();
    let slug = "Projects/uwuwu/Нормализация-1658";
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": "# док\n" }),
    )
    .await
    .expect("seed");

    let answer = call(
        &tools,
        "docs_delete",
        json!({ "slug": format!("docs/{slug}.md") }),
    )
    .await
    .expect("delete");

    assert!(
        answer.starts_with("deleted: «Projects/uwuwu/Нормализация-1658»"),
        "{answer}"
    );
    let error = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect_err("док должен быть снесён");
    assert!(error.contains("not found"), "{error}");
}

/// Ветка absent обязана называть живого длинного тёзку и не трогать его
/// (#1658, uwuwu#1658 NFT-1): кандидаты — не отказ, но и не тихий успех.
#[tokio::test]
async fn docs_delete_absent_names_suffix_candidates_and_keeps_twin() {
    let tools = hub();
    let twin = "Experience/uwuwu/Projects/Отсутствующий-1658";
    call(
        &tools,
        "docs_write",
        json!({ "slug": twin, "content": "# тёзка\n" }),
    )
    .await
    .expect("seed twin");

    let error = call(
        &tools,
        "docs_delete",
        json!({ "slug": "Projects/Отсутствующий-1658" }),
    )
    .await
    .expect_err("absent");

    assert!(error.starts_with("absent:"), "{error}");
    assert!(
        error.contains("suffix candidates: Experience/uwuwu/Projects/Отсутствующий-1658"),
        "{error}"
    );
    let ls = call(&tools, "docs_ls", json!({ "path": "Experience/uwuwu" }))
        .await
        .expect("ls");
    assert!(
        ls.contains("Projects/Отсутствующий-1658"),
        "тёзка пострадала при absent: {ls}"
    );
}

/// Успех delete на проводе MCP: isError=false и текст ветки deleted —
/// зеркало отказа, который уже закреплён в docs_delete_refusal_is_error_over_mcp_wire.
#[tokio::test]
async fn docs_delete_success_is_not_error_over_mcp_wire() {
    let tools = hub();
    let slug = "Projects/uwuwu/Проводимый";
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": "# док\n" }),
    )
    .await
    .expect("seed");
    let (gate, token, _oauth_dir) = super::test_support::oauth_gate_and_token().await;
    let state = Arc::new(super::McpState {
        tools,
        oauth: Some(gate),
    });
    let app = super::mcp_router(state);

    let answer = mcp_call(&app, &token, "docs_delete", json!({ "slug": slug })).await;

    assert_eq!(answer["result"]["isError"], Value::Bool(false), "{answer}");
    let text = answer["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(
        text.starts_with("deleted: «Projects/uwuwu/Проводимый»"),
        "{text}"
    );
}

// --- #1697: явная деградация слаг-гарда на четырёх сайтах -----------------

/// Ловушка tracing-событий: thread-local dispatcher (перенесено из
/// снесённого rename_journal test_support, #2349).
struct EventTrap(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

struct TrapFields(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

impl tracing::field::Visit for TrapFields {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "event" {
            self.0.lock().expect("trap lock").push(value.to_string());
        }
    }
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "event" {
            let name = format!("{value:?}");
            self.0
                .lock()
                .expect("trap lock")
                .push(name.trim_matches('"').to_string());
        }
    }
}

impl tracing::Subscriber for EventTrap {
    fn enabled(&self, meta: &tracing::Metadata<'_>) -> bool {
        matches!(*meta.level(), tracing::Level::WARN | tracing::Level::ERROR)
    }
    fn new_span(&self, _attrs: &tracing::span::Attributes<'_>) -> tracing::Id {
        tracing::Id::from_u64(1)
    }
    fn record(&self, _span: &tracing::Id, _values: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _follows: &tracing::Id, _span: &tracing::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        event.record(&mut TrapFields(std::sync::Arc::clone(&self.0)));
    }
    fn enter(&self, _span: &tracing::Id) {}
    fn exit(&self, _span: &tracing::Id) {}
}

fn trap_events() -> (
    tracing::dispatcher::DefaultGuard,
    std::sync::Arc<std::sync::Mutex<Vec<String>>>,
) {
    let records = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let guard = tracing::dispatcher::set_default(&tracing::Dispatch::new(EventTrap(
        std::sync::Arc::clone(&records),
    )));
    (guard, records)
}

fn assert_event(records: &[String], name: &str) {
    assert!(
        records.iter().any(|r| r == name),
        "нет события {name}: {records:?}"
    );
}

/// Ловушка событий — thread-local dispatcher; при параллельном прогоне
/// соседние тесты оставляют на том же потоке чужой dispatcher. Сериализуем
/// пины: один активный trap на прогон. Все тесты, которые порождают это
/// событие, обязаны брать trap — иначе callsite кэширует «не интересно»
/// до первого подписчика и последующие ассерты видят пустой лог.
static TRAP_SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn scoped_trap() -> (
    tokio::sync::MutexGuard<'static, ()>,
    tracing::dispatcher::DefaultGuard,
    std::sync::Arc<std::sync::Mutex<Vec<String>>>,
) {
    let serial = TRAP_SERIAL.lock().await;
    let (guard, records) = trap_events();
    (serial, guard, records)
}

#[tokio::test]
async fn docs_write_degraded_tree_logs_slug_guard_event() {
    let (_serial, _guard, records) = scoped_trap().await;
    let (tools, _) = tool_hub(
        Arc::new(TreeFailingWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let answer = call(
        &tools,
        "docs_write",
        json!({ "slug": "Experience/platform/degraded", "content": "# x\n" }),
    )
    .await
    .expect("запись в шторм не блокируется");
    assert!(
        answer.contains("collision checks skipped (tree unavailable)"),
        "{answer}"
    );
    let events = records.lock().expect("trap lock");
    assert_event(&events, "slug_guard.degraded");
}

#[tokio::test]
async fn docs_write_read_failure_with_fm_logs_its_own_reason() {
    let (_serial, _guard, records) = scoped_trap().await;
    let (tools, _) = tool_hub(
        Arc::new(ReadFailingWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let answer = call(
        &tools,
        "docs_write",
        json!({ "slug": "Experience/degraded-read", "content": "---\ntitle: x\n---\n\nтело\n" }),
    )
    .await
    .expect("вход с fm не зависит от сбоя чтения");
    assert!(
        answer.contains("collision checks skipped (doc read failed)"),
        "причина деградации не та: {answer}"
    );
    let events = records.lock().expect("trap lock");
    assert_event(&events, "slug_guard.degraded");
}

#[tokio::test]
async fn docs_append_degraded_tree_logs_slug_guard_event() {
    let (_serial, _guard, records) = scoped_trap().await;
    let (tools, _) = tool_hub(
        Arc::new(TreeFailingWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let err = call(
        &tools,
        "docs_append",
        json!({ "slug": "cli/x", "line": "строка" }),
    )
    .await
    .expect_err("append-nonexistent");
    assert!(err.contains("append-nonexistent"), "{err}");
    let events = records.lock().expect("trap lock");
    assert!(
        events.iter().any(|e| e == "slug_guard.degraded"),
        "нет slug_guard.degraded: {events:?}; err={err}"
    );
}

#[tokio::test]
async fn docs_delete_degraded_tree_refuses_and_logs() {
    let (_serial, _guard, records) = scoped_trap().await;
    let (tools, _) = tool_hub(
        Arc::new(TreeFailingWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let err = call(
        &tools,
        "docs_delete",
        json!({ "slug": "Projects/uwuwu/degraded" }),
    )
    .await
    .expect_err("fail-closed при мёртвом дереве");
    assert!(
        err.contains("precheck-unavailable"),
        "вердикт предпроверки не назван: {err}"
    );
    assert!(
        err.contains("collision checks skipped (tree unavailable)"),
        "деградация гарда не названа: {err}"
    );
    let events = records.lock().expect("trap lock");
    assert_event(&events, "slug_guard.degraded");
}

/// Отказы удаления: стаб возвращает нужный вариант ошибки, пин проверяет
/// только оформление текста — поведение адаптера закреплено в срезе 1.
struct DeleteFailingWiki {
    error: uwuwu_usecase::UsecaseError,
}

#[async_trait::async_trait]
impl uwuwu_usecase::WikiRepo for DeleteFailingWiki {
    async fn read_doc(&self, _slug: &str) -> uwuwu_usecase::UsecaseResult<Option<String>> {
        Ok(Some("# doc\n".into()))
    }
    async fn list_docs(&self, _prefix: &str) -> uwuwu_usecase::UsecaseResult<Vec<String>> {
        Ok(Vec::new())
    }
    async fn doc_shas(&self) -> uwuwu_usecase::UsecaseResult<Vec<(String, String)>> {
        Ok(Vec::new())
    }
    async fn write_doc(&self, _: &str, _: &str, _: &str) -> uwuwu_usecase::UsecaseResult<()> {
        Ok(())
    }
    async fn append_doc(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _now: &str,
    ) -> uwuwu_usecase::UsecaseResult<uwuwu_usecase::AppendOutcome> {
        Ok(uwuwu_usecase::AppendOutcome {
            lines: 0,
            fm: uwuwu_usecase::fm_guard::AppendFm::NoHeader,
        })
    }
    async fn read_doc_with_sha(
        &self,
        _slug: &str,
    ) -> uwuwu_usecase::UsecaseResult<Option<uwuwu_usecase::DocSnapshot>> {
        Ok(Some(uwuwu_usecase::DocSnapshot {
            content: "# doc\n".into(),
            blob_sha: "A".into(),
        }))
    }
    async fn delete_doc(
        &self,
        _slug: &str,
        _old_blob_sha: &str,
        _message: &str,
    ) -> uwuwu_usecase::UsecaseResult<uwuwu_usecase::DocDeleteCommit> {
        Err(self.error.clone())
    }
}

async fn delete_error_text(error: uwuwu_usecase::UsecaseError) -> String {
    let (tools, _) = tool_hub(
        Arc::new(DeleteFailingWiki { error }),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    call(
        &tools,
        "docs_delete",
        json!({ "slug": "Projects/uwuwu/texts" }),
    )
    .await
    .expect_err("отказ")
}

#[tokio::test]
async fn delete_refusal_texts_keep_backup_scope_honest() {
    use uwuwu_usecase::UsecaseError;

    let race = delete_error_text(UsecaseError::RaceRef("blob changed".into())).await;
    assert!(
        race.contains("any backup is for the read version only"),
        "{race}"
    );

    let absent = delete_error_text(UsecaseError::DocAbsentAtRef(
        "already absent at ref; no delete was committed, backup of the read version only".into(),
    ))
    .await;
    assert!(!absent.contains("no backup"), "{absent}");
    assert!(
        absent.contains("backup of the read version only"),
        "{absent}"
    );

    let precheck =
        delete_error_text(UsecaseError::PrecheckUnavailable("tree: HTTP 502".into())).await;
    assert!(precheck.contains("no delete was committed"), "{precheck}");
    assert!(precheck.contains("HTTP 502"), "{precheck}");

    let board = delete_error_text(UsecaseError::Board("transport down".into())).await;
    assert!(
        !board.contains("no delete was committed") && !board.contains("вики не изменена"),
        "нейтральный catch-all обещает слишком много: {board}"
    );
}

/// Порт-пин проводки снимка версии (#1714, ревью-раунд 1): настоящий
/// диспетчер `docs_write` обязан взять sha из прочитанного `DocSnapshot`
/// и отдать его именно в `write_doc_checked`. Unchecked write не вызывается.
/// Фейк — порт WikiRepo, без HTTP-моков (ADR-110).
#[derive(Default)]
struct SnapshotCapturingWiki {
    captured: std::sync::Mutex<Option<(String, Option<String>)>>,
    plain_writes: AtomicUsize,
}

#[async_trait::async_trait]
impl uwuwu_usecase::WikiRepo for SnapshotCapturingWiki {
    async fn read_doc(&self, _slug: &str) -> uwuwu_usecase::UsecaseResult<Option<String>> {
        Ok(None)
    }
    async fn read_doc_snapshot(
        &self,
        _slug: &str,
    ) -> uwuwu_usecase::UsecaseResult<Option<uwuwu_usecase::DocSnapshot>> {
        Ok(Some(uwuwu_usecase::DocSnapshot {
            content: "---\ntitle: A\n---\n\nверсия A\n".into(),
            blob_sha: "sha-A-1714".into(),
        }))
    }
    async fn list_docs(&self, _prefix: &str) -> uwuwu_usecase::UsecaseResult<Vec<String>> {
        Ok(vec![])
    }
    async fn doc_shas(&self) -> uwuwu_usecase::UsecaseResult<Vec<(String, String)>> {
        Ok(vec![])
    }
    async fn write_doc(
        &self,
        _slug: &str,
        _content: &str,
        _message: &str,
    ) -> uwuwu_usecase::UsecaseResult<()> {
        self.plain_writes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    async fn write_doc_checked(
        &self,
        _slug: &str,
        content: &str,
        _message: &str,
        expected_sha: Option<&str>,
    ) -> uwuwu_usecase::UsecaseResult<()> {
        *self.captured.lock().expect("capture") =
            Some((content.to_string(), expected_sha.map(str::to_string)));
        Err(uwuwu_usecase::UsecaseError::RaceRef(
            "competing commit in pin".into(),
        ))
    }
    async fn append_doc(
        &self,
        _slug: &str,
        _line: &str,
        _message: &str,
        _now: &str,
    ) -> uwuwu_usecase::UsecaseResult<uwuwu_usecase::AppendOutcome> {
        Ok(uwuwu_usecase::AppendOutcome {
            lines: 0,
            fm: uwuwu_usecase::fm_guard::AppendFm::NoHeader,
        })
    }
}

#[tokio::test]
async fn docs_write_requires_base_hash_and_names_current_on_conflict_3149() {
    // uwuwu#3149 (слово владельца 27.12.2026): base_hash обязателен; без него —
    // отказ до записи с текущим хешем; чужой хеш — conflict с текущим хешем;
    // верный хеш — запись и квитанция doc_hash before→after.
    let tools = hub();
    let slug = "Experience/platform/base-hash-pin";
    // seed через хелпер (пустой base_hash = ожидание отсутствующего дока)
    call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": "# пин\n" }),
    )
    .await
    .expect("seed с пустым base_hash");
    // прямой вызов мимо хелпера: аргумента нет вовсе — отказ до записи
    let msg = json!({ "params": { "name": "docs_write", "arguments": { "slug": slug, "content": "# чужой\n" } } });
    let err = match tools.call(&msg).await {
        Ok(_) => panic!("без base_hash запись не должна пройти"),
        Err(e) => e,
    };
    assert!(err.contains("base-hash-required"), "{err}");
    assert!(
        err.contains("current doc_hash:"),
        "отказ называет текущий хеш: {err}"
    );
    let stored = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read seeded");
    let current = format!("{:x}", stored.len());
    let err = call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": "# чужой\n", "base_hash": "deadbeef" }),
    )
    .await
    .expect_err("чужой base_hash — conflict");
    assert!(err.contains("conflict"), "{err}");
    assert!(
        err.contains(&current),
        "отказ называет текущий хеш {current}: {err}"
    );
    assert!(err.contains("nothing was written"), "{err}");
    let after = call(&tools, "docs_read", json!({ "slug": slug }))
        .await
        .expect("read after refused");
    assert_eq!(after, stored, "отказ не записал тело");
    let answer = call(
        &tools,
        "docs_write",
        json!({ "slug": slug, "content": "# свой\n", "base_hash": current }),
    )
    .await
    .expect("верный base_hash пишет");
    assert!(
        answer.contains(&format!("doc_hash {current}→")),
        "квитанция называет before-хеш: {answer}"
    );
}

#[tokio::test]
async fn docs_write_carries_snapshot_sha_to_checked_write() {
    let wiki = Arc::new(SnapshotCapturingWiki::default());
    let (tools, _memory) = tool_hub(
        wiki.clone(),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );

    let error = call(
        &tools,
        "docs_write",
        json!({ "slug": "Experience/rig1714/write", "content": "# новая.verсия\n", "base_hash": "sha-A-1714" }),
    )
    .await
    .expect_err("RaceRef отказан");

    let (content, expected_sha) = wiki
        .captured
        .lock()
        .expect("capture")
        .clone()
        .expect("write_doc_checked вызван");
    assert_eq!(
        expected_sha.as_deref(),
        Some("sha-A-1714"),
        "expected_sha обязан прийти из DocSnapshot: {expected_sha:?}"
    );
    assert_eq!(
        wiki.plain_writes.load(Ordering::SeqCst),
        0,
        "unchecked write обошёл проверку версии"
    );
    assert!(
        content.contains("title: A"),
        "fm-шапка из снимка потеряна: {content}"
    );
    assert!(
        error.contains("refused: race-ref"),
        "отказ точки входа не назван: {error}"
    );
}

#[test]
fn docs_descriptors_declare_slug_guard_degradation() {
    let list = super::tools::tool_descriptors();
    let description = |name: &str| -> String {
        list.as_array()
            .expect("список тулов")
            .iter()
            .find(|t| t["name"].as_str() == Some(name))
            .expect("тул на месте")["description"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    for (name, marker) in [
        ("docs_write", "collision checks are skipped"),
        ("docs_delete", "refused before mutation"),
    ] {
        let text = description(name);
        assert!(
            text.contains(marker),
            "дескриптор {name} не оговаривает деградацию: {text}"
        );
    }
}

/// Парность вердикта (#1837): verdict без status в одном вызове — громкий
/// отказ (прецедент owner_answer); один вызов = переход + вердикт.
#[tokio::test]
async fn task_edit_verdict_without_status_is_loudly_rejected() {
    let tools = hub();
    let err = call(
        &tools,
        "task_edit",
        json!({ "number": 1, "verdict": "approve" }),
    )
    .await
    .expect_err("отказ");
    assert_eq!(
        err,
        "verdict requires a status in the same edit — one call = transition + verdict"
    );
}

/// Фиксированный набор значений (#1837): неизвестное значение — громкий
/// отказ с перечнем, агент по нему исправляет вызов.
#[tokio::test]
async fn task_edit_unknown_verdict_value_is_loudly_rejected() {
    let tools = hub();
    let err = call(
        &tools,
        "task_edit",
        json!({ "number": 1, "status": "Testing", "verdict": "hold" }),
    )
    .await
    .expect_err("отказ");
    assert_eq!(
        err,
        "unknown verdict «hold» — fixed set: approve | request_changes"
    );
}

/// Канал вердикта в контракте тула (#1837): дескриптор task_edit несёт
/// ключ verdict с фиксированным набором и правилом парности.
#[tokio::test]
async fn task_edit_descriptor_carries_verdict_key() {
    let desc = super::tools::tool_descriptors();
    let edit = desc
        .as_array()
        .expect("дескрипторы — массив")
        .iter()
        .find(|t| t["name"] == "task_edit")
        .expect("task_edit в дескрипторах");
    let verdict = edit["inputSchema"]["properties"]["verdict"]["description"]
        .as_str()
        .expect("verdict description");
    assert!(
        verdict.contains("approve"),
        "набор в описании тула: {verdict}"
    );
    assert!(
        verdict.contains("request_changes"),
        "набор в описании тула: {verdict}"
    );
    assert!(
        verdict.contains("requires status"),
        "парность в описании тула: {verdict}"
    );
}

/// Канон релея в контракте тула (#2788, UC-1): описание `owner_answer`
/// велит серверу постить слово, ветка (б) NOT relayed и условная скобка
/// ignored на месте; старый пре-пост в поле не возвращается. Негативы —
/// только по этому полю (`number/body/thread stay` в `depth`/`direct`
/// легален).
#[test]
fn task_edit_descriptor_owner_answer_carries_relay_canon() {
    let desc = super::tools::tool_descriptors();
    let edit = desc
        .as_array()
        .expect("дескрипторы — массив")
        .iter()
        .find(|t| t["name"] == "task_edit")
        .expect("task_edit в дескрипторах");
    let field = edit["inputSchema"]["properties"]["owner_answer"]["description"]
        .as_str()
        .expect("owner_answer description");
    for fragment in [
        "the server itself posts the reply verbatim",
        "do not post your own copy",
        "NOT relayed",
        "if the owner word is not in the feed yet, record it yourself",
    ] {
        assert!(
            field.contains(fragment),
            "канон релея «{fragment}» в описании поля: {field}"
        );
    }
    for stale in ["body/thread", "body or thread"] {
        assert!(
            !field.contains(stale),
            "пре-пост «{stale}» вернулся в описание поля: {field}"
        );
    }
}

/// Строгая типизация вердикта (#1837, Low ревью результата): не-стринговый
/// мусор (true/1/{}) не читается молча как «нет вердикта» — громкий отказ
/// (прецедент automerge); null — «не задано» (конвенция строк).
#[tokio::test]
async fn task_edit_non_string_verdict_is_loudly_rejected() {
    let tools = hub();
    for garbage in [json!(true), json!(1), json!({})] {
        let err = call(
            &tools,
            "task_edit",
            json!({ "number": 1, "status": "Testing", "verdict": garbage }),
        )
        .await
        .expect_err("отказ");
        assert!(
            err.starts_with("verdict: expecting string"),
            "мусор {garbage} отвергнут с типовой ошибкой: {err}"
        );
    }
    // null — «не задано» (конвенция строк): легальный переход с null-вердиктом
    // принимается целиком (Ok), а не «отказ с посторонней причиной» —
    // дизъюнкция вида is_ok() || !err.contains(...) прошла бы на любом
    // чужом отказе и ничего не доказывала бы.
    let tools = hub();
    call(
        &tools,
        "task_create",
        json!({ "title": "verdict-null-прогон", "direct": true }),
    )
    .await
    .expect("create direct");
    let ok = call(
        &tools,
        "task_edit",
        json!({ "number": 1, "status": "Result review", "verdict": null }),
    )
    .await;
    assert!(
        ok.is_ok(),
        "null — «не задано»: переход с null-вердиктом принят целиком: {:?}",
        ok.err()
    );
}

/// uwuwu#2010: форма возврата объявлена в каждом дескрипторе tools/list.
/// Каталог Code Mode несёт description и сигнатуру `Promise<unknown>`;
/// без маркера форма недоступна агенту после компакта.
/// Таблица — полный перечень поверхности: новый тул без формы краснит тест.
#[test]
fn return_form_every_descriptor_declares_form() {
    let forms: &[(&str, &str)] = &[
        ("task_list", "Returns a JSON array:"),
        ("task_get", "Returns a string:"),
        ("docs_ls", "Returns a string:"),
        ("docs_read", "Returns a string:"),
        ("docs_export_fences", "Returns a string:"),
        (
            "docs_grep",
            "Returns a string: tab-separated lines with a summary header; not an object",
        ),
        ("person_show", "Returns a string:"),
        ("role_prompt", "Returns a string:"),
        ("goal_list", "Returns a string:"),
        ("projects", "Returns a string:"),
        ("task_create", "Returns a JSON object:"),
        ("task_edit", "Returns a string:"),
        ("task_claim", "Returns a string:"),
        ("task_comment", "Returns a string:"),
        ("task_ask", "Returns a string:"),
        ("task_answer", "Returns a string:"),
        ("task_close", "Returns a string:"),
        ("docs_append", "Returns a string:"),
        ("docs_write", "Returns a string:"),
        ("docs_edit", "Returns a string:"),
        ("docs_insert_row", "Returns a string:"),
        ("docs_delete", "Returns a string:"),
        ("cron_list", "Returns a string:"),
        ("cron_create", "Returns a string:"),
        ("cron_edit", "Returns a string:"),
        ("cron_delete", "Returns a string:"),
        ("cron_get", "Returns a string:"),
        ("search", "Returns a string:"),
        ("session_export", "Returns a JSON object:"),
        ("task_body", "Returns a string:"),
        ("task_body_section", "Returns a string:"),
        ("blob_put", "Returns a string:"),
        ("blob_get", "Returns a string:"),
        ("attachment_put", "Returns a string:"),
        ("attachment_confirm", "Returns a string:"),
        ("attachment_get", "Returns a string:"),
        ("secret_put", "Returns a string:"),
        ("secret_confirm", "Returns a string:"),
        ("secret_get", "Returns a string:"),
        ("secret_delete", "Returns a string:"),
        ("secret_list", "Returns a string:"),
        ("pr_status", "Returns a string:"),
    ];
    let catalog = super::tools::tool_descriptors();
    let tools = catalog.as_array().expect("каталог — массив");
    assert_eq!(
        tools.len(),
        forms.len(),
        "поверхность.tools/list изменилась: новый тул обязан объявить форму"
    );
    for (name, marker) in forms {
        let tool = tools
            .iter()
            .find(|t| t["name"].as_str() == Some(*name))
            .unwrap_or_else(|| panic!("{name}: нет в tools/list"));
        let description = tool["description"].as_str().unwrap_or_default();
        assert!(
            description.starts_with(marker),
            "{name}: описание должно начинаться с {marker}: {description}"
        );
    }
}

/// uwuwu#2010: подсказки разбора у ловушек. Снос любой фразы краснит тест.
#[test]
fn return_form_trap_hints_present() {
    let required: &[(&str, &[&str])] = &[
        (
            "task_get",
            &["not an object", "body_bytes", "comments marker"],
        ),
        ("task_create", &["receipt", "#N", "task_get"]),
        (
            "session_export",
            &[
                "{info, messages}",
                "no data envelope",
                ".data",
                "session_gone",
                "snapshot: null",
            ],
        ),
        ("task_body", &["body_hash", "not the new body"]),
        (
            "task_comment",
            &["Structure is", "wall of", "one paragraph"],
        ),
        ("search", &["[fulltext]", "[semantic]", "not {items}"]),
        (
            "blob_put",
            &[
                "receipt with key and URL",
                "no size until upload",
                "not an object",
                "![alt](<URL>)",
                "on its own line",
            ],
        ),
        (
            "blob_get",
            &[
                "receipt with a fresh URL",
                "not an object",
                "![alt](<URL>)",
                "on its own line",
            ],
        ),
        (
            "attachment_put",
            &["![alt](<URL>)", "on its own line", "eternal URL"],
        ),
        (
            "attachment_confirm",
            &[
                "![alt](<URL>)",
                "on its own line",
                "same receipt as attachment_put",
            ],
        ),
        (
            "attachment_get",
            &["![alt](<URL>)", "on its own line", "eternal URL"],
        ),
        ("task_list", &["rows", "null"]),
        (
            "docs_append",
            &[
                "multiline block",
                "written verbatim",
                "only at the junction",
                "trailing blank line",
                "append-empty",
                "append-nonexistent",
            ],
        ),
        (
            "docs_grep",
            &[
                "not an object",
                "40-hex snapshot fingerprint",
                "Unicode-scalar offset",
                "tab-separated",
                "truncated",
                "docs_seen",
                "single line",
                "<WS>",
            ],
        ),
    ];
    let catalog = super::tools::tool_descriptors();
    let tools = catalog.as_array().expect("каталог — массив");
    for (name, phrases) in required {
        let tool = tools
            .iter()
            .find(|t| t["name"].as_str() == Some(*name))
            .unwrap_or_else(|| panic!("{name}: нет в tools/list"));
        let description = tool["description"].as_str().unwrap_or_default();
        for phrase in *phrases {
            assert!(
                description.contains(phrase),
                "{name}: описание потеряло подсказку {phrase}: {description}"
            );
        }
    }
}

/// uwuwu#2563: шаблон блочного embed у семейства blob/attachment. Пин
/// шире разработческого: подстановка фактического URL вместо литерала
/// `<URL>`, условная bare-ссылка, presigned-оговорка у blob_put,
/// текстовый путь не-картинок. Снос любой фразы краснит тест.
#[test]
fn blob_attachment_embed_template_hints_present() {
    // Arrange
    let embed_common = [
        "![alt](<URL>)",
        "on its own line",
        "in place of <URL>",
        "a bare link only when the image itself is not needed",
    ];
    let specific: &[(&str, &[&str])] = &[
        (
            "blob_put",
            &[
                "A presigned URL with a TTL is never evidence for an image",
                "evidence is an eternal attachment URL (attachment_put)",
                "or a repo-committed snapshot, also as a block embed",
                "For non-images, the key and link text path stays unchanged",
            ],
        ),
        (
            "attachment_put",
            &[
                "never a bare presigned link with its key as a wall of text",
                "For non-images the key/URL text path stays",
            ],
        ),
    ];
    let catalog = super::tools::tool_descriptors();
    let tools = catalog.as_array().expect("каталог — массив");
    let embed_family = [
        "blob_put",
        "blob_get",
        "attachment_put",
        "attachment_confirm",
        "attachment_get",
    ];

    // Act + Assert
    for name in embed_family {
        let tool = tools
            .iter()
            .find(|t| t["name"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("{name}: нет в tools/list"));
        let description = tool["description"].as_str().unwrap_or_default();
        for phrase in embed_common {
            assert!(
                description.contains(phrase),
                "{name}: описание потеряло подсказку {phrase}: {description}"
            );
        }
        assert_eq!(
            description.matches("![alt](<URL>)").count(),
            1,
            "{name}: embed-шаблон ровно один раз: {description}"
        );
    }
    for (name, phrases) in specific {
        let tool = tools
            .iter()
            .find(|t| t["name"].as_str() == Some(*name))
            .unwrap_or_else(|| panic!("{name}: нет в tools/list"));
        let description = tool["description"].as_str().unwrap_or_default();
        for phrase in *phrases {
            assert!(
                description.contains(phrase),
                "{name}: описание потеряло подсказку {phrase}: {description}"
            );
        }
    }
}

/// Живой диспетчер на мок-хабе: сводка первой строкой и ровно три
/// табуляции в строке хита (форма возврата #2010, NFT-1).
#[tokio::test]
async fn docs_grep_dispatcher_returns_header_and_parseable_hits() {
    let tools = hub();
    call(
        &tools,
        "docs_write",
        json!({
            "slug": "Projects/uwuwu/Grep fixture 2053",
            "content": "# T\n\nMARKER2053 строка\n"
        }),
    )
    .await
    .expect("seed doc");
    let out = call(
        &tools,
        "docs_grep",
        json!({ "pattern": "MARKER2053", "path": "Projects/uwuwu" }),
    )
    .await
    .expect("grep");
    let mut lines = out.lines();
    let head = lines.next().expect("summary header");
    assert!(
        head.starts_with("sha: 0000000000000000000000000000000000000000"),
        "sha в заголовке: {head}"
    );
    assert!(head.contains("matches: 1") && head.contains("lines: 1"));
    assert!(head.contains("docs_seen: 1") && head.contains("truncated: no"));
    let hit = lines.next().expect("hit line");
    assert_eq!(hit.split('\t').count(), 4, "три табуляции: {hit}");
    assert!(hit.starts_with("Projects/uwuwu/Grep fixture 2053\t"));
    assert!(hit.contains("MARKER2053"));
}

#[tokio::test]
async fn docs_grep_refuses_bad_input_before_reading_the_port() {
    let tools = hub();
    let cases = [
        (json!({}), "pattern is required"),
        (json!({ "pattern": "x", "top": 0 }), "top must be >= 1"),
        (json!({ "pattern": "x", "top": -3 }), "top must be >= 1"),
        (
            json!({ "pattern": "x", "top": 2.5 }),
            "top must be a positive integer",
        ),
        (
            json!({ "pattern": "x", "top": "10" }),
            "top must be a positive integer",
        ),
        (
            json!({ "pattern": "x", "top": 1e20 }),
            "top must be a positive integer",
        ),
        (
            json!({ "pattern": "env:false\nx" }),
            "pattern must be a single line",
        ),
        (
            json!({ "pattern": "x".repeat(257) }),
            "pattern exceeds 256 chars",
        ),
    ];
    for (args, expected) in cases {
        let err = call(&tools, "docs_grep", args)
            .await
            .expect_err("отказ до чтения");
        assert!(err.contains(expected), "{expected}: {err}");
    }
}

#[tokio::test]
async fn docs_grep_prefix_miss_is_zero_not_a_refusal() {
    let tools = hub();
    call(
        &tools,
        "docs_write",
        json!({ "slug": "Projects/uwuwu/Grep fixture 2053", "content": "MARKER2053\n" }),
    )
    .await
    .expect("seed doc");
    let out = call(
        &tools,
        "docs_grep",
        json!({ "pattern": "MARKER2053", "path": "Projects/nonexistent" }),
    )
    .await
    .expect("честный ноль");
    assert!(out.starts_with("sha: "), "сводка: {out}");
    assert!(out.contains("matches: 0") && out.contains("docs_seen: 0"));
    assert_eq!(out.lines().count(), 1, "хитов нет");
}

/// Пин тестировщика uwuwu#2053: главный путь тула по проводу MCP.
/// Диспетчерные пины выше не покрывают JSON-RPC-конверт и OAuth-гейт —
/// агент видит именно их, а не результат прямого `tools.call`.
#[tokio::test]
async fn docs_grep_over_mcp_wire_returns_string_header_and_parseable_hits() {
    // Arrange
    let (gate, token, _oauth_dir) = super::test_support::oauth_gate_and_token().await;
    let app = super::mcp_router(Arc::new(super::McpState {
        tools: hub(),
        oauth: Some(gate),
    }));
    let slug = "Projects/uwuwu/Grep wire fixture 2053";
    let seeded = mcp_call(
        &app,
        &token,
        "docs_write",
        json!({ "slug": slug, "content": "MARKER2053 aaMARKER2053\n" }),
    )
    .await;
    assert_eq!(seeded["result"]["isError"], Value::Bool(false), "{seeded}");
    let stored = mcp_call(&app, &token, "docs_read", json!({ "slug": slug })).await;
    let stored = stored["result"]["content"][0]["text"]
        .as_str()
        .expect("сид прочитан")
        .to_string();
    let (line_no, line) = stored
        .lines()
        .enumerate()
        .find(|(_, l)| l.contains("MARKER2053"))
        .expect("игла в сиде");
    let cols: Vec<_> = line.match_indices("MARKER2053").map(|(i, _)| i).collect();

    // Act
    let answer = mcp_call(
        &app,
        &token,
        "docs_grep",
        json!({ "pattern": "MARKER2053", "path": "Projects/uwuwu" }),
    )
    .await;

    // Assert
    assert_eq!(answer["result"]["isError"], Value::Bool(false), "{answer}");
    let text = answer["result"]["content"][0]["text"]
        .as_str()
        .expect("форма возврата — строка");
    let mut lines = text.lines();
    let head = lines.next().expect("сводка первой строкой");
    assert_eq!(
        head,
        "sha: 0000000000000000000000000000000000000000; matches: 2; lines: 1; shown: 2; truncated: no; docs_seen: 1",
        "сводка: {head}"
    );
    let hits: Vec<_> = lines.collect();
    assert_eq!(hits.len(), 2, "два вхождения на одной строке: {text}");
    for (hit, col) in hits.iter().zip(cols) {
        assert_eq!(hit.split('\t').count(), 4, "три табуляции: {hit}");
        assert!(
            hit.starts_with(&format!("{slug}\t{}\t{col}\t", line_no + 1)),
            "строка и 0-based колонка: {hit}"
        );
    }
}

/// Пин тестировщика uwuwu#2053: по проводу MCP порт без снимка —
/// отказ, а не правдоподобный «ничего не найдено» (C-2 ревью тестов).
#[tokio::test]
async fn docs_grep_over_mcp_wire_refuses_port_without_snapshot() {
    let (tools, _aux) = tool_hub(
        Arc::new(super::test_support::StubWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let (gate, token, _oauth_dir) = super::test_support::oauth_gate_and_token().await;
    let app = super::mcp_router(Arc::new(super::McpState {
        tools,
        oauth: Some(gate),
    }));

    // Act
    let answer = mcp_call(&app, &token, "docs_grep", json!({ "pattern": "env:false" })).await;

    // Assert
    assert_eq!(answer["result"]["isError"], Value::Bool(true), "{answer}");
    let text = answer["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(text.contains("grep_docs is not implemented"), "{text}");
    assert!(!text.contains("matches:"), "{text}");
}

/// Пин тестировщика uwuwu#2053: отсутствующая игла — не отказ,
/// `docs_seen` называет число доступных доков.
#[tokio::test]
async fn docs_grep_over_mcp_wire_honest_zero_names_docs_seen() {
    // Arrange
    let (gate, token, _oauth_dir) = super::test_support::oauth_gate_and_token().await;
    let app = super::mcp_router(Arc::new(super::McpState {
        tools: hub(),
        oauth: Some(gate),
    }));
    let seeded = mcp_call(
        &app,
        &token,
        "docs_write",
        json!({ "slug": "Projects/uwuwu/Grep zero fixture 2053", "content": "MARKER2053\n" }),
    )
    .await;
    assert_eq!(seeded["result"]["isError"], Value::Bool(false), "{seeded}");

    // Act
    let answer = mcp_call(
        &app,
        &token,
        "docs_grep",
        json!({ "pattern": "NEEDLE_ABSENT_2053", "path": "Projects/uwuwu" }),
    )
    .await;

    // Assert
    assert_eq!(answer["result"]["isError"], Value::Bool(false), "{answer}");
    assert_eq!(
        answer["result"]["content"][0]["text"]
            .as_str()
            .expect("строка")
            .lines()
            .next()
            .expect("сводка"),
        "sha: 0000000000000000000000000000000000000000; matches: 0; lines: 0; shown: 0; truncated: no; docs_seen: 1"
    );
}

/// Пин тестировщика uwuwu#2053: опечатка в префиксе видна по
/// `docs_seen: 0` — единственный признак, что доки вообще не выбраны.
#[tokio::test]
async fn docs_grep_over_mcp_wire_prefix_typo_is_docs_seen_zero() {
    let (gate, token, _oauth_dir) = super::test_support::oauth_gate_and_token().await;
    let app = super::mcp_router(Arc::new(super::McpState {
        tools: hub(),
        oauth: Some(gate),
    }));
    let seeded = mcp_call(
        &app,
        &token,
        "docs_write",
        json!({ "slug": "Projects/uwuwu/Grep typo fixture 2053", "content": "MARKER2053\n" }),
    )
    .await;
    assert_eq!(seeded["result"]["isError"], Value::Bool(false), "{seeded}");

    // Act
    let answer = mcp_call(
        &app,
        &token,
        "docs_grep",
        json!({ "pattern": "MARKER2053", "path": "Projects/nonexistent" }),
    )
    .await;

    // Assert
    assert_eq!(answer["result"]["isError"], Value::Bool(false), "{answer}");
    assert_eq!(
        answer["result"]["content"][0]["text"]
            .as_str()
            .expect("строка")
            .lines()
            .next()
            .expect("сводка"),
        "sha: 0000000000000000000000000000000000000000; matches: 0; lines: 0; shown: 0; truncated: no; docs_seen: 0"
    );
}

/// Пин тестировщика uwuwu#2053: многострочная игла отклоняется до чтения.
#[tokio::test]
async fn docs_grep_over_mcp_wire_multiline_needle_refuses_before_read() {
    let (gate, token, _oauth_dir) = super::test_support::oauth_gate_and_token().await;
    let app = super::mcp_router(Arc::new(super::McpState {
        tools: hub(),
        oauth: Some(gate),
    }));

    // Act
    let answer = mcp_call(
        &app,
        &token,
        "docs_grep",
        json!({ "pattern": "MARKER2053\nпродолжение" }),
    )
    .await;

    // Assert
    assert_eq!(answer["result"]["isError"], Value::Bool(true), "{answer}");
    assert!(
        answer["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .contains("pattern must be a single line"),
        "{answer}"
    );
}

/// Сид дока для пинов `top` через живой диспетчер.
async fn seed_grep_fixture(tools: &ToolHub, slug: &str, content: &str) {
    call(
        tools,
        "docs_write",
        json!({ "slug": slug, "content": content }),
    )
    .await
    .expect("seed doc");
}

/// Сводка целиком: `contains` и `starts_with` не ловят лишний `docs_seen`.
fn grep_fixture_summary(out: &str) -> &str {
    out.lines().next().expect("сводка первой строкой")
}

/// Пин тестировщика uwuwu#2053 (ревью тестов C-1): `top: 1` усекает
/// вывод до одного хита, но total остаётся точным.
#[tokio::test]
async fn docs_grep_top_one_keeps_exact_total_and_shows_one_hit() {
    let tools = hub();
    seed_grep_fixture(
        &tools,
        "Projects/uwuwu/Grep top one 2053",
        &"TOKEN2053".repeat(250),
    )
    .await;

    // Act
    let out = call(
        &tools,
        "docs_grep",
        json!({ "pattern": "TOKEN2053", "top": 1 }),
    )
    .await
    .expect("grep");

    // Assert
    assert_eq!(
        grep_fixture_summary(&out),
        "sha: 0000000000000000000000000000000000000000; matches: 250; lines: 1; shown: 1; truncated: yes; docs_seen: 1"
    );
    assert_eq!(out.lines().count(), 2, "сводка и один хит: {out}");
}

/// Пин тестировщика uwuwu#2053 (ревью тестов C-1): `top` капится
/// на 200, при exceed ровно 200 `truncated` остаётся честным `no`.
#[tokio::test]
async fn docs_grep_caps_top_at_200_and_reports_truncation_honestly() {
    let tools = hub();
    seed_grep_fixture(
        &tools,
        "Projects/uwuwu/Grep cap 251 2053",
        &"TOKEN251".repeat(251),
    )
    .await;
    seed_grep_fixture(
        &tools,
        "Projects/uwuwu/Grep cap 200 2053",
        &"TOKEN200".repeat(200),
    )
    .await;

    // Act / Assert
    for (pattern, top, matches, truncated) in [
        ("TOKEN251", 200, 251, "yes"),
        ("TOKEN251", 201, 251, "yes"),
        ("TOKEN251", 300, 251, "yes"),
        ("TOKEN200", 201, 200, "no"),
    ] {
        let out = call(
            &tools,
            "docs_grep",
            json!({
                "pattern": pattern,
                "top": top,
                "path": format!("Projects/uwuwu/Grep cap {matches} 2053"),
            }),
        )
        .await
        .expect("grep");
        assert_eq!(
            grep_fixture_summary(&out),
            format!(
                "sha: 0000000000000000000000000000000000000000; matches: {matches}; lines: 1; shown: 200; truncated: {truncated}; docs_seen: 1"
            ),
            "{pattern} top={top}: {out}"
        );
        assert_eq!(out.lines().count(), 201, "{pattern} top={top}");
    }
}

/// Пин тестировщика uwuwu#2053 (ревью тестов C-1): без `top`
/// показывается 50 вхождений, total точный.
#[tokio::test]
async fn docs_grep_defaults_to_50_shown_hits() {
    let tools = hub();
    seed_grep_fixture(
        &tools,
        "Projects/uwuwu/Grep default 2053",
        &"TOKEN60".repeat(60),
    )
    .await;

    // Act
    let out = call(&tools, "docs_grep", json!({ "pattern": "TOKEN60" }))
        .await
        .expect("grep");

    // Assert
    assert_eq!(
        grep_fixture_summary(&out),
        "sha: 0000000000000000000000000000000000000000; matches: 60; lines: 1; shown: 50; truncated: yes; docs_seen: 1"
    );
    assert_eq!(out.lines().count(), 51, "сводка и 50 хитов: {out}");
}

/// Пин тестировщика uwuwu#2053 (ревью тестов C-1): игла ровно в 256
/// скаляров принимается в обоих алфавитах — счёт идёт по знакам.
#[tokio::test]
async fn docs_grep_accepts_256_scalar_pattern_in_both_alphabets() {
    let tools = hub();
    for (slug, needle) in [
        ("Projects/uwuwu/Grep ascii 2053", "a".repeat(256)),
        ("Projects/uwuwu/Grep cyrillic 2053", "Ж".repeat(256)),
    ] {
        seed_grep_fixture(&tools, slug, &needle).await;

        // Act
        let out = call(
            &tools,
            "docs_grep",
            json!({ "pattern": needle, "path": slug }),
        )
        .await
        .expect("grep");

        // Assert
        assert_eq!(
            grep_fixture_summary(&out),
            "sha: 0000000000000000000000000000000000000000; matches: 1; lines: 1; shown: 1; truncated: no; docs_seen: 1",
            "{slug}: {out}"
        );
    }
}

/// #2331 (тест-контур): листание ленты окнами по 7 разбивает её без
/// дублей и пропусков; повтор первого окна после прочих даёт то же.
#[tokio::test]
async fn task_get_comments_windows_partition_feed_2331_tester() {
    // Arrange
    let tools = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "title": "пин разбиения ленты 2331", "body": "## Постановка\n\nx\n" }),
    )
    .await
    .expect("create");
    let number = serde_json::from_str::<Value>(&created).expect("квитанция")["number"]
        .as_u64()
        .expect("number");
    for i in 0..23u32 {
        call(
            &tools,
            "task_comment",
            json!({ "number": number, "text": format!("пин2331-{i:02}") }),
        )
        .await
        .expect("comment");
    }
    let markers = |card: &str| -> Vec<u32> {
        let mut found: Vec<(usize, u32)> = Vec::new();
        for i in 0..23u32 {
            if let Some(at) = card.find(&format!("пин2331-{i:02}")) {
                found.push((at, i));
            }
        }
        found.sort_by_key(|(at, _)| *at);
        found.into_iter().map(|(_, i)| i).collect()
    };

    // Act + Assert: окна от свежего края, внутри — возрастание.
    let mut seen: Vec<u32> = Vec::new();
    let mut first_card = String::new();
    for (offset, want) in [
        (0usize, (16..23).collect::<Vec<u32>>()),
        (7, (9..16).collect::<Vec<u32>>()),
        (14, (2..9).collect::<Vec<u32>>()),
        (21, vec![0, 1]),
    ] {
        let card = call(
            &tools,
            "task_get",
            json!({ "number": number, "comments_offset": offset, "comments_limit": 7 }),
        )
        .await
        .expect("окно");
        if offset == 0 {
            first_card = card.clone();
        }
        assert_eq!(markers(&card), want, "offset {offset}: {card}");
        seen.extend(markers(&card));
    }
    seen.sort_unstable();
    assert_eq!(seen, (0..23).collect::<Vec<u32>>(), "разбиение без дублей");
    let again = call(
        &tools,
        "task_get",
        json!({ "number": number, "comments_offset": 0, "comments_limit": 7 }),
    )
    .await
    .expect("повтор");
    assert_eq!(again, first_card, "повтор первого окна идентичен");
}

/// #2331 (тест-контур): края окна — пустая лента без секции, точный
/// конец 500 допустим, нецелые значения и строка — громкие отказы,
/// null трактуется как отсутствие аргумента (прецедент history).
#[tokio::test]
async fn task_get_comments_window_edges_2331_tester() {
    // Arrange
    let tools = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "title": "пин краёв окна 2331", "body": "## Постановка\n\nx\n" }),
    )
    .await
    .expect("create");
    let number = serde_json::from_str::<Value>(&created).expect("квитанция")["number"]
        .as_u64()
        .expect("number");

    // Пустая лента: сдвинутое окно — как прежде, без секции.
    let card = call(
        &tools,
        "task_get",
        json!({ "number": number, "comments_offset": 5, "comments_limit": 3 }),
    )
    .await
    .expect("окно пустой ленты");
    assert!(!card.contains("--- comments"), "секции нет: {card}");

    for i in 0..3u32 {
        call(
            &tools,
            "task_comment",
            json!({ "number": number, "text": format!("край2331-{i}") }),
        )
        .await
        .expect("comment");
    }
    // Конец окна ровно 500 — допустим (пустое окно называет total).
    let card = call(
        &tools,
        "task_get",
        json!({ "number": number, "comments_offset": 490, "comments_limit": 10 }),
    )
    .await
    .expect("конец окна 500");
    assert!(
        card.contains("--- comments (shown 0 of 3; offset 490) ---"),
        "границы у капа: {card}"
    );
    // Нецелые и строковые значения — отказы с именем аргумента.
    for args in [
        json!({ "comments_limit": 2.5 }),
        json!({ "comments_limit": "10" }),
        json!({ "comments_offset": 1.5 }),
    ] {
        let mut full = json!({ "number": number });
        full.as_object_mut()
            .expect("object")
            .extend(args.as_object().expect("object").clone());
        let err = call(&tools, "task_get", full.clone())
            .await
            .expect_err("нецелое значение окна");
        assert!(
            err.contains("comments_"),
            "отказ называет аргумент: {args} -> {err}"
        );
    }
    // Null = аргумента нет: дефолтная карточка со всеми тремя.
    let card = call(
        &tools,
        "task_get",
        json!({ "number": number, "comments_offset": null, "comments_limit": null }),
    )
    .await
    .expect("null-окно");
    assert!(card.contains("край2331-2"), "новейший показан: {card}");
    assert!(card.contains("of 3"), "честный total: {card}");
    // Несуществующая строка с оконными аргументами — отказ, не пустота.
    let err = call(
        &tools,
        "task_get",
        json!({ "number": 987654321u64, "comments_offset": 1 }),
    )
    .await
    .expect_err("нет задачи");
    assert!(!err.is_empty(), "отказ непуст");
}

/// #2331 (контракт п. 7): окно комментариев независимо от окна
/// истории — `limit` истории не режет ленту, окно ленты не трогает историю.
#[tokio::test]
async fn task_get_comments_window_independent_of_history_2331_tester() {
    // Arrange: три версии тела и пять комментариев.
    let tools = hub();
    let created = call(
        &tools,
        "task_create",
        json!({ "title": "пин окна и истории 2331", "body": "## Постановка\n\nпервая\n" }),
    )
    .await
    .expect("create");
    let number = serde_json::from_str::<Value>(&created).expect("квитанция")["number"]
        .as_u64()
        .expect("number");
    for body in ["## Постановка\n\nвторая\n", "## Постановка\n\nтретья\n"]
    {
        call(
            &tools,
            "task_body",
            json!({ "number": number, "body": body }),
        )
        .await
        .expect("body");
    }
    for i in 0..5u32 {
        call(
            &tools,
            "task_comment",
            json!({ "number": number, "text": format!("гист2331-{i}") }),
        )
        .await
        .expect("comment");
    }

    // Act: история урезана до 1, окно ленты — старые два.
    let card = call(
        &tools,
        "task_get",
        json!({
            "number": number, "history": true, "limit": 1,
            "comments_offset": 3, "comments_limit": 2
        }),
    )
    .await
    .expect("get с обоими окнами");
    assert!(
        card.contains("history: shown 1 of 3 edits"),
        "история урезана своим лимитом: {card}"
    );
    assert!(
        card.contains("--- comments (shown 2 of 5; offset 3) ---"),
        "окно ленты своим заголовком: {card}"
    );
    assert!(
        card.contains("гист2331-0") && card.contains("гист2331-1"),
        "старейшие окна показаны: {card}"
    );
    assert!(
        !card.contains("гист2331-4"),
        "новейшие пропущены окном ленты: {card}"
    );
}
