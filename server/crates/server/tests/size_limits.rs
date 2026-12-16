//! Машинный гейт канона размеров (uwuwu#2333): файл <= 200 строк, прод-функция
//! <= 100 строк. Baseline-ratchet: снимок превышений в `size_limits_baseline.toml`
//! рядом; запись есть — факт обязан равняться снимку, нет — превышение красное.
//! Перегенерация: `UWUWU_SIZE_LIMITS_BLESS=1 cargo test -p uwuwu-server --test
//! size_limits` (дифф снимка — поверхность ревью; ребейз-конфликты снимка лечатся
//! перегенерацией, не ручным слиянием). Длина функции — span элемента в syn.
//! Тестовый контур не измеряется (`is_test_file`, cfg(test) в `Collector`);
//! функции из макросов syn не видит — принятый остаток плана.
//! Bash для driver-тестов (#2511): env `UWUWU_TEST_BASH`, иначе известные
//! пути Git Bash на Windows, иначе bare `bash`; на Windows без пути —
//! SKIP с причиной (видна при прогоне с `-- --nocapture`). Локальная копия
//! того же резолвера для task_env-тестов — #2561 (bin-крейт, common недоступен).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use syn::spanned::Spanned;
use syn::visit::Visit;

const FILE_LIMIT: usize = 200;
const FN_LIMIT: usize = 100;

/// Позитивный `test` без пересечения `not` в предикате cfg: такой элемент
/// живёт в тестовой сборке и каноном прод-функций не измеряется.
/// `cfg(not(test))`, `cfg(not(any(test, ...)))` — прод; строка в
/// `feature = "latest"` — не test (разбор по токенам, не подстрока).
fn positive_test(tts: &[proc_macro2::TokenTree], negated: bool) -> bool {
    use proc_macro2::TokenTree;
    let parts: Vec<&[TokenTree]> = tts
        .split(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == ','))
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() != 1 {
        return parts.iter().any(|part| positive_test(part, negated));
    }
    match parts[0] {
        [TokenTree::Ident(id)] => !negated && id == "test",
        [TokenTree::Ident(name), TokenTree::Group(g)] => {
            let stream: Vec<TokenTree> = g.stream().into_iter().collect();
            if name == "not" {
                positive_test(&stream, !negated)
            } else {
                positive_test(&stream, negated)
            }
        }
        [TokenTree::Group(g)] => {
            let stream: Vec<TokenTree> = g.stream().into_iter().collect();
            positive_test(&stream, negated)
        }
        _ => false,
    }
}

fn cfg_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("cfg")
            && matches!(&a.meta, syn::Meta::List(l)
            if positive_test(
                &l.tokens.clone().into_iter().collect::<Vec<_>>(),
                false
            ))
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Measured {
    name: String,
    lines: usize,
}

#[derive(Default)]
struct Collector {
    depth: usize,
    fns: Vec<Measured>,
}

impl Collector {
    fn record(&mut self, name: &str, span: proc_macro2::Span) {
        let lines = span.end().line - span.start().line + 1;
        self.fns.push(Measured {
            name: name.into(),
            lines,
        });
    }
}

macro_rules! visit_fn_like {
    ($method:ident, $ty:ty) => {
        fn $method(&mut self, f: &$ty) {
            let t = cfg_test(&f.attrs);
            if self.depth == 0 && !t {
                self.record(&f.sig.ident.to_string(), f.span());
            }
            if t {
                self.depth += 1;
            }
            syn::visit::$method(self, f);
            if t {
                self.depth -= 1;
            }
        }
    };
}
macro_rules! visit_mod_like {
    ($method:ident, $ty:ty) => {
        fn $method(&mut self, f: &$ty) {
            let t = cfg_test(&f.attrs);
            if t {
                self.depth += 1;
            }
            syn::visit::$method(self, f);
            if t {
                self.depth -= 1;
            }
        }
    };
}

impl Visit<'_> for Collector {
    visit_fn_like!(visit_item_fn, syn::ItemFn);
    visit_fn_like!(visit_impl_item_fn, syn::ImplItemFn);
    visit_mod_like!(visit_item_mod, syn::ItemMod);
    visit_mod_like!(visit_item_impl, syn::ItemImpl);
    visit_mod_like!(visit_item_trait, syn::ItemTrait);
    fn visit_trait_item_fn(&mut self, m: &syn::TraitItemFn) {
        let t = cfg_test(&m.attrs);
        if m.default.is_some() && self.depth == 0 && !t {
            self.record(&m.sig.ident.to_string(), m.span());
        }
        if t {
            self.depth += 1;
        }
        syn::visit::visit_trait_item_fn(self, m);
        if t {
            self.depth -= 1;
        }
    }
}

fn measure_source(src: &str) -> Vec<Measured> {
    let file = syn::parse_file(src).expect("syn parse");
    let mut c = Collector::default();
    c.visit_file(&file);
    c.fns
}

/// Тестовая классификация файла по имени (эвристика по живому дереву, план #2333).
/// Голый стем `support` не входит — принятый остаток, файл считается продом.
fn is_test_file(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    let dir_test = parts[..parts.len().saturating_sub(1)]
        .iter()
        .any(|d| *d == "tests" || d.ends_with("_test") || d.ends_with("_tests"));
    let stem = parts
        .last()
        .and_then(|f| f.strip_suffix(".rs"))
        .unwrap_or("");
    let stem_test = stem == "tests" || stem.starts_with("tests_");
    let suffix_test = ["_test", "_tests", "_support", "_stand"]
        .iter()
        .any(|s| stem.ends_with(s));
    dir_test || stem_test || suffix_test
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct FnEntry {
    file: String,
    name: String,
    ordinal: usize,
    lines: usize,
}

/// Порядковый номер — только среди измеряемых функций с тем же именем в порядке исходника.
fn assign_ordinals(file: &str, measured: &[Measured]) -> Vec<FnEntry> {
    let mut seen: HashMap<&str, usize> = HashMap::new();
    measured
        .iter()
        .map(|m| {
            let n = seen.entry(m.name.as_str()).or_default();
            *n += 1;
            FnEntry {
                file: file.into(),
                name: m.name.clone(),
                ordinal: *n,
                lines: m.lines,
            }
        })
        .collect()
}

#[derive(Default, Serialize, Deserialize)]
struct Baseline {
    #[serde(default)]
    files: BTreeMap<String, usize>,
    #[serde(default)]
    functions: Vec<FnEntry>,
}

fn key(e: &FnEntry) -> (String, String, usize) {
    (e.file.clone(), e.name.clone(), e.ordinal)
}

fn collect_rs(dir: &Path, prefix: &str, out: &mut Vec<(String, PathBuf)>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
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

type Scan = (
    BTreeMap<String, usize>,
    BTreeMap<(String, String, usize), usize>,
);

fn scan_tree(server_dir: &Path) -> Scan {
    let mut found = Vec::new();
    collect_rs(&server_dir.join("crates"), "server/crates", &mut found);
    // UI-крейт (#2362) — вне workspace сервера, но под тем же каноном
    // 200/100: прежде гейт его не видел (аудит лэйаута, P1-6).
    collect_rs(&server_dir.join("ui/src"), "server/ui/src", &mut found);
    let mut files: BTreeMap<String, usize> = BTreeMap::new();
    let mut fns: BTreeMap<(String, String, usize), usize> = BTreeMap::new();
    for (rel, path) in &found {
        let text = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        files.insert(rel.clone(), text.lines().count());
        if !is_test_file(rel) {
            for e in assign_ordinals(rel, &measure_source(&text)) {
                fns.insert(key(&e), e.lines);
            }
        }
    }
    (files, fns)
}

fn gate_errors(
    base: &Baseline,
    current_files: &BTreeMap<String, usize>,
    fn_by_key: &BTreeMap<(String, String, usize), usize>,
    over_fns: &[FnEntry],
) -> Vec<String> {
    let mut errors: Vec<String> = Vec::new();
    for (p, &n) in current_files {
        match base.files.get(p) {
            Some(&snap) if snap != n => errors.push(format!(
                "файл {p}: снимок {snap} строк, факт {n} (устаревший снимок)"
            )),
            Some(_) => {}
            None if n > FILE_LIMIT => {
                errors.push(format!("файл {p}: {n} строк > канона {FILE_LIMIT}"))
            }
            None => {}
        }
    }
    for p in base.files.keys() {
        if !current_files.contains_key(p) {
            errors.push(format!(
                "файл {p}: запись снимка без файла (устаревший снимок)"
            ));
        }
    }
    let base_fn: BTreeMap<_, _> = base.functions.iter().map(|e| (key(e), e.lines)).collect();
    for (k, &snap) in &base_fn {
        match fn_by_key.get(k) {
            Some(&cur) if cur != snap => errors.push(format!(
                "функция {} #{} в {}: снимок {snap} строк, факт {cur} (устаревший снимок)",
                k.1, k.2, k.0
            )),
            Some(_) => {}
            None => errors.push(format!(
                "функция {} #{} в {}: запись снимка без функции (устаревший снимок)",
                k.1, k.2, k.0
            )),
        }
    }
    for e in over_fns {
        if !base_fn.contains_key(&key(e)) {
            errors.push(format!(
                "функция {} #{} в {}: {} строк > канона {FN_LIMIT}",
                e.name, e.ordinal, e.file, e.lines
            ));
        }
    }
    errors
}

#[test]
fn size_limits_pin() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR")); // server/crates/server
    let server_dir = manifest.join("../..");
    let baseline_path = manifest.join("tests/size_limits_baseline.toml");
    let (current_files, fn_by_key) = scan_tree(&server_dir);
    let over_files: BTreeMap<String, usize> = current_files
        .iter()
        .filter(|(_, &n)| n > FILE_LIMIT)
        .map(|(p, &n)| (p.clone(), n))
        .collect();
    let mut over_fns: Vec<FnEntry> = fn_by_key
        .iter()
        .filter(|(_, &l)| l > FN_LIMIT)
        .map(|((f, n, o), &l)| FnEntry {
            file: f.clone(),
            name: n.clone(),
            ordinal: *o,
            lines: l,
        })
        .collect();
    over_fns.sort();

    if std::env::var("UWUWU_SIZE_LIMITS_BLESS").as_deref() == Ok("1") {
        let b = Baseline {
            files: over_files,
            functions: over_fns,
        };
        // Снапшот генерируется, руками не правится; комментарий — шапка файла.
        let body = toml::to_string(&b).expect("render baseline");
        std::fs::write(&baseline_path, format!("# Сгенерировано пином size_limits (uwuwu#2333), не править руками.\n# Bless: UWUWU_SIZE_LIMITS_BLESS=1 cargo test -p uwuwu-server --test size_limits\n{body}"))
            .unwrap_or_else(|e| panic!("write {}: {e}", baseline_path.display()));
        return;
    }

    let text = std::fs::read_to_string(&baseline_path).unwrap_or_else(|e| {
        panic!(
            "baseline {} не читается ({e}); перегенерируй bless-режимом",
            baseline_path.display()
        )
    });
    let base: Baseline = toml::from_str(&text).expect("baseline parse");
    let errors = gate_errors(&base, &current_files, &fn_by_key, &over_fns);
    assert!(
        errors.is_empty(),
        "гейт размеров 200/100 (uwuwu#2333) красный:\n{}\nРост снимка — только bless-режимом UWUWU_SIZE_LIMITS_BLESS=1 с поименованной в PR причиной",
        errors.join("\n")
    );
}

#[cfg(test)]
mod unit {
    use super::*;

    fn find(src: &str, name: &str) -> usize {
        measure_source(src)
            .into_iter()
            .find(|m| m.name == name)
            .unwrap_or_else(|| panic!("нет функции {name}"))
            .lines
    }
    fn big(name: &str, total: usize) -> String {
        format!(
            "fn {name}() {{\n{}}}\n",
            "// x\n".repeat(total.saturating_sub(2))
        )
    }

    #[test]
    fn boundary_and_braces_in_strings() {
        assert_eq!(find(&big("f", 100), "f"), 100);
        assert_eq!(find(&big("f", 101), "f"), 101);
        let src = "fn f() -> String {\n let a = \"}}}{{{\";\n let b = r#\"{{\"#;\n format!(\"{a}{b}}}\")\n}\n";
        assert_eq!(find(src, "f"), src.lines().count());
    }

    #[test]
    fn shapes() {
        let src = "async fn f(\n a: i32,\n b: i32,\n) -> i32 {\n a + b\n}\nstruct S;\nimpl S {\n async fn m(&self) -> i32 {\n 1\n }\n}\ntrait T {\n fn d(&self) -> i32 {\n 1\n }\n fn decl(&self) -> i32;\n}\nfn outer() -> i32 {\n let c = || { 1 };\n fn inner() -> i32 { 2 }\n c() + inner()\n}\n";
        assert_eq!(find(src, "f"), 6);
        assert_eq!(find(src, "m"), 3);
        assert_eq!(find(src, "d"), 3);
        assert!(measure_source(src).iter().all(|m| m.name != "decl"));
        assert_eq!(find(src, "inner"), 1);
    }

    #[test]
    fn exclusions_and_ordinal() {
        let src = "fn prod() {}\n#[cfg(test)]\nfn helper() {}\n#[cfg(test)]\nmod t { pub fn in_mod() {} }\nmod a { pub fn dup() {} }\nmod b { pub fn dup() {} }\n";
        let ms = measure_source(src);
        assert_eq!(
            ms.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
            ["prod", "dup", "dup"]
        );
        let ord: Vec<usize> = assign_ordinals("f.rs", &ms)
            .iter()
            .map(|e| e.ordinal)
            .collect();
        assert_eq!(ord, [1, 1, 2]);
    }

    #[test]
    fn cfg_polarity() {
        // Ревью PR #714 (High): подстрока «test» вырезала прод под not(...).
        let src = "#[cfg(not(test))]\nfn prod_stub() {}\n#[cfg(not(any(test, feature = \"test-support\")))]\nfn prod_get() {}\n#[cfg(not(test))]\nmod pm { pub fn in_prod_mod() {} }\n#[cfg(any(test, feature = \"test-support\"))]\nfn test_and_feature() {}\n#[cfg(all(test, unix))]\nfn test_all() {}\n#[cfg(feature = \"latest\")]\nfn latest_feature() {}\n#[cfg(test)]\ntrait TStub { fn d(&self) { let _ = 1; } }\n";
        let names: Vec<String> = measure_source(src).into_iter().map(|m| m.name).collect();
        assert_eq!(
            names,
            ["prod_stub", "prod_get", "in_prod_mod", "latest_feature"]
        );
    }

    fn entry(file: &str, name: &str, ordinal: usize, lines: usize) -> FnEntry {
        FnEntry {
            file: file.into(),
            name: name.into(),
            ordinal,
            lines,
        }
    }

    #[test]
    fn gate_errors_new_over_limit_named() {
        // Arrange: пустой снимок, новый файл и новая функция сверх канона.
        let base = Baseline::default();
        let files: BTreeMap<String, usize> = [
            ("server/crates/x/src/new.rs".to_string(), 201),
            ("server/crates/x/src/ok.rs".to_string(), 200),
        ]
        .into_iter()
        .collect();
        let fns: BTreeMap<(String, String, usize), usize> = [
            (
                ("server/crates/x/src/new.rs".to_string(), "f".to_string(), 1),
                101,
            ),
            (
                ("server/crates/x/src/ok.rs".to_string(), "g".to_string(), 1),
                100,
            ),
        ]
        .into_iter()
        .collect();
        let over = vec![entry("server/crates/x/src/new.rs", "f", 1, 101)];

        // Act
        let errors = gate_errors(&base, &files, &fns, &over);

        // Assert: обе перегрузки именованы, граничные 200/100 молчат.
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(
            errors[0].contains("new.rs") && errors[0].contains("201"),
            "{errors:?}"
        );
        assert!(
            errors[1].contains("f #1") && errors[1].contains("101"),
            "{errors:?}"
        );
    }

    #[test]
    fn gate_errors_exact_baseline_green_growth_stale() {
        // Arrange: снимок совпадает с фактом точно.
        let base = Baseline {
            files: [("server/crates/x/src/a.rs".to_string(), 300)]
                .into_iter()
                .collect(),
            functions: vec![entry("server/crates/x/src/a.rs", "long", 1, 150)],
        };
        let files: BTreeMap<String, usize> = [("server/crates/x/src/a.rs".to_string(), 300)]
            .into_iter()
            .collect();
        let fns: BTreeMap<(String, String, usize), usize> = [(
            (
                "server/crates/x/src/a.rs".to_string(),
                "long".to_string(),
                1,
            ),
            150,
        )]
        .into_iter()
        .collect();
        let over = vec![entry("server/crates/x/src/a.rs", "long", 1, 150)];

        // Act + Assert: точное равенство — зелёный гейт.
        assert!(gate_errors(&base, &files, &fns, &over).is_empty());

        // Рост файла сверх снимка и рост baseline-функции — красные по отдельности.
        let grown_files: BTreeMap<String, usize> = files.keys().map(|p| (p.clone(), 301)).collect();
        assert_eq!(gate_errors(&base, &grown_files, &fns, &over).len(), 1);
        let grown_fns: BTreeMap<(String, String, usize), usize> =
            fns.keys().map(|k| (k.clone(), 151)).collect();
        let grown_over = vec![entry("server/crates/x/src/a.rs", "long", 1, 151)];
        let errors = gate_errors(&base, &files, &grown_fns, &grown_over);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("снимок 150") && errors[0].contains("факт 151"),
            "{errors:?}"
        );
    }

    #[test]
    fn gate_errors_shrunk_baseline_is_stale() {
        // Arrange: baseline-файл усох ниже снимка (300 в снимке, факт 120),
        // baseline-функция усохла под канон (150 в снимке, факт 90).
        let base = Baseline {
            files: [("server/crates/x/src/a.rs".to_string(), 300)]
                .into_iter()
                .collect(),
            functions: vec![entry("server/crates/x/src/a.rs", "long", 1, 150)],
        };
        let files: BTreeMap<String, usize> = [("server/crates/x/src/a.rs".to_string(), 120)]
            .into_iter()
            .collect();
        let fns: BTreeMap<(String, String, usize), usize> = [(
            (
                "server/crates/x/src/a.rs".to_string(),
                "long".to_string(),
                1,
            ),
            90,
        )]
        .into_iter()
        .collect();

        // Act
        let errors = gate_errors(&base, &files, &fns, &[]);

        // Assert: ratchet требует bless и на усыхание, а не только на рост;
        // обе ветки (файл и функция) именованы как устаревший снимок.
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(
            errors[0].contains("a.rs")
                && errors[0].contains("файл")
                && errors[0].contains("снимок 300")
                && errors[0].contains("факт 120")
                && errors[0].contains("устаревший снимок"),
            "{errors:?}"
        );
        assert!(
            errors[1].contains("long") && errors[1].contains("устаревший снимок"),
            "{errors:?}"
        );
    }

    #[test]
    fn gate_errors_baseline_entries_without_fact() {
        // Arrange: снимок ссылается на исчезнувшие файл и функции.
        let base = Baseline {
            files: [("server/crates/x/src/gone.rs".to_string(), 300)]
                .into_iter()
                .collect(),
            functions: vec![
                entry("server/crates/x/src/gone.rs", "long", 1, 150),
                entry("server/crates/x/src/a.rs", "vanished", 1, 120),
            ],
        };
        let files: BTreeMap<String, usize> = [("server/crates/x/src/a.rs".to_string(), 50)]
            .into_iter()
            .collect();
        let fns: BTreeMap<(String, String, usize), usize> = BTreeMap::new();

        // Act
        let errors = gate_errors(&base, &files, &fns, &[]);

        // Assert: один устаревший файл и две устаревшие функции именованы.
        assert_eq!(errors.len(), 3, "{errors:?}");
        assert!(errors
            .iter()
            .any(|e| e.contains("gone.rs") && e.contains("без файла")));
        assert!(errors
            .iter()
            .any(|e| e.contains("vanished") && e.contains("без функции")));
    }

    /// Контур канона покрывает и UI-крейт (аудит лэйаута, P1-6): файлы и
    /// прод-функции server/ui/src измеряются тем же проходом, что и крейты.
    #[test]
    fn scan_reaches_the_ui_crate() {
        let server_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let (files, fns) = scan_tree(&server_dir);
        assert!(
            files.contains_key("server/ui/src/lib.rs"),
            "UI-крейт вне замера"
        );
        assert!(files.contains_key("server/ui/src/theme/scale.rs"));
        assert!(
            fns.keys()
                .any(|(file, _, _)| file == "server/ui/src/page.rs"),
            "прод-функции UI не измеряются"
        );
    }

    #[test]
    fn cfg_impl_block_exclusion() {
        let src = "struct S;\n#[cfg(test)]\nimpl S { fn a(&self) {} }\n#[cfg(not(test))]\nimpl S { fn b(&self) {} }\n";
        let names: Vec<String> = measure_source(src).into_iter().map(|m| m.name).collect();
        assert_eq!(names, ["b"]);
    }

    #[test]
    fn cfg_polarity_extra_forms() {
        let src = "#[cfg(not(not(test)))]\nfn double_neg() {}\n#[cfg(not(all(test, unix)))]\nfn not_all() {}\n#[cfg(any(not(test), feature = \"x\"))]\nfn any_not() {}\n";
        let names: Vec<String> = measure_source(src).into_iter().map(|m| m.name).collect();
        assert_eq!(names, ["not_all", "any_not"]);
    }

    #[test]
    fn ordinal_skips_excluded_same_name() {
        let src = "fn dup() {}\n#[cfg(test)]\nfn dup() {}\nfn dup() {}\n";
        let ms = measure_source(src);
        let ord: Vec<usize> = assign_ordinals("f.rs", &ms)
            .iter()
            .map(|e| e.ordinal)
            .collect();
        assert_eq!(ord, [1, 2]);
    }

    #[test]
    fn classifier_forms() {
        let cases: &[(&str, bool)] = &[
            ("s/crates/x/tests/e2e.rs", true),
            ("s/crates/x/src/bin/m/tests.rs", true),
            ("s/crates/x/src/api/oauth/tests_flow.rs", true),
            (
                "s/crates/x/src/executor/spawn_models_config_sync_test.rs",
                true,
            ),
            ("s/crates/x/src/tick_tests/mod.rs", true),
            ("s/crates/x/src/prompt_carrier_tests/mod.rs", true),
            ("s/crates/x/src/api/test_support.rs", true),
            ("s/crates/x/src/rename_journal_test_support.rs", true),
            ("s/crates/x/src/pipeline/degraded_list_support.rs", true),
            ("s/crates/x/src/github/hub_snapshot_stand.rs", true),
            ("s/crates/x/src/foo_test/mod.rs", true),
            ("s/crates/x/src/test/mod.rs", false),
            ("s/crates/x/src/api/oauth/support.rs", false),
            ("s/crates/x/src/api/tools.rs", false),
            ("s/crates/x/src/api/latest_news.rs", false),
        ];
        for (p, want) in cases {
            assert_eq!(is_test_file(p), *want, "{p}");
        }
    }

    // Резолв bash для driver-тестов (#2511): на Windows нативный спавн по
    // голому имени находит WSL-заглушку System32/bash.exe раньше Git Bash
    // (порядок поиска CreateProcess). Приоритет: env UWUWU_TEST_BASH →
    // известные пути Git Bash (только существующий файл) → bare `bash`.
    // Чистый выбор без ОС-зависимостей: env-значение, кандидаты и предикат
    // существования — входом; cfg(windows) строит только список кандидатов
    // у вызывающего (resolve_bash), поэтому пины работают и на Linux.
    #[derive(Debug, PartialEq)]
    enum BashPick {
        Cmd(String),
        Skip(String),
    }

    fn pick_bash(
        env_bash: Option<&str>,
        candidates: &[String],
        is_windows: bool,
        exists: &dyn Fn(&str) -> bool,
    ) -> BashPick {
        if let Some(v) = env_bash.filter(|s| !s.is_empty()) {
            return BashPick::Cmd(v.to_string());
        }
        for c in candidates {
            if exists(c) {
                return BashPick::Cmd(c.clone());
            }
        }
        if is_windows {
            BashPick::Skip(
                "нет рабочего bash: UWUWU_TEST_BASH не задан, Git Bash по известным путям не найден (bare bash на Windows — WSL-заглушка System32)"
                    .into(),
            )
        } else {
            BashPick::Cmd("bash".into())
        }
    }

    fn git_bash_candidates(
        program_files: Option<String>,
        program_files_x86: Option<String>,
        local_appdata: Option<String>,
    ) -> Vec<String> {
        let mut out = Vec::new();
        for base in [program_files, program_files_x86] {
            if let Some(b) = base.filter(|s| !s.is_empty()) {
                out.push(format!("{b}\\Git\\bin\\bash.exe"));
            }
        }
        if let Some(b) = local_appdata.filter(|s| !s.is_empty()) {
            out.push(format!("{b}\\Programs\\Git\\bin\\bash.exe"));
        }
        out
    }

    fn resolve_bash() -> BashPick {
        #[cfg(windows)]
        let candidates = git_bash_candidates(
            std::env::var("ProgramFiles").ok(),
            std::env::var("ProgramFiles(x86)").ok(),
            std::env::var("LOCALAPPDATA").ok(),
        );
        #[cfg(not(windows))]
        let candidates: Vec<String> = Vec::new();
        pick_bash(
            std::env::var("UWUWU_TEST_BASH").ok().as_deref(),
            &candidates,
            cfg!(windows),
            &|p| Path::new(p).is_file(),
        )
    }

    #[test]
    fn bash_pick_priority_pins() {
        let cands = vec!["C:\\a\\bash.exe".to_string(), "C:\\b\\bash.exe".to_string()];
        let only_a = |p: &str| p.contains("\\a\\");
        // 1: заданный env выигрывает у существующего кандидата.
        assert_eq!(
            pick_bash(Some("/opt/mybash"), &cands, true, &only_a),
            BashPick::Cmd("/opt/mybash".into())
        );
        // Пустой env = отсутствует: дальше по приоритету.
        assert_eq!(
            pick_bash(Some(""), &cands, true, &only_a),
            BashPick::Cmd(cands[0].clone())
        );
        // 2: первый существующий кандидат; несуществующие пропускаются.
        let only_b = |p: &str| p.contains("\\b\\");
        assert_eq!(
            pick_bash(None, &cands, true, &only_b),
            BashPick::Cmd(cands[1].clone())
        );
        // Windows без env и без существующего кандидата — SKIP с причиной.
        match pick_bash(None, &cands, true, &|_| false) {
            BashPick::Skip(reason) => {
                assert!(reason.contains("UWUWU_TEST_BASH"), "{reason}");
                assert!(reason.contains("Git Bash"), "{reason}");
            }
            other => panic!("ожидался Skip, вышло {other:?}"),
        }
        // 3: не-Windows без env и кандидатов — прежний bare `bash`.
        assert_eq!(
            pick_bash(None, &cands, false, &|_| false),
            BashPick::Cmd("bash".into())
        );
        // Края пустых входов: Windows с пустым списком кандидатов — SKIP,
        // не bare bash; пустой env без кандидатов не-Windows — bare `bash`;
        // заданный env выигрывает и без кандидатов на Windows.
        assert!(matches!(
            pick_bash(None, &[], true, &|_| false),
            BashPick::Skip(_)
        ));
        assert_eq!(
            pick_bash(Some(""), &[], false, &|_| true),
            BashPick::Cmd("bash".into())
        );
        assert_eq!(
            pick_bash(Some("/opt/mybash"), &[], true, &|_| false),
            BashPick::Cmd("/opt/mybash".into())
        );
    }

    #[test]
    fn git_bash_candidates_shape() {
        let got = git_bash_candidates(Some("C:\\PF".into()), None, Some("C:\\LA".into()));
        assert_eq!(
            got,
            vec![
                "C:\\PF\\Git\\bin\\bash.exe".to_string(),
                "C:\\LA\\Programs\\Git\\bin\\bash.exe".to_string()
            ]
        );
        assert!(git_bash_candidates(None, Some(String::new()), None).is_empty());
        // Пустая база PF пропускается, PF(x86) на своём месте одна.
        assert_eq!(
            git_bash_candidates(Some(String::new()), Some("C:\\PF86".into()), None),
            vec!["C:\\PF86\\Git\\bin\\bash.exe".to_string()]
        );
        // Порядок контракта: PF → PF(x86) → LOCALAPPDATA (все три заданы).
        let all = git_bash_candidates(
            Some("C:\\PF".into()),
            Some("C:\\PF86".into()),
            Some("C:\\LA".into()),
        );
        assert_eq!(
            all,
            vec![
                "C:\\PF\\Git\\bin\\bash.exe".to_string(),
                "C:\\PF86\\Git\\bin\\bash.exe".to_string(),
                "C:\\LA\\Programs\\Git\\bin\\bash.exe".to_string()
            ]
        );
    }

    // Merge-driver снимка (uwuwu#2465): матрица 3-way merge по ключам.
    // Драйвер дублирует формат рендера пина — identity на живом снимке
    // ловит рассинхрон формата; битая схема обязана давать конфликт.
    // None = driver-тест скипнут (нет рабочего bash на Windows, #2511):
    // причина напечатана eprintln!, в дефолтном прогоне libtest её прячет —
    // приёмный прогон со скипом идёт с `-- --nocapture` (Low-1 ревью плана).
    fn run_driver(base: &str, ours: &str, theirs: &str) -> Option<(bool, String)> {
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let script = manifest.join("../../ops/size-limits-merge-driver.sh");
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("часы идут")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "uwuwu-size-driver-test-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("tmp-каталог драйвера");
        let (po, pa, pb) = (dir.join("o.toml"), dir.join("a.toml"), dir.join("b.toml"));
        std::fs::write(&po, base).expect("предок записан");
        std::fs::write(&pa, ours).expect("наша версия записана");
        std::fs::write(&pb, theirs).expect("их версия записана");
        let bash = match resolve_bash() {
            BashPick::Cmd(p) => p,
            BashPick::Skip(reason) => {
                eprintln!("SKIP driver-тест (#2511): {reason}");
                return None;
            }
        };
        let out = std::process::Command::new(&bash)
            .arg(&script)
            .arg(&po)
            .arg(&pa)
            .arg(&pb)
            .arg("label")
            .arg("server/crates/server/tests/size_limits_baseline.toml")
            .output()
            .expect("драйвер вызывается");
        let merged = std::fs::read_to_string(&pa).expect("снятие %A после драйвера");
        let _ = std::fs::remove_dir_all(&dir);
        Some((out.status.success(), merged))
    }

    // После пробы resolve_bash в начале теста run_driver скипнуть не может.
    fn run_driver_expect(base: &str, ours: &str, theirs: &str) -> (bool, String) {
        run_driver(base, ours, theirs).expect("bash резолвился пробой в начале теста")
    }

    fn skip_if_no_bash() -> bool {
        match resolve_bash() {
            BashPick::Cmd(_) => false,
            BashPick::Skip(reason) => {
                eprintln!("SKIP driver-тест (#2511): {reason}");
                true
            }
        }
    }

    const DRIVER_BASE: &str = "[files]\n\"a.rs\" = 300\n\"b.rs\" = 400\n\n[[functions]]\nfile = \"a.rs\"\nname = \"f\"\nordinal = 1\nlines = 150\n";

    #[test]
    fn driver_disjoint_identity_delete_and_delta_sum() {
        if skip_if_no_bash() {
            return;
        }
        // Непересекающиеся правки + удаление ключа одной стороной.
        let ours = DRIVER_BASE.replace("\"a.rs\" = 300", "\"a.rs\" = 301");
        let theirs = DRIVER_BASE
            .replace("\"b.rs\" = 400\n", "")
            .replace("lines = 150", "lines = 151");
        let (ok, merged) = run_driver_expect(DRIVER_BASE, &ours, &theirs);
        assert!(ok, "disjoint-мерж чист: {merged}");
        assert!(merged.contains("\"a.rs\" = 301"), "{merged}");
        assert!(!merged.contains("b.rs"), "{merged}");
        assert!(merged.contains("lines = 151"), "{merged}");

        // Identity: рендер драйвера на живом снимке равен снимку пина.
        let live_path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/size_limits_baseline.toml");
        let live = std::fs::read_to_string(&live_path).expect("живой снимок читается");
        let (ok, merged) = run_driver_expect(&live, &live, &live);
        assert!(ok, "identity-мерж живого снимка чист");
        assert_eq!(merged, live, "рендер драйвера равен формату пина");

        // uwuwu#2655: ключ есть во всех трёх сторонах, обе стороны изменили
        // его по-разному — сумма дельт base + (ours-base) + (theirs-base).
        let ours = DRIVER_BASE.replace("\"a.rs\" = 300", "\"a.rs\" = 301");
        let theirs = DRIVER_BASE.replace("\"a.rs\" = 300", "\"a.rs\" = 302");
        let (ok, merged) = run_driver_expect(DRIVER_BASE, &ours, &theirs);
        assert!(ok, "same-key сумма дельт чиста: {merged}");
        assert!(merged.contains("\"a.rs\" = 303"), "{merged}");

        // Та же строка по функции (lines 150 -> 151 и 160 -> 161).
        let ours_fn = DRIVER_BASE.replace("lines = 150", "lines = 151");
        let theirs_fn = DRIVER_BASE.replace("lines = 150", "lines = 160");
        let (ok, merged) = run_driver_expect(DRIVER_BASE, &ours_fn, &theirs_fn);
        assert!(ok, "same-key функция сумма дельт чиста: {merged}");
        assert!(merged.contains("lines = 161"), "{merged}");

        // Отрицательная дельта одной стороны при положительной сумме:
        // a.rs 300 -> 290 (-10) и -> 320 (+20) = 310.
        let shrunk = DRIVER_BASE.replace("\"a.rs\" = 300", "\"a.rs\" = 290");
        let grown = DRIVER_BASE.replace("\"a.rs\" = 300", "\"a.rs\" = 320");
        let (ok, merged) = run_driver_expect(DRIVER_BASE, &shrunk, &grown);
        assert!(ok, "сжатие+рост положительная сумма чиста: {merged}");
        assert!(merged.contains("\"a.rs\" = 310"), "{merged}");

        // Обе стороны установили одно значение, отличное от базы (o = t):
        // прежняя ветка драйвера — значение o, сумма дельт не применяется.
        let both = DRIVER_BASE.replace("\"a.rs\" = 300", "\"a.rs\" = 350");
        let (ok, merged) = run_driver_expect(DRIVER_BASE, &both, &both);
        assert!(ok, "o = t чистый мерж: {merged}");
        assert!(merged.contains("\"a.rs\" = 350"), "{merged}");
        assert!(!merged.contains("\"a.rs\" = 400"), "{merged}");
    }

    #[test]
    fn driver_conflicts_and_broken_schema() {
        if skip_if_no_bash() {
            return;
        }
        // uwuwu#2655: сумма дельт ноль (300 -> 200 и -> 100) — конфликт,
        // %A не тронут (отрицательное/нулевое значение не рендерится).
        let ours = DRIVER_BASE.replace("\"a.rs\" = 300", "\"a.rs\" = 200");
        let theirs = DRIVER_BASE.replace("\"a.rs\" = 300", "\"a.rs\" = 100");
        let (ok, merged) = run_driver_expect(DRIVER_BASE, &ours, &theirs);
        assert!(!ok, "нулевая сумма дельт обязана отказать");
        assert_eq!(merged, ours, "%A при конфликте не переписан");

        // Отрицательная сумма (300 -> 150 и -> 100 = -50) — тот же отказ.
        let ours_neg = DRIVER_BASE.replace("\"a.rs\" = 300", "\"a.rs\" = 150");
        let (ok, merged_neg) = run_driver_expect(DRIVER_BASE, &ours_neg, &theirs);
        assert!(!ok, "отрицательная сумма дельт обязана отказать");
        assert_eq!(merged_neg, ours_neg, "%A при конфликте не переписан");

        // Наш текущий ours 301 для оставшихся строк матрицы ниже.
        let ours = DRIVER_BASE.replace("\"a.rs\" = 300", "\"a.rs\" = 301");
        let theirs = DRIVER_BASE.replace("\"a.rs\" = 300", "\"a.rs\" = 302");

        // Пустой предок: обе стороны добавили один ключ с разными
        // значениями — суммы дельт нет (нет базы), конфликт.
        let (ok, _) = run_driver_expect("", DRIVER_BASE, &theirs);
        assert!(
            !ok,
            "add/add одного ключа с разными значениями обязан отказать"
        );

        // Удаление против изменения того же ключа — конфликт.
        let deleted = DRIVER_BASE.replace("\"a.rs\" = 300\n", "");
        let (ok, _) = run_driver_expect(DRIVER_BASE, &deleted, &ours);
        assert!(!ok, "delete-vs-modify обязан отказать");

        // Пустой предок: обе стороны добавили разное — чистый мерж.
        let (ok, merged) = run_driver_expect(
            "",
            &ours,
            &theirs.replace("\"a.rs\" = 302", "\"c.rs\" = 302"),
        );
        assert!(ok, "пустой предок, разные добавления: {merged}");
        assert!(
            merged.contains("\"a.rs\" = 301") && merged.contains("\"c.rs\" = 302"),
            "{merged}"
        );

        // Битый TOML и невалидные типы полей (bool под int, строка вместо
        // числа) — конфликт, а не перерендер гадания.
        let (ok, _) = run_driver_expect(DRIVER_BASE, &ours, "это не томл ][");
        assert!(!ok, "битый снимок обязан отказать");
        let bool_lines = DRIVER_BASE.replace("lines = 150", "lines = true");
        let (ok, merged) = run_driver_expect(DRIVER_BASE, &ours, &bool_lines);
        assert!(!ok, "bool в lines обязан отказать: {merged}");
        let str_lines = DRIVER_BASE.replace("lines = 150", "lines = \"150\"");
        let (ok, _) = run_driver_expect(DRIVER_BASE, &ours, &str_lines);
        assert!(!ok, "строка в lines обязана отказать");
    }
}
