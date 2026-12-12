//! Документационный захват (#2371, UC-4): пишущий контур по образцу
//! foilcap без cucumber — один тест обходит инвентарь `DOC_SCREENS`
//! из common и пишет PNG в `tests/doc_screenshots/`.
//! Блесн: `UPDATE_SNAPSHOTS=1 cargo test --test doc_capture`.
//! Полноту каталога проверяет отдельный читающий `doc_contract.rs`.
mod common;
use common::{capture_doc, DOC_SCREENS};

#[test]
fn capture_all_doc_screens() {
    for screen in DOC_SCREENS {
        capture_doc(screen);
    }
}
