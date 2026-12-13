#![allow(dead_code, unused_imports)]
//! Общий тестовый контур веб-UI (#2371, образ foilcap): фабрики сидов,
//! билдер харнесса в двух режимах и запросы нод дерева доступности.
//!
//! Логический режим — интеракции, геометрия и defect-batch: шаги и клики
//! гоняются без вызова рендера и снапшота, поэтому в CI без GPU тесты
//! выполняются, а не скипаются (High-1 раунда ревью плана). Снапшотный
//! режим — матрица снапшотов и документационного захвата: честный скип
//! «нет адаптера» оборачивает только вызов снапшота.
/// Исключений из accessibility-политики нет: проба С2 по всем экранам
/// (доска, деталь, карточка, цели, расписание, модалки новой задачи,
/// цели, крона и причины) дала ноль безымянных виджетов после правок
/// лейблов — поименованный список исключений пуст.
pub mod factories;
pub mod harness;
pub mod inventory;
pub mod inventory_file;

pub use factories::*;
pub use harness::*;
pub use inventory::seed_for_screen;
pub use inventory_file::{inventory_entries, inventory_screenshots};

pub const DESKTOP: egui::Vec2 = egui::vec2(1440.0, 900.0);
pub const MOBILE: egui::Vec2 = egui::vec2(461.0, 998.0);
pub const TABLET: egui::Vec2 = egui::vec2(700.0, 900.0);
pub const W380: egui::Vec2 = egui::vec2(380.0, 800.0);
pub const W300: egui::Vec2 = egui::vec2(300.0, 700.0);
