//! uwuwu#3090 (пакет uwuwu#3145): NFT-1 в методичке дримера называет
//! запрет литерала рядом с подставленной цитатой внутри одних кавычек.
//! Инстанс 24.12.2026: срез дампа без конечного маркера вернул сообщение
//! целиком, шаблон строки добавил литерал внутрь кавычек. Потеря клаузы
//! или её переформулировка — красный пин до мержа.

use super::{agent_doc, assert_clauses};

#[test]
fn dreamer_def_pins_no_literal_inside_verbatim_quotes_3090() {
    let dreamer = agent_doc("dreamer");
    assert_clauses(
        &dreamer,
        "dreamer",
        &[
            "a slice of the dump, never retyped",
            "no literal is inserted next to the cut quote inside one pair of quotes",
            "the slice goes into the quotes as is, a gloss stands outside them",
            "mark the quote «по записи» with the record address",
        ],
    );
}
