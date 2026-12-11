//! Зеркало src/board для интеграционных тестов (паттерн tests/wiki/mod.rs).
//! Подмодули fields/repo подхватываются из src/board рядом с зеркалируемым файлом.

#[path = "../../src/board/mod.rs"]
pub mod inner;
