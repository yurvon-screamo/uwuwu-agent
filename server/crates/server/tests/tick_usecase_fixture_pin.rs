//! Пин uwuwu#2759: поля `TickUseCase` без сценовых override в литералах
//! `tick_tests` задаются ровно один раз — в примитиве `fixtures.rs`. Новое
//! поле структуры обязано быть классифицировано здесь: override или singleton.

/// Поля, которые сцены вправе задавать в литералах поверх базы (отличаются
/// от эталона или держат локальный хэндл тождества).
const OVERRIDE_FIELDS: &str = "board sessions prs clock state models boot_ms quota";
/// Поля с единственным литеральным присваиванием в `tick_tests`:
/// `master_ci`/`writer` сцены ставят мутацией после сборки.
const SINGLETON_FIELDS: &str =
    "master_ci writer fast_pair_policy rate_limit_streaks peak_continued_sessions rate_limit_fallbacks turn_returns";
const PRIMITIVE_PATH: &str = "tick_tests/fixtures.rs";

fn classified(list: &str, field: &str) -> bool {
    list.split_whitespace().any(|f| f == field)
}

/// Имена полей из объявления `pub struct TickUseCase { ... }`.
fn struct_fields(src: &str) -> Vec<String> {
    src.lines()
        .skip_while(|l| l.trim() != "pub struct TickUseCase {")
        .skip(1)
        .take_while(|l| l.trim() != "}")
        .filter_map(|l| l.trim().strip_prefix("pub "))
        .filter_map(|r| r.split(':').next().map(str::trim))
        .filter(|n| !n.is_empty() && n.chars().all(|c| c.is_alphanumeric() || c == '_'))
        .map(String::from)
        .collect()
}

/// Нарушения инварианта по источникам `tick_tests`: (путь, текст) парами.
fn violations(struct_src: &str, sources: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();
    for f in struct_fields(struct_src) {
        let known = classified(OVERRIDE_FIELDS, &f) || classified(SINGLETON_FIELDS, &f);
        if !known {
            out.push(format!(
                "поле {f} не классифицировано в tick_usecase_fixture_pin \
                 (OVERRIDE_FIELDS или SINGLETON_FIELDS)"
            ));
        }
    }
    for f in SINGLETON_FIELDS.split_whitespace() {
        let needle = format!("{f}:");
        let mut hits: Vec<&str> = Vec::new();
        for (path, text) in sources {
            for line in text.lines() {
                if line.trim_start().starts_with(&needle) {
                    hits.push(path.as_str());
                }
            }
        }
        if hits.len() != 1 {
            out.push(format!(
                "singleton-поле {f}: присваиваний в tick_tests {}, ожидалось ровно 1 \
                 в {PRIMITIVE_PATH}: {hits:?}",
                hits.len()
            ));
        } else if hits[0] != PRIMITIVE_PATH {
            out.push(format!(
                "singleton-поле {f}: единственное присваивание в {}, ожидалось в {PRIMITIVE_PATH}",
                hits[0]
            ));
        }
    }
    out
}

/// Рекурсивный сбор `.rs` каталога: (относительный путь, полный путь).
fn collect_rs(dir: &std::path::Path, prefix: &str, out: &mut Vec<(String, std::path::PathBuf)>) {
    let mut entries: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read_dir {}: {e}", dir.display()))
        .map(|e| {
            e.unwrap_or_else(|err| panic!("read_dir entry {}: {err}", dir.display()))
                .path()
        })
        .collect();
    entries.sort();
    for p in entries {
        let rel = format!("{prefix}/{}", p.file_name().unwrap().to_string_lossy());
        if p.is_dir() {
            collect_rs(&p, &rel, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push((rel, p));
        }
    }
}

#[test]
fn tick_usecase_singleton_fields_live() {
    let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")); // crates/server
    let src_dir = manifest.join("../../crates/usecase/src");
    let struct_src = std::fs::read_to_string(src_dir.join("pipeline/tick.rs"))
        .unwrap_or_else(|e| panic!("tick.rs не читается: {e}"));
    assert!(
        !struct_fields(&struct_src).is_empty(),
        "парсер не нашёл объявление `pub struct TickUseCase {{` в tick.rs: \
         классификация полей молча отключена"
    );
    let mut found = vec![(
        "tick_tests.rs".to_string(),
        src_dir.join("pipeline/tick_tests.rs"),
    )];
    collect_rs(
        &src_dir.join("pipeline/tick_tests"),
        "tick_tests",
        &mut found,
    );
    let mut sources = Vec::new();
    for (rel, p) in &found {
        let text = std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        sources.push((rel.clone(), text));
    }
    let bad = violations(&struct_src, &sources);
    assert!(
        bad.is_empty(),
        "инвариант одного места полей TickUseCase (#2759) нарушен:\n{}",
        bad.join("\n")
    );
}

#[cfg(test)]
mod unit {
    use super::*;

    fn struct_src(extra: &str) -> String {
        format!(
            "pub struct TickUseCase {{\n    pub board: B,\n    pub quota: Q,\n    pub master_ci: M,\n    pub writer: W,\n    pub fast_pair_policy: F2,\n    pub rate_limit_streaks: R,\n    pub peak_continued_sessions: P,\n    pub rate_limit_fallbacks: F,\n{extra}}}\n"
        )
    }

    fn file(path: &str, text: &str) -> (String, String) {
        (path.to_string(), text.to_string())
    }

    fn clean_sources() -> Vec<(String, String)> {
        vec![file(
            "tick_tests/fixtures.rs",
            "        master_ci: None,\n        writer: None,\n        fast_pair_policy: None,\n        rate_limit_streaks: Default::default(),\n        peak_continued_sessions: Default::default(),\n        rate_limit_fallbacks: Default::default(),\n        turn_returns: Default::default(),\n",
        )]
    }

    #[test]
    fn clean_fixture_set_passes() {
        // Arrange: singleton-поля один раз в примитиве, override-поля в сцене.
        let mut sources = clean_sources();
        sources.push(file(
            "tick_tests/stall.rs",
            "        board: b,\n        boot_ms: 9,\n        ..base_usecase()\n",
        ));
        // Assert
        assert!(violations(&struct_src(""), &sources).is_empty());
    }

    #[test]
    fn singleton_duplicate_is_named() {
        // Arrange: второе присваивание writer в сценарном литерале.
        let mut sources = clean_sources();
        sources.push(file("tick_tests/stall.rs", "        writer: None,\n"));
        // Act + Assert
        let bad = violations(&struct_src(""), &sources);
        assert_eq!(bad.len(), 1, "{bad:?}");
        assert!(bad[0].contains("writer") && bad[0].contains("2"), "{bad:?}");
    }

    #[test]
    fn singleton_outside_primitive_is_named() {
        // Arrange: writer переехал из примитива — в сцену или в файл-lookalike.
        for path in ["tick_tests/stall.rs", "tick_tests/some_fixtures.rs"] {
            let mut sources = clean_sources();
            sources[0].1 = sources[0].1.replace("        writer: None,\n", "");
            sources.push(file(path, "        writer: None,\n"));
            // Act + Assert
            let bad = violations(&struct_src(""), &sources);
            assert_eq!(bad.len(), 1, "{bad:?}");
            assert!(
                bad[0].contains("writer") && bad[0].contains(path),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn unclassified_field_is_named() {
        // Arrange: новое поле структуры без классификации в пине.
        let src = struct_src("    pub brand_new_field: u64,\n");
        // Act + Assert
        let bad = violations(&src, &clean_sources());
        assert_eq!(bad.len(), 1, "{bad:?}");
        assert!(bad[0].contains("brand_new_field"), "{bad:?}");
    }
}
