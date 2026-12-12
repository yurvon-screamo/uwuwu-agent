//! Зеркало src/wiki для интеграционных тестов (паттерн tests/search/mod.rs).

#[path = "../../src/wiki/append.rs"]
pub(crate) mod append;
#[allow(dead_code)]
#[path = "../../src/wiki/postgres_wiki.rs"]
pub mod postgres_wiki;
