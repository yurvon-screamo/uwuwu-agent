//! Пины CUP-гвардов сайдкаров (#1313): dreamer держит запуск хода
//! наполненным капом. Пин не вакуумный: есть контроль-ран на свободном
//! капе, где маршрут реально спавнит (Ok(1)).
//! Отказ-семантика reachable (#1450) здесь не пинится — её закрывают
//! router/crons/tick-тесты #1450.

use crate::pipeline::dreamer::DreamerUseCase;
use crate::pipeline::tick_tests::{empty_tick_state, gateway_with_busy_sessions};
use crate::ports::Clock;
use crate::router::SessionRouter;
use crate::spawn_models::models_fixture;
use std::sync::Arc;
use uwuwu_domain::{PeakWindow, UtcMinute};

/// Часы с большим now_ms — филлеры updated_ms=0 дозревают до idle-кандидатов
/// дримера ([pipeline] dreamer_idle_ms) при фиксированном времени.
pub(crate) struct DreamerClock;
impl Clock for DreamerClock {
    fn utc_minute(&self) -> UtcMinute {
        UtcMinute {
            minute_of_day: 100,
            weekday: 3,
        }
    }
    fn now_ms(&self) -> u64 {
        100_000_000
    }
}

fn dreamer(cup: usize) -> DreamerUseCase {
    let state = empty_tick_state();
    state.mark_dreamer_sessions_seeded();
    DreamerUseCase {
        sessions: Arc::new(SessionRouter::uniform(gateway_with_busy_sessions(
            2,
            "succeeded",
        ))),
        state,
        clock: Arc::new(DreamerClock),
        models: Arc::new(models_fixture()),
        checkout: "/tmp/checkout".into(),
        cup,
        peak: PeakWindow::default(),
        tasks: None,
    }
}

/// Дример-спавн при полном капе откладывается (dreamer.held_cup);
/// контроль: свободный кап — дример реально дримит (не вакуум).
#[tokio::test]
async fn dreamer_spawn_held_when_cup_full() {
    // Занятые филлеры держат кап, но не кандидаты (#2150); кандидат — последний
    // филлер фикстуры с непустым outcome, без гейта дример бы его задримил
    assert_eq!(
        dreamer(1).tick().await.unwrap(),
        0,
        "кап полон — дример отложен"
    );
    assert_eq!(
        dreamer(7).tick().await.unwrap(),
        1,
        "контроль: дример спавнит"
    );
}
