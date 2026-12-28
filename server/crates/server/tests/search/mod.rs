//! Зеркало src/search для интеграционных тестов (крейт бинарный, lib-таргета
//! нет): `crate::search::…` внутри подключённых модулей резолвится, пути
//! `#[path]` — от директории этого mod-rs файла (tests/search/).
//! Слой db зеркалится на корне тест-крейта (каждый тест-файл держит
//! `mod db` через #[path]) — pg_backend зовёт crate::db.

// Зеркало тянет клиент Ollama целиком — интеграционные пины юзают только
// трейт/бэкенд, непотребленные символы клиента — не запах теста.
#[allow(dead_code)]
#[path = "../../src/search/pg_backend.rs"]
pub mod pg_backend;
#[allow(dead_code)]
#[path = "../../src/search/pg_issue_cache.rs"]
pub mod pg_issue_cache;
#[allow(dead_code)]
#[path = "../../src/search/pg_reindex.rs"]
pub mod pg_reindex;
#[allow(dead_code)]
#[path = "../../src/search/pg_state.rs"]
pub mod pg_state;
#[allow(dead_code)]
#[path = "../../src/search/semantic.rs"]
pub mod semantic;

#[path = "issue_fake.rs"]
pub mod issue_fake;
#[path = "support.rs"]
#[allow(dead_code)]
pub mod support;
#[path = "wiki_mirror.rs"]
pub mod wiki_mirror;
