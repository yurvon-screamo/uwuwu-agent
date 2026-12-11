//! Юниты чтений для MCP (views): персона на верхнем уровне конфигурации
//! (#1214). Пины на слаг — переезд носителя закреплён: неверный слаг
//! персоны ломает person_show для всех агентских сессий.

use super::views::{diff_lines, disambiguate, render_body_history, DocsView, PersonView};
use crate::error::UsecaseResult;
use crate::error::ViewError;
use crate::ports::{BodyEdit, BodyEdits, RowRef, WikiRepo};
use std::sync::{Arc, Mutex};
use uwuwu_domain::Status;

struct MemWiki(Mutex<std::collections::HashMap<String, String>>);

#[async_trait::async_trait]
impl WikiRepo for MemWiki {
    async fn read_doc(&self, slug: &str) -> UsecaseResult<Option<String>> {
        Ok(self.0.lock().unwrap().get(slug).cloned())
    }
    async fn list_docs(&self, prefix: &str) -> UsecaseResult<Vec<String>> {
        // Граница префикса — как адаптер (github_wiki): «{norm}/» или p == norm;
        // голый starts_with ловит соседей по стему и врёт в тестах (#1385)
        let norm = prefix.trim_matches('/');
        Ok(self
            .0
            .lock()
            .unwrap()
            .keys()
            .filter(|s| norm.is_empty() || s.starts_with(&format!("{norm}/")) || *s == norm)
            .cloned()
            .collect())
    }
    async fn doc_shas(&self) -> UsecaseResult<Vec<(String, String)>> {
        Ok(Vec::new())
    }
    async fn write_doc(&self, slug: &str, content: &str, _m: &str) -> UsecaseResult<()> {
        self.0.lock().unwrap().insert(slug.into(), content.into());
        Ok(())
    }
    async fn append_doc(
        &self,
        slug: &str,
        line: &str,
        _m: &str,
        _now: &str,
    ) -> UsecaseResult<crate::AppendOutcome> {
        let mut docs = self.0.lock().unwrap();
        let entry = docs.entry(slug.into()).or_default();
        entry.push_str(&format!("{line}\n"));
        Ok(crate::AppendOutcome {
            lines: entry.lines().count(),
            fm: crate::fm_guard::AppendFm::NoHeader,
        })
    }
}

fn row(item_id: &str, title: &str, repo: &str, status: Status) -> RowRef {
    RowRef {
        item_id: item_id.into(),
        number: 1028,
        title: title.into(),
        status,
        repo: repo.into(),
    }
}

#[test]
fn a_unique_number_resolves_to_its_single_row_in_the_hub_repo() {
    let resolved = disambiguate(
        "Задачи demo-project",
        1028,
        vec![row(
            "PVTI_hub",
            "хаб-эпик",
            "yurvon-screamo/uwuwu-hub",
            Status::Wait,
        )],
        "yurvon-screamo/uwuwu-hub",
    )
    .expect("одна строка");
    assert_eq!(resolved.item_id, "PVTI_hub");
    assert_eq!(resolved.repo, "yurvon-screamo/uwuwu-hub");
}

#[test]
fn a_single_foreign_repo_row_is_refused_even_without_a_twin() {
    let err = disambiguate(
        "Задачи demo-project",
        1028,
        vec![row(
            "PVTI_repo",
            "issue проекта",
            "yurvon-screamo/demo-project",
            Status::ReviewResult,
        )],
        "yurvon-screamo/uwuwu-hub",
    )
    .expect_err("один, но чужой носитель");
    let text = err.to_string();
    assert!(text.contains("ambiguous"), "{text}");
    assert!(text.contains("yurvon-screamo/demo-project"), "{text}");
    assert!(text.contains("NO read or write"), "{text}");
}

#[test]
fn two_rows_with_one_number_are_refused_with_both_candidates() {
    let err = disambiguate(
        "Задачи demo-project",
        1028,
        vec![
            row(
                "PVTI_hub",
                "хаб-эпик",
                "yurvon-screamo/uwuwu-hub",
                Status::Wait,
            ),
            row(
                "PVTI_repo",
                "issue проекта",
                "yurvon-screamo/demo-project",
                Status::ReviewResult,
            ),
        ],
        "yurvon-screamo/uwuwu-hub",
    )
    .expect_err("коллизия");
    let text = err.to_string();
    assert!(text.contains("ambiguous"), "{text}");
    assert!(text.contains("PVTI_hub"), "{text}");
    assert!(text.contains("PVTI_repo"), "{text}");
    assert!(text.contains("хаб-эпик"), "{text}");
    assert!(text.contains("issue проекта"), "{text}");
    assert!(text.contains("yurvon-screamo/demo-project"), "{text}");
}

#[test]
fn repo_match_ignores_case_and_surrounding_spaces() {
    // То же написание разным регистром — своя строка, не отказ (#1812).
    let resolved = disambiguate(
        "Задачи demo-project",
        1028,
        vec![row(
            "PVTI_hub",
            "хаб-эпик",
            "  YURVON-SCREAMO/UWUWU-HUB ",
            Status::Wait,
        )],
        "yurvon-screamo/uwuwu-hub",
    )
    .expect("регистр не повод для отказа");
    assert_eq!(resolved.item_id, "PVTI_hub");
}

#[test]
fn a_missing_row_is_reported_as_not_found() {
    let err = disambiguate(
        "Задачи demo-project",
        1028,
        Vec::new(),
        "yurvon-screamo/uwuwu-hub",
    )
    .expect_err("строки нет");
    assert!(matches!(err, ViewError::NotFound(_)), "{err}");
}

#[tokio::test]
async fn person_show_reads_top_level_readme() {
    // Главный путь: person_show читает person/README и отдаёт тело.
    let wiki = Arc::new(MemWiki(Mutex::new(std::collections::HashMap::from([(
        "person/README".into(),
        "---\ntitle: PERSON\n---\n\nТестовая персона. Ответ на русском.\n".into(),
    )]))));
    let md = PersonView::new(wiki).show().await.unwrap();
    assert!(
        md.contains("Ответ на русском"),
        "тело персоны прочитано с нового слага: {md}"
    );
}

#[tokio::test]
async fn person_show_without_doc_is_loud_not_found() {
    // Окно переезда (до wiki-миграции): слага нет — внятный NotFound,
    // не пустая строка и не транспортный отказ.
    let wiki = Arc::new(MemWiki(Mutex::default()));
    let err = PersonView::new(wiki).show().await.unwrap_err();
    match err {
        ViewError::NotFound(what) => assert!(
            what.contains("persona"),
            "в сообщении назван отсутствующий носитель: {what}"
        ),
        other => panic!("ожидается NotFound, получено: {other:?}"),
    }
}

// --- DocsView::list: file/dir-коллизия носителей (#1385) ---

fn docs_wiki(slugs: &[&str]) -> Arc<MemWiki> {
    Arc::new(MemWiki(Mutex::new(
        slugs
            .iter()
            .map(|s| ((*s).to_string(), String::new()))
            .collect(),
    )))
}

fn sorted(mut out: Vec<String>) -> Vec<String> {
    out.sort();
    out
}

#[tokio::test]
async fn docs_ls_collision_marks_both_carriers() {
    // Пара «файл X.md + папка X/» в одном каталоге (#1385): строка X обязана
    // различимо помечать оба носителя — тихая слепота листинга запрещена.
    // Формат пометки закреплён контрактом: якорь « (ambiguous:».
    let view = DocsView::new(docs_wiki(&["X", "X/a", "X/b"]));
    let out = sorted(view.list("X").await.unwrap());
    assert_eq!(
        out,
        vec![
            "X (ambiguous: file «X.md» + folder «X/»)".to_string(),
            "X/a".to_string(),
            "X/b".to_string(),
        ]
    );
}

#[tokio::test]
async fn docs_ls_collision_dash_stem_stays_parseable() {
    // Стемы с « — » в вики реальны (ADR-тайтлы): пометка не должна ломать
    // слаг-префикс — якорь реза « (ambiguous:» уникален и не встречается
    // в слаге.
    let view = DocsView::new(docs_wiki(&["A — B", "A — B/c"]));
    let out = sorted(view.list("A — B").await.unwrap());
    assert_eq!(
        out,
        vec![
            "A — B (ambiguous: file «A — B.md» + folder «A — B/»)".to_string(),
            "A — B/c".to_string(),
        ]
    );
}

#[tokio::test]
async fn docs_ls_nested_collision_annotates_stem_only() {
    // Коллизия на глубине: файл a/b.md + папка a/b/ — помечается ровно
    // строка a/b, дети без изменений.
    let view = DocsView::new(docs_wiki(&["a/b", "a/b/c"]));
    let out = sorted(view.list("a").await.unwrap());
    assert_eq!(
        out,
        vec![
            "a/b (ambiguous: file «a/b.md» + folder «a/b/»)".to_string(),
            "a/b/c".to_string(),
        ]
    );
}

#[tokio::test]
async fn docs_ls_file_without_dir_unchanged() {
    // Файл без папки-тёзки: листинг не меняется (регрессия формата).
    let view = DocsView::new(docs_wiki(&["Y"]));
    let out = view.list("Y").await.unwrap();
    assert_eq!(out, vec!["Y".to_string()]);
}

#[tokio::test]
async fn docs_ls_dir_without_stab_has_no_stem_line() {
    // Папка без файла-стаба: дети без изменений, строки-стема нет
    // (дир-узлы строк не создают — известный квирк md-слаг-листинга,
    // вне скоупа #1385; здесь пин на отсутствие ложной пометки).
    let view = DocsView::new(docs_wiki(&["Z/a", "Z/b"]));
    let out = sorted(view.list("Z").await.unwrap());
    assert_eq!(out, vec!["Z/a".to_string(), "Z/b".to_string()]);
}

#[tokio::test]
async fn docs_ls_clean_listing_unchanged() {
    // Неколлизионный каталог: вывод байт-в-байт как раньше.
    let view = DocsView::new(docs_wiki(&["P/README", "P/Design Spec"]));
    let out = sorted(view.list("P").await.unwrap());
    assert_eq!(
        out,
        vec!["P/Design Spec".to_string(), "P/README".to_string()]
    );
}

#[tokio::test]
async fn docs_ls_empty_wiki_yields_empty_listing() {
    // Пустая вики: dirs-вычисление на пустом входе — пустой листинг без
    // паники (граничный вход коллизии-постобработки).
    let view = DocsView::new(docs_wiki(&[]));
    let out = view.list("").await.unwrap();
    assert!(out.is_empty());
}

#[tokio::test]
async fn docs_ls_stem_neighbor_not_leaked_into_listing() {
    // Сосед по стему («XY» при запросе «X»): граница префикса — «{norm}/»
    // или p == norm (выравнивание MemWiki с адаптером github_wiki, Low
    // ревью #1385) — сосед не попадает в листинг, коллизия X помечена.
    let view = DocsView::new(docs_wiki(&["X", "X/a", "XY"]));
    let out = sorted(view.list("X").await.unwrap());
    assert_eq!(
        out,
        vec![
            "X (ambiguous: file «X.md» + folder «X/»)".to_string(),
            "X/a".to_string(),
        ]
    );
}

/// #2270: построчный diff соседних после-образов (юнит-пин чистой функции).
#[test]
fn diff_lines_marks_context_removed_added() {
    let out = diff_lines("a\nb\nc\n", "a\nx\nc\n");
    assert_eq!(
        out,
        vec![
            " a".to_string(),
            "-b".to_string(),
            "+x".to_string(),
            " c".to_string()
        ]
    );
}

/// #2270: окно рендера — предшественник как база, earliest только без него.
#[test]
fn render_history_window_predecessor_and_earliest() {
    let e = |ms: u64, body: &str| BodyEdit {
        edited_ms: ms,
        editor: "ed".into(),
        after_body: body.into(),
    };
    let t0 = 1_750_000_000_000u64;
    let windowed = BodyEdits {
        total: 3,
        edits: vec![e(t0 + 2000, "v3\n"), e(t0 + 1000, "v2\n")],
        predecessor: Some(e(t0, "v1\n")),
    };
    let out = render_body_history(&windowed);
    assert!(
        out.contains("history: shown 2 of 3 edits; truncated: yes"),
        "{out}"
    );
    assert!(!out.contains("earliest recorded"), "{out}");
    assert!(out.contains("-v1") && out.contains("+v2"), "{out}");
    assert!(out.contains("-v2") && out.contains("+v3"), "{out}");
    let full = BodyEdits {
        total: 1,
        edits: vec![e(t0, "v1\n")],
        predecessor: None,
    };
    let out = render_body_history(&full);
    assert!(
        out.contains("history: shown 1 of 1 edits; truncated: no"),
        "{out}"
    );
    assert!(out.contains("(earliest recorded)"), "{out}");
    assert!(out.contains("+v1"), "{out}");
    let empty = render_body_history(&BodyEdits::default());
    assert_eq!(empty, "history: shown 0 of 0 edits; truncated: no\n");
}
