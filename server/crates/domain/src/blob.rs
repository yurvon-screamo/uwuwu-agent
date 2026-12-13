//! Ключ объекта blob-канала (#1292): валидный путь в приватном S3-бакете.

/// Ключ объекта blob-канала. Канон записи:
/// `blobs/<project>/<task|misc>/<id>-<filename>`; `<id>` — sha8 байтов для
/// data_base64 и UUID для резервирования presigned PUT. Legacy `assets/…`
/// (вложения, перенесённые из репо hub в бакет, #1365) легальны только на
/// чтении — `parse_read`. Гарды: сегменты непустые и без `.`/`..`, без
/// обратных слэшей и управляющих символов. Пробелы и кириллица в имени
/// файла легальны — транспорты percent-encode путь сами.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobKey(String);

impl BlobKey {
    /// Валидирующий парсер канона: `blobs/…` или None.
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        Self::guarded(raw, raw.strip_prefix("blobs/")?)
    }

    /// Парсер чтения: канон `blobs/…` или legacy `assets/…`. Односторонний:
    /// канон строят `place()` и `reserve()`; в пресайн-режиме объект пишет
    /// агент напрямую, сервер только подписывает ключ.
    pub fn parse_read(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        let rest = raw
            .strip_prefix("blobs/")
            .or_else(|| raw.strip_prefix("assets/"))?;
        Self::guarded(raw, rest)
    }

    /// Общие гарды пути: без обратных слэшей и управляющих символов, без
    /// хвостового слэша; сегменты непустые и без `.`/`..`.
    fn guarded(raw: &str, rest: &str) -> Option<Self> {
        let safe = !raw.contains('\\')
            && !raw.ends_with('/')
            && !raw.chars().any(char::is_control)
            && rest
                .split('/')
                .all(|segment| !segment.is_empty() && segment != "." && segment != "..");
        safe.then(|| Self(raw.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Идентификатор вложения (#2374): uuid v4, адрес вечного URL
/// `/attachments/<id>`. Парсер валидирует форму без внешних зависимостей
/// (домен — ноль крейтов): 8-4-4-4-12 hex, версия 4 и вариант [89ab].
/// Генерация — uuid-крейт юзкейс-слоя, домен только проверяет канон.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AttachmentId(String);

impl AttachmentId {
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        let bytes = raw.as_bytes();
        let wellformed = bytes.len() == 36
            && bytes.iter().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => *b == b'-',
                14 => *b == b'4',
                19 => matches!(*b, b'8' | b'9' | b'a' | b'b' | b'A' | b'B'),
                _ => b.is_ascii_hexdigit(),
            });
        wellformed.then(|| Self(raw.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_key_parses_with_cyrillic_and_spaces() {
        let key = BlobKey::parse("blobs/uwuwu/1292/a1b2c3d4-скрин от МПНЧ.png");
        assert!(key.is_some(), "канонический ключ валиден");
        assert!(BlobKey::parse("blobs/uwuwu/misc/a1b2c3d4-x.png").is_some());
    }

    #[test]
    fn read_parser_accepts_legacy_assets_and_canonical_keys() {
        assert!(
            BlobKey::parse_read("assets/task-1325/dash-cam-buttons.png").is_some(),
            "legacy-ключ перенесённого вложения читается"
        );
        assert!(
            BlobKey::parse_read("blobs/uwuwu/1292/a1b2c3d4-x.png").is_some(),
            "канон читается тем же парсером"
        );
    }

    #[test]
    fn legacy_prefix_is_read_only() {
        assert!(
            BlobKey::parse("assets/task-1325/x.png").is_none(),
            "канон-парсер put-пути legacy не принимает"
        );
        assert!(
            BlobKey::parse_read("blobsa/x").is_none(),
            "чужой префикс мимо обоих префиксов"
        );
    }

    #[test]
    fn read_parser_rejects_junk_paths() {
        assert!(BlobKey::parse_read("assets/../etc").is_none(), "traversal");
        assert!(BlobKey::parse_read("assets//x").is_none(), "пустой сегмент");
        assert!(BlobKey::parse_read("assets/").is_none(), "хвостовой слэш");
        assert!(
            BlobKey::parse_read("assets/a\\b").is_none(),
            "обратный слэш"
        );
        assert!(
            BlobKey::parse_read("assets/a\tb").is_none(),
            "control-символ"
        );
        assert!(BlobKey::parse_read("assets/./x").is_none(), "точка-сегмент");
    }

    #[test]
    fn attachment_id_parses_only_uuid_v4_shape() {
        let id = AttachmentId::parse("3f8a1c2e-4b5d-4e6f-8a9b-0c1d2e3f4a5b").expect("v4 валиден");
        assert_eq!(id.as_str(), "3f8a1c2e-4b5d-4e6f-8a9b-0c1d2e3f4a5b");
        assert_eq!(
            AttachmentId::parse("3F8A1C2E-4B5D-4E6F-8A9B-0C1D2E3F4A5B")
                .expect("верхний регистр")
                .as_str(),
            "3f8a1c2e-4b5d-4e6f-8a9b-0c1d2e3f4a5b"
        );
        for junk in [
            "3f8a1c2e-4b5d-1e6f-8a9b-0c1d2e3f4a5b", // не версия 4
            "3f8a1c2e-4b5d-4e6f-1a9b-0c1d2e3f4a5b", // вариант вне [89ab]
            "3f8a1c2e4b5d4e6f8a9b0c1d2e3f4a5b",
            "not-a-uuid",
            "../etc/passwd",
            "",
        ] {
            assert!(
                AttachmentId::parse(junk).is_none(),
                "мусор отклонён: {junk}"
            );
        }
    }

    #[test]
    fn traversal_and_junk_paths_are_rejected() {
        assert!(BlobKey::parse("blobs/uwuwu/../etc").is_none(), "traversal");
        assert!(BlobKey::parse("/etc/passwd").is_none(), "чужой префикс");
        assert!(
            BlobKey::parse("misc/a1b2c3d4-x.png").is_none(),
            "нет blobs/"
        );
        assert!(BlobKey::parse("blobs//x").is_none(), "пустой сегмент");
        assert!(BlobKey::parse("blobs/uwuwu/").is_none(), "хвостовой слэш");
        assert!(BlobKey::parse("blobs/a\\b").is_none(), "обратный слэш");
        assert!(BlobKey::parse("blobs/a\tb").is_none(), "control-символ");
        assert!(BlobKey::parse("blobs/./x").is_none(), "точка-сегмент");
    }
}
