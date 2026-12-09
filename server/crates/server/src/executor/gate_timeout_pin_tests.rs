//! Пины таймаута gate-клиента (#1831): тело модуля вынесено из
//! opencode.rs (#[path]-сиблинг) — инлайновый рост file-complexity
//! тронутого файла — Common (ревью круг 2), приём тот же, что закрыл
//! config.rs (committed_configs_tests.rs).

use super::{Duration, OpencodeClient};
use uwuwu_usecase::AgentSessionGateway;

/// Пин величины (#1831): проводка #1726 переписала исходные 20 секунд
/// в `gate_http_timeout_secs` как миллисекунды (20000) — таймаут
/// клиента opencode вырос до ~5,5 ч, зависший запрос подвешивал
/// однопоточный tick_loop на полдня (класс инцидента #1502).
/// Коридор секунд: нижняя граница дублирует `validate_runtime` (> 0),
/// верхняя — tick poll_sec живого конфига, строго ниже: висящий
/// gate-вызов без per-request бюджета не глотает тик целиком.
#[test]
fn gate_http_timeout_is_pinned() {
    let secs = uwuwu_usecase::runtime_cfg::bots::gate_http_timeout_secs();
    assert!(
        (1..uwuwu_usecase::runtime_cfg::poll_sec()).contains(&secs),
        "gate_http_timeout_secs = {secs} вне коридора секунд 1..poll_sec \
         — миллисекундная проводка или безумная величина (#1831)"
    );
}

/// Поведенческий пин (#1831): зависший (молчащий) эндпоинт —
/// транспортная ошибка ровно по клиентскому таймауту. Регрессия
/// класса #1502 (клиент без `.timeout()`) падает громко, а не вешает
/// прогон: под паузой виртуальное время движется только к ближайшему
/// таймеру, и первым срабатывает сторож `tokio::time::timeout`.
/// Величину (не миллисекунды) держит `gate_http_timeout_is_pinned`.
#[tokio::test(start_paused = true)]
async fn hung_endpoint_times_out_at_client_timeout() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!(
        "http://127.0.0.1:{}",
        listener.local_addr().expect("addr").port()
    );
    std::thread::spawn(move || {
        // Сокет открыт и молчит: привязка `_held` держит сокет до
        // конца теста — преждевременный EOF дал бы быструю ошибку
        // вместо таймаута (park без unpark не возвращается).
        let Ok((_held, _)) = listener.accept() else {
            return;
        };
        std::thread::park();
    });
    let expected = Duration::from_secs(uwuwu_usecase::runtime_cfg::bots::gate_http_timeout_secs());
    let started = tokio::time::Instant::now();
    let outcome = tokio::time::timeout(
        // Сторож строго больше клиентского таймаута: первым срабатывает
        // только на регрессии «клиент без таймаута».
        expected + Duration::from_secs(60),
        OpencodeClient::new(base, "p".into(), None).list_sessions(),
    )
    .await;
    let sessions = match outcome {
        // Сторож сработал первым — таймера у клиента нет.
        Err(_) => panic!(
            "сторож сработал: клиент без таймаута на молчащем эндпоинте — \
             регресс класса #1502 (#1831)"
        ),
        Ok(sessions) => sessions,
    };
    assert!(
        sessions.is_err(),
        "молчащий эндпоинт — Err по клиентскому таймауту"
    );
    let waited = started.elapsed();
    assert!(
        waited >= expected && waited < expected + Duration::from_secs(2),
        "таймаут должен сработать на {expected:?}, пришло {waited:?} (#1831)"
    );
}
