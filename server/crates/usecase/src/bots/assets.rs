//! Нормализация имён ассетов бота — контракт `BotAssetStore`
//! (#1171): из сырого file_name юзера строится безопасный одно-компонент
//! имени файла. Чистка — общая с blob-каналом (`blobs::clean_asset_name`,
//! #2318 S1); здесь остаётся только бот-фолбэк по типу медиа.

use super::ports::MediaKind;
use crate::blobs::clean_asset_name;

/// Нормализованное имя файла ассета: один компонент, безопасные байты,
/// непустое; вырожденное имя → фолбэк по типу медиа.
pub fn normalize_asset_name(raw: Option<&str>, kind: MediaKind, stamp: &str) -> String {
    match clean_asset_name(raw) {
        Some(n) => n,
        None => match kind {
            MediaKind::Photo => format!("photo-{stamp}.jpg"),
            MediaKind::Document | MediaKind::Other => format!("file-{stamp}.bin"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_name_passes_through() {
        assert_eq!(
            normalize_asset_name(Some("скрин.png"), MediaKind::Document, "111"),
            "скрин.png"
        );
    }

    #[test]
    fn path_separators_flatten_to_single_component() {
        // гвард path traversal: сепараторы → '_', компоненты сплющены
        assert_eq!(
            normalize_asset_name(Some("../../etc/passwd"), MediaKind::Document, "1"),
            ".._.._etc_passwd"
        );
        assert_eq!(
            normalize_asset_name(Some("a\\b\\c.png"), MediaKind::Document, "1"),
            "a_b_c.png"
        );
    }

    #[test]
    fn degenerate_names_fall_back_by_kind() {
        assert_eq!(
            normalize_asset_name(Some(".."), MediaKind::Photo, "111"),
            "photo-111.jpg"
        );
        assert_eq!(
            normalize_asset_name(Some("  "), MediaKind::Document, "222"),
            "file-222.bin"
        );
        assert_eq!(
            normalize_asset_name(None, MediaKind::Photo, "333"),
            "photo-333.jpg"
        );
    }

    #[test]
    fn control_chars_neutralized_and_trimmed() {
        assert_eq!(
            normalize_asset_name(Some("\u{7}x\u{1f}y.png"), MediaKind::Document, "1"),
            "_x_y.png"
        );
    }

    #[test]
    fn long_name_truncated_on_char_boundary() {
        let long = "я".repeat(200); // 400 байт
        let out = normalize_asset_name(Some(&long), MediaKind::Document, "1");
        assert!(out.len() <= 120, "len={}", out.len());
        // граница символа: строка валидна
        assert_eq!(out.chars().count(), 60);
    }
}
