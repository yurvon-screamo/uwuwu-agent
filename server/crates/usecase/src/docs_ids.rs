//! Парсинг глобальных ID таблиц (#2614): первая ячейка строки целиком
//! `<US|UC|NFT>-<цифры>`, строки внутри code fences не читаются.
//! Тот же парсинг кормит выдачу номера (`docs_insert`) и мультисет
//! дифф-гарда generic-записи (S5/NFT-1). Дифф-гард стоит на путях
//! `docs_write`/`docs_edit`/`docs_append`; явное исключение — UI-кроны
//! (`ui_crons`): структурированная генерация cron-мастеров через прямой
//! `write_doc` минуя юзкейс записи вики (журнальные слаги, тело —
//! свободный текст формы, не таблица требований).
use std::collections::HashMap;

/// Класс глобального ID таблицы; строгий разбор — прочее громкий отказ выше.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdClass {
    Us,
    Uc,
    Nft,
}
impl IdClass {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "US" => Some(Self::Us),
            "UC" => Some(Self::Uc),
            "NFT" => Some(Self::Nft),
            _ => None,
        }
    }
    pub fn prefix(self) -> &'static str {
        match self {
            Self::Us => "US",
            Self::Uc => "UC",
            Self::Nft => "NFT",
        }
    }
}

/// Токен версии дока: первые 40 hex sha256 (тот же, что `db::doc_hash`).
pub fn doc_hash40(content: &str) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(content.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    hex[..40].to_string()
}

/// Ухудшение счёта дубля: ID, счёт до и после.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateWorsening {
    pub id: String,
    pub before: usize,
    pub after: usize,
}

pub(crate) fn canonical_digits(digits: &str) -> String {
    let t = digits.trim_start_matches('0');
    if t.is_empty() {
        "0".to_string()
    } else {
        t.to_string()
    }
}

/// Первая ячейка строки — `<CLASS>-<цифры>` целиком; иначе None.
pub(crate) fn first_cell_id(line: &str) -> Option<(IdClass, &str)> {
    let line = line.trim_start();
    if !line.starts_with('|') {
        return None;
    }
    let cell = line.split('|').nth(1)?.trim();
    for class in [IdClass::Us, IdClass::Uc, IdClass::Nft] {
        if let Some(rest) = cell.strip_prefix(class.prefix()) {
            if let Some(digits) = rest.strip_prefix('-') {
                if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                    return Some((class, digits));
                }
            }
        }
    }
    None
}

/// Прогон fence-символа в начале строки: (символ, длина прогона, остаток).
fn fence_run(t: &str) -> Option<(char, usize, &str)> {
    let ch = t.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let len = t.chars().take_while(|c| *c == ch).count();
    (len >= 3).then_some((ch, len, &t[len..]))
}

/// Строки вне code fences. Открывающий прогон запоминается с длиной:
/// закрывает блок только тот же символ прогоном не короче открывающего
/// и без info-строки (markdown-семантика) — вложенный 3-backtick пример
/// внутри 4-backtick блока паритет не флипает.
pub(crate) fn fence_free_lines(content: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    for line in content.lines() {
        if let Some((ch, len, rest)) = fence_run(line.trim_start()) {
            match fence {
                None => fence = Some((ch, len)),
                Some((fc, fl)) if ch == fc && len >= fl && rest.trim().is_empty() => {
                    fence = None;
                }
                Some(_) => {}
            }
            continue;
        }
        if fence.is_none() {
            out.push(line);
        }
    }
    out
}

/// Мультисет канонических ID первой ячейки (`UC-007` и `UC-7` — один ключ).
pub fn id_multiset(content: &str) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for line in fence_free_lines(content) {
        if let Some((class, digits)) = first_cell_id(line) {
            let id = format!("{}-{}", class.prefix(), canonical_digits(digits));
            *counts.entry(id).or_insert(0) += 1;
        }
    }
    counts
}

/// Дифф-гард (S5): первое (по ID) ухудшение — счёт вырос и стал больше одного.
pub fn duplicate_worsening(before: &str, after: &str) -> Option<DuplicateWorsening> {
    let b = id_multiset(before);
    let a = id_multiset(after);
    let mut ids: Vec<&String> = a.keys().collect();
    ids.sort();
    for id in ids {
        let after_n = a[id];
        let before_n = b.get(id).copied().unwrap_or(0);
        if after_n > before_n && after_n > 1 {
            return Some(DuplicateWorsening {
                id: id.clone(),
                before: before_n,
                after: after_n,
            });
        }
    }
    None
}

/// Текст отказа дифф-гарда.
pub fn duplicate_message(slug: &str, d: &DuplicateWorsening) -> String {
    format!(
        "refused: duplicate-id — «{slug}»: {} count {}→{}; nothing was written",
        d.id, d.before, d.after
    )
}

/// Число строк контента (пустой — 0); квитанции before/after.
pub fn line_count(content: &str) -> usize {
    if content.is_empty() {
        0
    } else {
        content.lines().count()
    }
}
