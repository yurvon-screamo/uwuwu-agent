//! Типизированный снимок значений рантайма (uwuwu#1798).
//! Единственный источник — загруженный и проверенный `Config`: сервер
//! инициализирует снимок при старте. Сырого TOML и include_str!-шва нет.
//! Глобал служит только транспортом типизированных значений в глубинные
//! точки; в проде нет ни тестовой фикстуры, ни точки оверрайда.

mod accessors;
use std::sync::OnceLock;

#[cfg(any(test, feature = "test-support"))]
mod fixture;
mod schema;

pub use accessors::*;
pub use schema::RuntimeValues;

#[cfg(any(test, feature = "test-support"))]
pub use fixture::test_values;

static VALUES: OnceLock<RuntimeValues> = OnceLock::new();

/// Инициализация из загруженного конфига. Повторный вызов (тесты) не
/// перезаписывает уже установленный снимок — как и раньше в runtime_cfg.
pub fn init(values: RuntimeValues) {
    let _ = VALUES.set(values);
}

#[cfg(any(test, feature = "test-support"))]
fn get() -> &'static RuntimeValues {
    VALUES.get_or_init(test_values)
}

#[cfg(not(any(test, feature = "test-support")))]
fn get() -> &'static RuntimeValues {
    VALUES
        .get()
        .expect("runtime_values: снимок не инициализирован из Config (uwuwu#1798)")
}

/// Явная фикстурная инициализация в тестах крейтов-потребителей.
/// Первая запись выигрывает — повтор — no-op (детерминированность пинов).
#[cfg(any(test, feature = "test-support"))]
pub fn init_for_test() {
    let _ = VALUES.set(test_values());
}

// Поток-локальный оверрайд: только тестовые сборки. В проде точки нет
// и каждый аксессор читает снимок напрямую.
#[cfg(any(test, feature = "test-support"))]
std::thread_local! {
    static OVERRIDE: std::cell::RefCell<Option<RuntimeValues>> = const { std::cell::RefCell::new(None) };
}

#[cfg(any(test, feature = "test-support"))]
pub struct OverrideGuard;

#[cfg(any(test, feature = "test-support"))]
impl Drop for OverrideGuard {
    fn drop(&mut self) {
        OVERRIDE.with(|o| *o.borrow_mut() = None);
    }
}

/// Перекрыть значения снимка в текущем потоке (тест звена и проводки).
#[cfg(any(test, feature = "test-support"))]
pub fn override_for_test(values: RuntimeValues) -> OverrideGuard {
    OVERRIDE.with(|o| *o.borrow_mut() = Some(values));
    OverrideGuard
}
