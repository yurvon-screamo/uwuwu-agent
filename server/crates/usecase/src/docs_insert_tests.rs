//! Пины чистой функции #2614: max только по первой ячейке, якорь и
//! плейсхолдер, CRLF, мультисет-дифф-гард с fences.
use super::*;

const SPEC: &str = "# Спека\n\n| ID | Рамка | Источник |\n|---|---|---|\n\
| UC-1 | а | (в) инстанс |\n| UC-007 | б | UC-999 в прозе |\n\
| NFT-3 | в | x |\n| US-2 | г | y |\n\nУпоминание UC-500 прозой.\n";

#[test]
fn max_ignores_prose_and_other_classes_and_pads() {
    let p = plan_insert(SPEC, "| UC-007 |", IdClass::Uc, "| {id} | новая | z |").expect("plan");
    assert_eq!(
        p.issued_id, "UC-8",
        "UC-007 читается как 7, проза UC-999/500 не считается"
    );
    assert!(p
        .next
        .contains("| UC-007 | б | UC-999 в прозе |\n| UC-8 | новая | z |\n"));
    let n = plan_insert(SPEC, "| NFT-3 |", IdClass::Nft, "| {id} | н | z |").expect("nft");
    assert_eq!(n.issued_id, "NFT-4");
}

#[test]
fn empty_class_starts_at_one_and_fence_rows_do_not_count() {
    let doc = "```\n| UC-50 |\n```\n| US-1 | a |\n";
    let p = plan_insert(doc, "| US-1 |", IdClass::Uc, "| {id} | x |").expect("plan");
    assert_eq!(p.issued_id, "UC-1");
}

#[test]
fn explicit_number_and_missing_placeholder_refused() {
    for t in [
        "| UC-134 | дубль |",
        "| просто | строка |",
        "| {id} | {id} |",
    ] {
        let e = plan_insert(SPEC, "| UC-1 |", IdClass::Uc, t).expect_err("отказ");
        assert!(matches!(e, InsertRefusal::IdPlaceholder(_)), "{t}: {e:?}");
    }
    let e = plan_insert(SPEC, "| UC-1 |", IdClass::Uc, "| UC-{id} | x |").expect_err("форма");
    assert!(matches!(e, InsertRefusal::RowShape(_)), "{e:?}");
}

#[test]
fn anchor_not_found_and_multi_carry_lines() {
    let e = plan_insert(SPEC, "нет такого", IdClass::Uc, "| {id} | x |").expect_err("nf");
    assert_eq!(e, InsertRefusal::AnchorNotFound);
    let msg = e.message("s", SPEC);
    assert!(
        msg.contains("anchor-not-found") && msg.contains(&doc_hash40(SPEC)),
        "{msg}"
    );
    let doc = "| UC-1 |\n| UC-1 |\n";
    let e = plan_insert(doc, "| UC-1 |", IdClass::Uc, "| {id} | x |").expect_err("multi");
    assert_eq!(e, InsertRefusal::AnchorMulti(vec![1, 2]));
}

#[test]
fn crlf_anchor_line_keeps_crlf_and_other_bytes() {
    let doc = "| UC-1 | а |\r\n| UC-2 | б |\r\n";
    let p = plan_insert(doc, "| UC-2 |", IdClass::Uc, "| {id} | в |").expect("crlf");
    assert_eq!(p.issued_id, "UC-3");
    assert_eq!(p.next, "| UC-1 | а |\r\n| UC-2 | б |\r\n| UC-3 | в |\r\n");
    assert_eq!(p.anchor_line, 2);
}

#[test]
fn own_row_other_class_first_cell_is_row_shape() {
    let e = plan_insert(SPEC, "| UC-1 |", IdClass::Uc, "| {id} | x |").expect("ok");
    assert_eq!(e.issued_id, "UC-8");
    // Шаблон чужого класса: подстановка даст NFT-N в первой ячейке при классе UC.
    let e = plan_insert(SPEC, "| UC-1 |", IdClass::Uc, "| NFT-{id} | x |").expect_err("чужой");
    assert!(matches!(e, InsertRefusal::RowShape(_)), "{e:?}");
}

#[test]
fn duplicate_guard_worsening_only() {
    let before = "# Д\n\n| UC-1 | а |\n| UC-2 | б |\n";
    let dup = format!("{before}| UC-1 | дубль |\n");
    let d = duplicate_worsening(before, &dup).expect("ухудшение");
    assert_eq!((d.id.as_str(), d.before, d.after), ("UC-1", 1, 2));
    assert!(duplicate_message("s", &d).contains("duplicate-id"));
    // Предсуществующий дубль без ухудшения проходит.
    assert!(duplicate_worsening(&dup, &dup).is_none());
    let third = format!("{dup}| UC-1 | ещё |\n");
    assert!(duplicate_worsening(&dup, &third).is_some());
    // Удаление дубля не блокируется; новый номер не блокируется.
    assert!(duplicate_worsening(&dup, before).is_none());
    assert!(duplicate_worsening(before, &format!("{before}| UC-3 | в |\n")).is_none());
    // Дубль внутри нового дока (before пуст) и UC-007==UC-7.
    assert!(duplicate_worsening("", "| UC-7 | a |\n| UC-007 | b |\n").is_some());
    // Строки в fence не считаются.
    assert!(
        duplicate_worsening(before, &format!("{before}```\n| UC-1 |\n| UC-1 |\n```\n")).is_none()
    );
    // Проза и колонка источника не считаются.
    assert!(
        duplicate_worsening(before, &format!("{before}UC-1 UC-1\n| UC-9 | UC-1 |\n")).is_none()
    );
}

#[test]
fn multiline_anchor_inserts_after_last_line() {
    let doc = "| UC-1 | а |\nпродолжение\n| UC-2 | б |\n";
    let p = plan_insert(
        doc,
        "| UC-1 | а |\nпродолжение",
        IdClass::Uc,
        "| {id} | в |",
    )
    .expect("multi-line");
    assert!(
        p.next.contains("продолжение\n| UC-3 | в |\n| UC-2 |"),
        "{}",
        p.next
    );
    assert_eq!(p.anchor_line, 2);
}

#[test]
fn nested_four_backtick_fence_does_not_flip_parity() {
    // Ревью-раунд 1 (Common): вложенный 3-backtick пример внутри
    // 4-backtick блока не закрывает блок; строки после блока считаются.
    let doc =
        "````\n```\n| UC-50 | пример |\n```\n| UC-51 | пример |\n````\n| UC-1 | настоящая |\n";
    let p =
        plan_insert(doc, "| UC-1 | настоящая |", IdClass::Uc, "| {id} | новая |").expect("plan");
    assert_eq!(
        p.issued_id, "UC-2",
        "примеры UC-50/51 не посчитаны, настоящая UC-1 — max"
    );
    // Закрытие короче открывающего прогона не закрывает.
    let doc2 = "````\n| UC-50 | пример |\n```\n| UC-51 | пример |\n````\n| UC-1 | настоящая |\n";
    let p2 = plan_insert(
        doc2,
        "| UC-1 | настоящая |",
        IdClass::Uc,
        "| {id} | новая |",
    )
    .expect("plan2");
    assert_eq!(p2.issued_id, "UC-2");
    // Дифф-гард: дубль-примерами внутри вложенного fence не считается…
    let before = "| UC-1 | а |\n";
    let after = format!("{before}````\n```\n| UC-1 | пример |\n````\n| UC-9 | новая |\n");
    assert!(
        duplicate_worsening(before, &after).is_none(),
        "примеры UC-1 в fence"
    );
    // …а настоящий дубль после блока — считается.
    let after2 = format!("{after}| UC-1 | дубль |\n");
    assert!(duplicate_worsening(before, &after2).is_some());
}

#[test]
fn overflow_of_number_space_refused() {
    let doc = "| UC-18446744073709551615 | max |\n";
    let e = plan_insert(doc, "| UC-18", IdClass::Uc, "| {id} | x |").expect_err("overflow");
    assert_eq!(e, InsertRefusal::Overflow);
}
