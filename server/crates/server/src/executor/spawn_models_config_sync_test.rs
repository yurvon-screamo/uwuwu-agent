//! Поведенческие проверки карты моделей (#2475): карты живут в
//! `spawn_settings` реестра; граница — `SpawnModels::from_config`
//! над картами из БД (прежде — inline TOML → ExecutorCfg).

use std::collections::HashMap;
use uwuwu_usecase::SpawnModels;

fn map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// Raw алиаса flash задан один раз, а назначение tester —
/// неканоническое — доезжает через ту же границу from_config.
#[test]
fn alias_raw_drives_whole_group_and_noncanonical_assignment() {
    let aliases = map(&[
        ("flash", "p/new-flash#high"),
        ("common", "p/common#high"),
        ("smart", "p/smart#high"),
    ]);
    let assignments = map(&[
        ("default", "flash"),
        ("developer", "flash"),
        ("analyst", "flash"),
        ("tester", "common"),
        ("plan-reviewer", "smart"),
        ("code-quality-reviewer", "smart"),
        ("test-reviewer", "smart"),
        ("analyst-reviewer", "common"),
        ("dreamer", "smart"),
    ]);
    let models = SpawnModels::from_config(&aliases, &assignments, "zai-coding-plan")
        .expect("карта собирается");
    let want = uwuwu_domain::SpawnModel::parse("p/new-flash#high").unwrap();
    let common = uwuwu_domain::SpawnModel::parse("p/common#high").unwrap();
    for key in ["default", "developer", "analyst"] {
        assert_eq!(models.get(key), Some(&want), "{key} — новый flash");
    }
    assert_eq!(
        models.get("tester"),
        Some(&common),
        "неканоническое назначение tester → common не доехало"
    );
    assert_eq!(
        models.model_for_alias(uwuwu_usecase::ModelAlias::Common),
        &common,
        "алиас common не тронут правкой flash"
    );
    let smart = uwuwu_domain::SpawnModel::parse("p/smart#high").unwrap();
    assert_eq!(
        models.get("plan-reviewer"),
        Some(&smart),
        "правка flash не задела smart"
    );
}

/// Неизвестный алиас в карте назначений — громкая ошибка с именем
/// ключа, а не тихий канон.
#[test]
fn unknown_alias_is_loud_at_startup() {
    let aliases = map(&[
        ("flash", "p/flash#high"),
        ("common", "p/common#high"),
        ("smart", "p/smart#high"),
    ]);
    let assignments = map(&[("default", "flash"), ("tester", "turbo")]);
    let error = SpawnModels::from_config(&aliases, &assignments, "zai-coding-plan")
        .expect_err("неизвестный алиас отклоняется");
    assert!(
        error.contains("[spawn_settings.assignments].tester"),
        "{error}"
    );
    assert!(error.contains("turbo"), "{error}");
}
