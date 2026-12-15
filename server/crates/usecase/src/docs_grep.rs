//! Точный литеральный поиск по содержимому вики (uwuwu#2053, NFT-1).
//!
//! Единица хита — вхождение, не строка: `env:false` на одной строке пять
//! раз даёт `matches: 5, lines: 1`. Колонка — число Unicode-скаляров до
//! вхождения (не байты), якорь однозначен для кириллического текста.
//! Фрагменты строятся только для первых `top` вхождений: частый шаблон
//! (« », «о») даёт миллионы вхождений, и аллокация на каждое уронила бы CUP.

use crate::{sanitize_slug, UsecaseError};
use std::fmt;
use std::sync::Arc;

/// Предел длины иглы: форма тула, не операционная константа (#1726).
pub const MAX_PATTERN_CHARS: usize = 256;
/// Верхняя граница вывода; большее значение усекается, не отвергается.
pub const MAX_TOP: usize = 200;
/// Дефолт тула.
pub const DEFAULT_TOP: usize = 50;
/// Окно фрагмента с каждой стороны вхождения (скаляры).
pub const FRAGMENT_WINDOW: usize = 160;

/// Один док из снимка: слаг уже без `docs/` и `.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BulkDoc {
    pub slug: String,
    pub content: String,
}

/// Снимок для фильтрации носителем (#2612): корпус в память целиком не
/// читается — адаптер возвращает только доки с иглой, счётчики корпуса и
/// префикса приходят отдельно. Порядок docs — по слагу (COLLATE "C").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrepSnapshot {
    /// Sha снимка (40 hex) — та же формула, что у прежнего полного снимка.
    pub sha: String,
    /// Доков в корпусе целиком: ноль — громкий отказ, не «ничего не найдено».
    pub total_docs: usize,
    /// Доков под префиксом (включая без иглы) — поле docs_seen отчёта.
    pub docs_seen: usize,
    /// Только доки, содержащие иглу, тела целиком.
    pub docs: Vec<BulkDoc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrepRequest {
    /// Литеральная подстрока, регистр важен; regex не поддерживается.
    pub pattern: String,
    /// Префикс слага; пусто — вся вика.
    pub prefix: String,
    /// Кап показываемых вхождений (счёт при этом остаётся полным).
    /// None — аргумент не разбирается как целое; проверка значения здесь же,
    /// чтобы все тексты отказа приходили из одного места.
    pub top: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrepHit {
    pub slug: String,
    /// Нумерация с единицы.
    pub line: usize,
    /// Число Unicode-скаляров до вхождения, ноль — первый скаляр строки.
    pub col: usize,
    pub fragment: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GrepReport {
    /// Sha коммита, прочитанный из префикса архива (40 hex).
    pub sha: String,
    /// Все вхождения — точен при любом усечении.
    pub matches: usize,
    /// Строки, содержащие хотя бы одно вхождение.
    pub lines: usize,
    /// Сколько фрагментов показано.
    pub shown: usize,
    /// Есть вхождения вне показанных.
    pub truncated: bool,
    /// Доков просмотрено (отличает опечатку в префиксе от чистого результата).
    pub docs_seen: usize,
    /// Сколько табов/переводов строк заменено на `<WS>` в слагах и фрагментах.
    pub ws_normalized: usize,
    pub hits: Vec<GrepHit>,
}

/// Отказ тула: плохой ввод или громкий отказ чтения снимка. Частичного
/// ответа нет: ошибка архива никогда не превращается в `matches: 0`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrepError {
    Input(String),
    Source(String),
}

impl fmt::Display for GrepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Input(m) => write!(f, "docs_grep: bad input: {m}"),
            Self::Source(m) => write!(f, "docs_grep: {m}"),
        }
    }
}

impl std::error::Error for GrepError {}

pub struct DocsGrepUseCase {
    pub wiki: Arc<dyn crate::WikiRepo>,
}

impl DocsGrepUseCase {
    pub async fn run(&self, req: &GrepRequest) -> Result<GrepReport, GrepError> {
        if req.pattern.is_empty() {
            return Err(GrepError::Input("pattern is required".into()));
        }
        // Строки режутся по `\n` с отбрасыванием `\r`: многострочная игла
        // не может совпасть, а «чистый ноль» для неё — ложное отсутствие.
        if req.pattern.contains(['\n', '\r']) {
            return Err(GrepError::Input(
                "pattern must be a single line (no newline or carriage return)".into(),
            ));
        }
        if req.pattern.chars().count() > MAX_PATTERN_CHARS {
            return Err(GrepError::Input(format!(
                "pattern exceeds {MAX_PATTERN_CHARS} chars"
            )));
        }
        let Some(top) = req.top else {
            return Err(GrepError::Input("top must be a positive integer".into()));
        };
        if top < 1 {
            return Err(GrepError::Input("top must be >= 1".into()));
        }
        let prefix = sanitize_slug(&req.prefix);
        let snap = self
            .wiki
            .grep_docs(&req.pattern, &prefix)
            .await
            .map_err(|e: UsecaseError| GrepError::Source(e.to_string()))?;
        if !is_sha40(&snap.sha) {
            return Err(GrepError::Source(format!(
                "invalid archive sha «{}»",
                snap.sha
            )));
        }
        // Пустой корпус — отказ при любом префиксе; префикс без совпадений
        // при живом корпусе даёт честный ноль с `docs_seen: 0`.
        if snap.total_docs == 0 {
            return Err(GrepError::Source("wiki snapshot has no docs".into()));
        }
        // Матчер считает по телам с иглой (остальные в счёт не дают);
        // docs_seen берётся из снимка — доков под префиксом больше, чем
        // доков с иглой.
        let mut report = grep_bulk(&snap.docs, &req.pattern, &prefix, top as usize, &snap.sha);
        report.docs_seen = snap.docs_seen;
        Ok(report)
    }
}

/// 40 шестнадцатеричных знаков — sha коммита из префикса архива.
pub fn is_sha40(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Отбор по сегментам: `Experience/pl` не захватывает `Experience/platform`.
pub fn prefix_matches(slug: &str, prefix: &str) -> bool {
    prefix.is_empty() || slug == prefix || slug.starts_with(&format!("{prefix}/"))
}

/// Чистый матчер: без сети и без порта. Тестируется на записанных формах.
pub fn grep_bulk(
    docs: &[BulkDoc],
    pattern: &str,
    prefix: &str,
    top: usize,
    sha: &str,
) -> GrepReport {
    let cap = top.min(MAX_TOP);
    let mut report = GrepReport {
        sha: sha.to_string(),
        ..GrepReport::default()
    };
    for doc in docs {
        if !prefix_matches(&doc.slug, prefix) {
            continue;
        }
        report.docs_seen += 1;
        for (line_idx, raw) in doc.content.split('\n').enumerate() {
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            let mut counted_line = false;
            // `match_indices` даёт неперекрывающиеся вхождения слева направо.
            for (byte_at, _) in line.match_indices(pattern) {
                report.matches += 1;
                if !counted_line {
                    report.lines += 1;
                    counted_line = true;
                }
                if report.hits.len() < cap {
                    let col = line[..byte_at].chars().count();
                    let fragment = fragment(line, byte_at, pattern);
                    let (slug, fragment, ws) = clean_ws(&doc.slug, &fragment);
                    report.ws_normalized += ws;
                    report.hits.push(GrepHit {
                        slug,
                        line: line_idx + 1,
                        col,
                        fragment,
                    });
                }
            }
        }
    }
    report.shown = report.hits.len();
    report.truncated = report.matches > report.shown;
    report
}

/// Окно `160` скаляров до и после иглы; обрезанные края помечаются.
fn fragment(line: &str, byte_at: usize, pattern: &str) -> String {
    let before = &line[..byte_at];
    let after = &line[byte_at + pattern.len()..];
    let before_count = before.chars().count();
    let after_count = after.chars().count();
    let mut out = String::new();
    if before_count > FRAGMENT_WINDOW {
        out.push('…');
    }
    out.extend(
        before
            .chars()
            .skip(before_count.saturating_sub(FRAGMENT_WINDOW)),
    );
    out.push_str(pattern);
    out.extend(after.chars().take(FRAGMENT_WINDOW));
    if after_count > FRAGMENT_WINDOW {
        out.push('…');
    }
    out
}

/// Таб и перевод строки в полях ломают разбор по табуляциям.
fn clean_ws(slug: &str, fragment: &str) -> (String, String, usize) {
    let scrub = |s: &str| -> (String, usize) {
        let mut n = 0;
        let mut out = String::with_capacity(s.len());
        for ch in s.chars() {
            if matches!(ch, '\t' | '\n' | '\r') {
                out.push_str("<WS>");
                n += 1;
            } else {
                out.push(ch);
            }
        }
        (out, n)
    };
    let (clean_slug, a) = scrub(slug);
    let (clean_fragment, b) = scrub(fragment);
    (clean_slug, clean_fragment, a + b)
}

/// Первая строка — сводка, дальше `slug<TAB>line<TAB>col<TAB>fragment`.
/// `ws_normalized` добавляется только при реальной подстановке: записанная
/// форма чистого ответа остаётся шестью полями сводки.
pub fn format_report(report: &GrepReport) -> String {
    let mut head = format!(
        "sha: {}; matches: {}; lines: {}; shown: {}; truncated: {}; docs_seen: {}",
        report.sha,
        report.matches,
        report.lines,
        report.shown,
        if report.truncated { "yes" } else { "no" },
        report.docs_seen
    );
    if report.ws_normalized > 0 {
        head.push_str(&format!("; ws_normalized: {}", report.ws_normalized));
    }
    let mut out = Vec::with_capacity(report.hits.len() + 1);
    out.push(head);
    for hit in &report.hits {
        out.push(format!(
            "{}\t{}\t{}\t{}",
            hit.slug, hit.line, hit.col, hit.fragment
        ));
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "ba9fbdbf00000000000000000000000000000000";

    fn doc(slug: &str, content: &str) -> BulkDoc {
        BulkDoc {
            slug: slug.into(),
            content: content.into(),
        }
    }

    #[test]
    fn recorded_form_counts_occurrences_not_lines() {
        // Записанная форма: 17 доков, 32 строки, 43 вхождения `env:false`
        // (по одному в 21 строке и по два в 11).
        let mut line_no = 0;
        let docs: Vec<BulkDoc> = (0..17)
            .map(|i| {
                let lines = if i < 15 { 2 } else { 1 };
                let mut content = String::new();
                for line in 0..lines {
                    line_no += 1;
                    let needle = if line_no <= 11 {
                        "env:false env:false"
                    } else {
                        "env:false"
                    };
                    content.push_str(&format!("строка {i}/{line} {needle}\n"));
                }
                doc(&format!("Projects/uwuwu/doc-{i:02}"), &content)
            })
            .collect();
        let report = grep_bulk(&docs, "env:false", "", 50, SHA);
        assert_eq!(report.matches, 43);
        assert_eq!(report.lines, 32);
        assert_eq!(report.docs_seen, 17);
        assert_eq!(report.shown, 43);
        assert!(!report.truncated);
    }

    #[test]
    fn five_occurrences_on_one_line_have_five_columns() {
        let docs = vec![doc(
            "Experience/A",
            "a env:false b env:false c env:false d env:false e env:false",
        )];
        let report = grep_bulk(&docs, "env:false", "", 50, SHA);
        assert_eq!((report.matches, report.lines), (5, 1));
        assert_eq!(
            report.hits.iter().map(|h| h.col).collect::<Vec<_>>(),
            vec![2, 14, 26, 38, 50]
        );
    }

    #[test]
    fn column_counts_scalars_not_bytes() {
        // АDR-041, строка 23: скалярные колонки 5, 225, 569, 707, 852
        // против байтовых 5, 330, 841, 1030, 1262 — шаг заполнителя «Ж»
        // (1 скаляр / 2 байта) делает расхождение наблюдаемым.
        let needle = "x";
        let mut line = "a".repeat(5);
        line.push_str(needle);
        for scalars in [219, 343, 137, 144] {
            line.push_str(&"Ж".repeat(scalars));
            line.push_str(needle);
        }
        let report = grep_bulk(
            &[doc("Projects/uwuwu/ADR/ADR-041", &line)],
            needle,
            "",
            50,
            SHA,
        );
        assert_eq!(
            report.hits.iter().map(|h| h.col).collect::<Vec<_>>(),
            vec![5, 225, 569, 707, 852]
        );
        // Те же позиции в байтах расходятся — отсюда и нужен скалярный
        // якорь; точные байты живой строки 23 — 5, 330, 841, 1030, 1262.
        let byte_cols: Vec<usize> = line.match_indices(needle).map(|(at, _)| at).collect();
        assert_eq!(byte_cols, vec![5, 444, 1131, 1406, 1695]);
        assert!(byte_cols[1..].iter().any(|b| *b > 225));
    }

    #[test]
    fn truncation_keeps_exact_total_and_bounded_hits() {
        let line = "env:false ".repeat(100_000);
        let report = grep_bulk(
            &[doc("Experience/frequent", &line)],
            "env:false",
            "",
            50,
            SHA,
        );
        assert_eq!(report.matches, 100_000);
        assert_eq!(report.shown, 50);
        assert_eq!(report.hits.len(), 50);
        assert!(report.truncated);
        assert!(format_report(&report).lines().count() == 51);
    }

    #[test]
    fn prefix_is_segment_wise_and_zero_is_honest() {
        let docs = vec![
            doc("Experience/platform/ops", "env:false"),
            doc("Experience/pl", "env:false"),
        ];
        let report = grep_bulk(&docs, "env:false", "Experience/pl", 50, SHA);
        assert_eq!((report.matches, report.docs_seen), (1, 1));
        let miss = grep_bulk(&docs, "env:false", "Projects/uwuwu", 50, SHA);
        assert_eq!((miss.matches, miss.docs_seen), (0, 0));
        assert!(!miss.truncated);
    }

    #[test]
    fn whitespace_in_slug_and_fragment_is_scrubbed() {
        let docs = vec![doc("Bad\tslug", "до\ttenv:false после")];
        let report = grep_bulk(&docs, "env:false", "", 50, SHA);
        assert_eq!(report.ws_normalized, 2);
        let text = format_report(&report);
        assert!(text.contains("; ws_normalized: 2"));
        assert!(text.contains("Bad<WS>slug\t1\t"));
        // разбор по первым трём табуляциям: четвёртого поля нет
        assert_eq!(text.lines().nth(1).expect("hit").split('\t').count(), 4);
    }

    #[test]
    fn window_is_marked_on_both_edges() {
        let line = format!("{}env:false{}", "а".repeat(200), "б".repeat(200));
        let report = grep_bulk(&[doc("Experience/A", &line)], "env:false", "", 50, SHA);
        let frag = &report.hits[0].fragment;
        assert!(frag.starts_with('…') && frag.ends_with('…'));
        assert_eq!(frag.chars().count(), 160 + 9 + 160 + 2);
    }

    #[test]
    fn bad_input_is_refused_before_port() {
        use crate::WikiRepo;
        use async_trait::async_trait;
        struct PanicWiki;
        #[async_trait]
        impl WikiRepo for PanicWiki {
            async fn grep_docs(
                &self,
                _pattern: &str,
                _prefix: &str,
            ) -> crate::UsecaseResult<GrepSnapshot> {
                panic!("порт не должен читаться при плохом вводе")
            }
            async fn read_doc(&self, _slug: &str) -> crate::UsecaseResult<Option<String>> {
                panic!("порт не должен читаться при плохом вводе")
            }
            async fn list_docs(&self, _prefix: &str) -> crate::UsecaseResult<Vec<String>> {
                panic!("порт не должен читаться при плохом вводе")
            }
            async fn doc_shas(&self) -> crate::UsecaseResult<Vec<(String, String)>> {
                panic!("порт не должен читаться при плохом вводе")
            }
            async fn write_doc(&self, _s: &str, _c: &str, _m: &str) -> crate::UsecaseResult<()> {
                panic!("порт не должен читаться при плохом вводе")
            }
            async fn append_doc(
                &self,
                _s: &str,
                _l: &str,
                _m: &str,
                _n: &str,
            ) -> crate::UsecaseResult<crate::AppendOutcome> {
                panic!("порт не должен читаться при плохом вводе")
            }
        }
        let usecase = DocsGrepUseCase {
            wiki: Arc::new(PanicWiki),
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(async {
            let empty = usecase
                .run(&GrepRequest {
                    pattern: String::new(),
                    prefix: String::new(),
                    top: Some(50),
                })
                .await
                .expect_err("отказ");
            assert_eq!(empty, GrepError::Input("pattern is required".into()));
            let zero = usecase
                .run(&GrepRequest {
                    pattern: "x".into(),
                    prefix: String::new(),
                    top: Some(0),
                })
                .await
                .expect_err("отказ");
            assert_eq!(zero, GrepError::Input("top must be >= 1".into()));
            let not_int = usecase
                .run(&GrepRequest {
                    pattern: "x".into(),
                    prefix: String::new(),
                    top: None,
                })
                .await
                .expect_err("нецелое — отказ до чтения");
            assert_eq!(
                not_int,
                GrepError::Input("top must be a positive integer".into())
            );
            for needle in ["env:false\nx", "env:false\r", "a\nb"] {
                let multiline = usecase
                    .run(&GrepRequest {
                        pattern: needle.into(),
                        prefix: String::new(),
                        top: Some(50),
                    })
                    .await
                    .expect_err("многострочная игла — отказ до чтения");
                assert!(
                    matches!(&multiline, GrepError::Input(m) if m.contains("single line")),
                    "{needle:?}: {multiline:?}"
                );
            }
        });
    }

    #[test]
    fn port_without_snapshot_refuses_loudly() {
        use crate::WikiRepo;
        use async_trait::async_trait;
        struct EmptyWiki;
        #[async_trait]
        impl WikiRepo for EmptyWiki {
            async fn read_doc(&self, _slug: &str) -> crate::UsecaseResult<Option<String>> {
                Ok(None)
            }
            async fn list_docs(&self, _prefix: &str) -> crate::UsecaseResult<Vec<String>> {
                Ok(Vec::new())
            }
            async fn doc_shas(&self) -> crate::UsecaseResult<Vec<(String, String)>> {
                Ok(Vec::new())
            }
            async fn write_doc(&self, _s: &str, _c: &str, _m: &str) -> crate::UsecaseResult<()> {
                Ok(())
            }
            async fn append_doc(
                &self,
                _s: &str,
                _l: &str,
                _m: &str,
                _n: &str,
            ) -> crate::UsecaseResult<crate::AppendOutcome> {
                unimplemented!()
            }
        }
        let usecase = DocsGrepUseCase {
            wiki: Arc::new(EmptyWiki),
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let err = rt.block_on(usecase.run(&GrepRequest {
            pattern: "env:false".into(),
            prefix: "Projects/uwuwu".into(),
            top: Some(50),
        }));
        assert!(matches!(err, Err(GrepError::Source(_))), "{err:?}");
    }

    #[test]
    fn empty_snapshot_from_port_refuses_instead_of_a_clean_zero() {
        use crate::UsecaseResult;
        use crate::WikiRepo;
        use async_trait::async_trait;
        struct EmptySnapshotWiki;
        #[async_trait]
        impl WikiRepo for EmptySnapshotWiki {
            async fn grep_docs(
                &self,
                _pattern: &str,
                _prefix: &str,
            ) -> UsecaseResult<GrepSnapshot> {
                Ok(GrepSnapshot {
                    sha: SHA.into(),
                    total_docs: 0,
                    docs_seen: 0,
                    docs: Vec::new(),
                })
            }
            async fn read_doc(&self, _slug: &str) -> crate::UsecaseResult<Option<String>> {
                unimplemented!("не читается")
            }
            async fn list_docs(&self, _prefix: &str) -> crate::UsecaseResult<Vec<String>> {
                unimplemented!("не читается")
            }
            async fn doc_shas(&self) -> crate::UsecaseResult<Vec<(String, String)>> {
                unimplemented!("не читается")
            }
            async fn write_doc(&self, _s: &str, _c: &str, _m: &str) -> crate::UsecaseResult<()> {
                unimplemented!("не читается")
            }
            async fn append_doc(
                &self,
                _s: &str,
                _l: &str,
                _m: &str,
                _n: &str,
            ) -> crate::UsecaseResult<crate::AppendOutcome> {
                unimplemented!("не читается")
            }
        }
        let usecase = DocsGrepUseCase {
            wiki: Arc::new(EmptySnapshotWiki),
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let err = rt
            .block_on(usecase.run(&GrepRequest {
                pattern: "env:false".into(),
                prefix: String::new(),
                top: Some(50),
            }))
            .expect_err("пустой снимок не должен выглядеть как «ничего не найдено»");
        assert_eq!(err, GrepError::Source("wiki snapshot has no docs".into()));
    }
}
