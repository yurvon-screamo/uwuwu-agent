//! Пины живой формы пробы терминального хода (#2793): сырые хвосты,
//! снятые с одноразового opencode serve 2.6.4 20.12.2026 (фикстура
//! `tests/fixtures/turn_probe_live_tails_2793.json`), прогоняются через
//! производственный `turn_probe_of` — прецедент
//! `message_activity_reads_live_203_shape`. Плюс вынесенный из матрицы
//! классификатора пин `kind_label` (#2793 ревью Low-2).

use super::parse::turn_probe_of;
use super::*;

const LIVE_TAILS: &str = include_str!("../../../tests/fixtures/turn_probe_live_tails_2793.json");

fn live_msgs(key: &str) -> Vec<Value> {
    let root: Value = serde_json::from_str(LIVE_TAILS).expect("фикстура живой пробы — JSON");
    root[key]["data"]
        .as_array()
        .unwrap_or_else(|| panic!("в фикстуре нет хвоста {key}"))
        .clone()
}

#[test]
fn live_interrupt_tail_is_returnable_from_assistant_error() {
    // Живой interrupt-хвост 2.6.4: idle{outcome:interrupted} сверху,
    // ассистент finish=error error{type:aborted, message:"Step interrupted"}.
    // Проба читает error из ассистента, смерть — по его time.created.
    let probe = turn_probe_of(&live_msgs("interrupt"));
    assert!(probe.returnable_turn(), "живой interrupt-хвост возвращаем");
    assert_eq!(probe.idle_outcome.as_deref(), Some("interrupted"));
    assert!(!probe.superseded, "свежий ход не superseded");
    let err = probe.error.expect("error из ассистента");
    assert_eq!(err.kind, "aborted");
    assert!(err.is_interrupted());
    assert_eq!(
        probe.death_created_ms,
        Some(1797737196116),
        "смерть — created ассистента-носителя ошибки"
    );
}

#[test]
fn live_no_route_idle_tail_parks_as_owner_exception() {
    // Живой failed-хвост 2.6.4 (модель openai/gpt-4o): idle{outcome:failed}
    // с provider.no-route поверх user, ассистента нет. Проба читает ошибку
    // из idle, смерть — по created idle; no-route — парковка владельцу.
    let probe = turn_probe_of(&live_msgs("provider_no_route"));
    assert!(!probe.returnable_turn(), "no-route не возвращается");
    assert_eq!(probe.idle_outcome.as_deref(), Some("failed"));
    assert!(!probe.superseded);
    let err = probe.error.expect("ошибка из idle-записи");
    assert_eq!(err.kind, "provider.no-route");
    assert!(!err.is_interrupted());
    assert!(!err.is_transient(), "исключение no-route важнее маркеров");
    assert_eq!(
        probe.death_created_ms,
        Some(1797737206539),
        "смерть — created idle-записи-источника ошибки"
    );
}

#[test]
fn live_succeeded_tail_has_no_error() {
    // Живой succeeded-хвост 2.6.4: idle{outcome:succeeded} + assistant stop.
    // Проба не находит терминальной ошибки — живая молчащая сессия паркуется.
    let probe = turn_probe_of(&live_msgs("succeeded"));
    assert!(probe.error.is_none());
    assert_eq!(probe.idle_outcome.as_deref(), Some("succeeded"));
    assert!(!probe.superseded);
    assert!(!probe.returnable_turn());
    assert_eq!(probe.death_created_ms, None);
}

#[test]
fn turn_error_kind_label_normalizes_empty_kind() {
    // #2793 ревью Low-2: метка пустого kind — единственная точка правила
    // (`kind_label`), вынесено из матрицы классификатора в отдельный пин.
    let empty = uwuwu_usecase::TurnError {
        kind: String::new(),
        status: None,
        message: String::new(),
    };
    assert_eq!(empty.kind_label(), "unknown");
    let named = uwuwu_usecase::TurnError {
        kind: "provider.auth".into(),
        status: Some(401),
        message: "Unauthorized".into(),
    };
    assert_eq!(named.kind_label(), "provider.auth");
}
