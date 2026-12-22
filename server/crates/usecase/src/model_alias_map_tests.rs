//! Как agents из карты моделей (#1154) читают алиасы (#1684). Тесты
//! контракта `SpawnModels`: раскладка, матрица секций, громкие отказы.
//! uwuwu#1798: все карты явные (фикстур); фолбэки алиасов — #2738.

use crate::model_aliases::{ModelAlias, ModelAliases};
use crate::spawn_models::{models_fixture, peak_applies, peak_policy_for_model, SpawnModels};
use std::collections::HashMap;
use uwuwu_domain::{Agent, Complexity, PeakWindow, SpawnModel, SpawnPolicy};

fn strings(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

/// Синтетическая тройка файла (uwuwu#2312): ожидания выводятся из этих
/// констант, а не повторяют литералы; живая раскладка тут не зеркалится.
const FLASH_RAW: &str = "test/flash-model#high";
const COMMON_RAW: &str = "test/common-model#high";
const SMART_RAW: &str = "test/smart-model#max";

/// Именованный фикстур алиасов — явные raw-модели, не встроенный конфиг.
fn fixture_alias_raws() -> HashMap<String, String> {
    strings(&[
        ("flash", FLASH_RAW),
        ("common", COMMON_RAW),
        ("smart", SMART_RAW),
    ])
}

fn fixture_assignment_raws() -> HashMap<String, String> {
    strings(&[
        ("default", "common"),
        ("developer", "flash"),
        ("plan-reviewer", "smart"),
        ("code-quality-reviewer", "smart"),
        ("tester", "flash"),
        ("test-reviewer", "smart"),
        ("analyst", "common"),
        ("dreamer", "smart"),
    ])
}

/// Тестовый билдер: отсутствующая часть карты берётся из фикстура, а не
/// из канона — тест смены алиаса не зависит от живого носителя.
fn from_parts(
    aliases: Option<&HashMap<String, String>>,
    assignments: Option<&HashMap<String, String>>,
) -> Result<SpawnModels, String> {
    let alias_map = aliases.cloned().unwrap_or_else(fixture_alias_raws);
    let assignment_map = assignments.cloned().unwrap_or_else(fixture_assignment_raws);
    SpawnModels::from_config(&alias_map, &assignment_map, "zai-coding-plan")
}

#[test]
fn complexity_shift_moves_alias_before_raw_model_selection() {
    let models = from_parts(None, None).expect("фикстур валиден");
    let flash = SpawnModel::parse(FLASH_RAW).unwrap();
    let common = SpawnModel::parse(COMMON_RAW).unwrap();
    assert_eq!(
        models.for_agent_shifted(Agent::Developer, Complexity::Regular),
        flash
    );
    assert_eq!(
        models.for_agent_shifted(Agent::Developer, Complexity::High),
        common,
        "alias реально двинулся вверх (raw-модель common)"
    );
    assert_eq!(
        models.for_agent_shifted(Agent::Developer, Complexity::Low),
        flash,
        "низкая на нижней границе — flash остаётся flash"
    );
    let smart = SpawnModel::parse(SMART_RAW).unwrap();
    assert_eq!(
        models.for_agent_shifted(Agent::PlanReviewer, Complexity::Low),
        common,
        "низкая — smart→common"
    );
    assert_eq!(
        models.for_agent_shifted(Agent::PlanReviewer, Complexity::High),
        smart,
        "высокая на верхней границе — smart остаётся smart"
    );
    // Синтетика: flash и common — разные raw-модели, но сдвиг дополнительно
    // пинится по ключу алиаса, а не только по строке.
    assert_eq!(
        models.alias_for_key_shifted("developer", Complexity::High),
        ModelAlias::Common
    );
}

#[test]
fn alias_level_stays_available_at_runtime() {
    let models = models_fixture();
    assert_eq!(models.alias_for_agent(Agent::Tester), ModelAlias::Flash);
    assert_eq!(
        models.alias_for_agent(Agent::PlanReviewer),
        ModelAlias::Smart
    );
    assert_eq!(models.alias_for_agent(Agent::Analyst), ModelAlias::Common);
    assert_eq!(models.alias_for_key("default"), Some(ModelAlias::Common));
    assert_eq!(
        models.model_for_alias(ModelAlias::Common),
        &SpawnModel::parse(COMMON_RAW).unwrap()
    );
}

#[test]
fn custom_alias_edit_changes_whole_group() {
    let aliases = strings(&[
        ("flash", "p/new-flash#high"),
        ("common", "p/new-common#high"),
        ("smart", "p/new-smart#high"),
    ]);
    let models = from_parts(Some(&aliases), None).expect("карта валидна");
    assert_eq!(
        models.for_agent(Agent::Developer),
        SpawnModel::parse("p/new-flash#high").unwrap()
    );
    assert_eq!(
        models.for_default(),
        SpawnModel::parse("p/new-common#high").unwrap()
    );
}

#[test]
fn custom_assignment_moves_agent_and_its_runtime_alias() {
    let aliases = fixture_alias_raws();
    let assignments = strings(&[
        ("default", "smart"),
        ("tester", "flash"),
        ("developer", "flash"),
        ("plan-reviewer", "smart"),
        ("code-quality-reviewer", "smart"),
        ("test-reviewer", "smart"),
        ("analyst", "common"),
        ("dreamer", "smart"),
    ]);
    let models = from_parts(Some(&aliases), Some(&assignments)).expect("карта валидна");
    assert_eq!(
        models.for_agent(Agent::Tester),
        SpawnModel::parse(FLASH_RAW).unwrap()
    );
    assert_eq!(models.alias_for_agent(Agent::Tester), ModelAlias::Flash);
    assert_eq!(models.for_default(), SpawnModel::parse(SMART_RAW).unwrap());
    assert_eq!(models.alias_for_key("default"), Some(ModelAlias::Smart));
}

#[test]
fn unknown_alias_in_assignment_is_loud() {
    let mut assignments = fixture_assignment_raws();
    assignments.insert("tester".into(), "turbo".into());
    let error = from_parts(None, Some(&assignments)).expect_err("алиас unknown");
    assert!(
        error.contains("[spawn_settings.assignments].tester"),
        "{error}"
    );
    assert!(error.contains("turbo"), "{error}");
}

#[test]
fn incomplete_alias_section_names_missing_key() {
    let aliases = strings(&[("flash", "p/flash#high"), ("common", "p/common#high")]);
    let error = from_parts(Some(&aliases), None).expect_err("нет smart");
    // Имя ключа в кавычках: счётчик «получено ключей 2» и безымённый
    // «нет алиаса smart» этот пин не проходят.
    assert_eq!(error, "[spawn_settings.aliases]: нет алиаса 'smart'");
}

#[test]
fn two_missing_aliases_name_each() {
    let aliases = strings(&[("flash", "p/flash#high")]);
    let error = from_parts(Some(&aliases), None).expect_err("нет common и smart");
    assert!(error.contains("'common'"), "{error}");
    assert!(error.contains("'smart'"), "{error}");
}

#[test]
fn extra_alias_key_is_loud() {
    let mut aliases = fixture_alias_raws();
    aliases.insert("turbo".into(), "p/turbo#high".into());
    let error = from_parts(Some(&aliases), None).expect_err("лишний алиас");
    assert!(error.contains("turbo"), "{error}");
}

#[test]
fn bad_raw_in_alias_section_names_alias() {
    let mut aliases = fixture_alias_raws();
    aliases.insert("smart".into(), "без-слэша".into());
    let error = from_parts(Some(&aliases), None).expect_err("кривой raw");
    assert!(error.contains("[spawn_settings.aliases].smart"), "{error}");
}

#[test]
fn peak_gate_applies_only_to_target_provider() {
    let provider = "zai-coding-plan";
    let target = SpawnModel::parse("zai-coding-plan/glm#high").unwrap();
    let other = SpawnModel::parse("opencode-go/hy4-flash#high").unwrap();
    assert!(peak_applies(&target, provider));
    assert!(!peak_applies(&other, provider));
    let policy = SpawnPolicy {
        cup: 7,
        peak: PeakWindow {
            enabled: true,
            start_min: 0,
            end_min: 1439,
        },
    };
    assert_eq!(
        peak_policy_for_model(policy, &target, provider)
            .peak
            .enabled,
        policy.peak.enabled
    );
    assert!(!peak_policy_for_model(policy, &other, provider).peak.enabled);
    let window = PeakWindow {
        enabled: true,
        start_min: 0,
        end_min: 1439,
    };
    assert!(window.holds(uwuwu_domain::UtcMinute {
        minute_of_day: 0,
        weekday: 1
    }));
}

#[test]
fn model_string_parses_with_variant() {
    let sm = SpawnModel::parse("opencode-go/hy4-flash-free#max").unwrap();
    assert_eq!(sm.model.provider(), "opencode-go");
    assert_eq!(sm.model.id(), "hy4-flash-free");
    assert_eq!(sm.variant.as_deref(), Some("max"));
    let plain = SpawnModel::parse("p/id").unwrap();
    assert_eq!(plain.variant, None);
    assert!(SpawnModel::parse("без-слэша").is_err());
    assert!(SpawnModel::parse("/id").is_err());
}

#[test]
fn fixture_assignments_cover_every_agent() {
    let assignments = fixture_assignment_raws();
    for agent in [
        Agent::Developer,
        Agent::PlanReviewer,
        Agent::CodeQualityReviewer,
        Agent::Tester,
        Agent::TestReviewer,
        Agent::Analyst,
        Agent::Dreamer,
    ] {
        let key = crate::naming::agent_name(agent);
        assert!(assignments.contains_key(key), "{key}: нет назначения");
    }
    assert!(assignments.contains_key("default"));
}

#[test]
fn peak_filter_follows_shifted_model_including_synthetic_map() {
    let provider = "zai-coding-plan";
    let policy = SpawnPolicy {
        cup: 10,
        peak: PeakWindow {
            enabled: true,
            start_min: 360,
            end_min: 600,
        },
    };
    let models = from_parts(None, None).expect("фикстур валиден");
    let shifted = models.for_agent_shifted(Agent::PlanReviewer, Complexity::Low);
    assert!(!peak_applies(&shifted, provider));
    assert!(
        !peak_policy_for_model(policy, &shifted, provider)
            .peak
            .enabled
    );

    // Синтетическая карта: tester→smart даёт присутствие под peak GLM
    // (smart фикстура — не GLM, поэтому карта синтетическая: GLM задан явно).
    let aliases = strings(&[
        ("flash", FLASH_RAW),
        ("common", COMMON_RAW),
        ("smart", "zai-coding-plan/glm-test#high"),
    ]);
    let assignments = fixture_assignment_raws();
    let mut shifted_assignments = assignments.clone();
    shifted_assignments.insert("tester".into(), "smart".into());
    let synthetic = from_parts(Some(&aliases), Some(&shifted_assignments))
        .expect("синтетическая карта валидна");
    let tester = synthetic.for_agent_shifted(Agent::Tester, Complexity::High);
    assert_eq!(
        tester,
        SpawnModel::parse("zai-coding-plan/glm-test#high").unwrap()
    );
    assert!(peak_applies(&tester, provider));
    // Провайдер пика из конфига: сдвинутая модель common под peak.
    let common_under_peak = SpawnModel::parse("zai-coding-plan/glm-peak#high").unwrap();
    assert!(peak_applies(&common_under_peak, provider));
    assert_eq!(
        peak_policy_for_model(policy, &common_under_peak, provider),
        policy
    );
}

/// Неизвестный ключ назначений игнорируется с warn (#2981): легаси-роль
/// вне Agent::ALL (analyst-reviewer) не должна ронять старт на старой
/// карте в PG. Недостающие ключи ролей из ALL — по-прежнему ошибка.
#[test]
fn unknown_assignment_key_is_ignored_with_tolerance() {
    let mut assignments = fixture_assignment_raws();
    assignments.insert("uwuwu-probe-agent".into(), "flash".into());
    let models = from_parts(None, Some(&assignments))
        .expect("неизвестный ключ игнорируется, карта собирается");
    assert!(
        !models.keys().contains(&"uwuwu-probe-agent"),
        "пробный ключ в карту не попал: {:?}",
        models.keys()
    );
    assert!(
        models.keys().contains(&"analyst"),
        "обязательные роли на месте: {:?}",
        models.keys()
    );
}

// Пины model_aliases (#2738): сдвиг лестницы, фикстура, фолбэки.

#[test]
fn alias_shift_clamps_at_flash_and_smart() {
    assert_eq!(ModelAlias::Flash.shift(-1), ModelAlias::Flash);
    assert_eq!(ModelAlias::Flash.shift(1), ModelAlias::Common);
    assert_eq!(ModelAlias::Common.shift(1), ModelAlias::Smart);
    assert_eq!(ModelAlias::Common.shift(-1), ModelAlias::Flash);
    assert_eq!(ModelAlias::Smart.shift(1), ModelAlias::Smart);
    assert_eq!(ModelAlias::Smart.shift(-1), ModelAlias::Common);
    assert_eq!(ModelAlias::Common.shift(0), ModelAlias::Common);
}

/// Пин контракта фикстура (uwuwu#2312): три синтетические модели
/// попарно различны — при равных строках перестановка алиасов
/// тестам невидима; провайдер `test` никогда не под пиком.
#[test]
fn test_fixture_models_are_pairwise_distinct_and_off_peak() {
    // Arrange + Act
    let fixture = ModelAliases::test_aliases();

    // Assert
    assert_ne!(
        fixture.get(ModelAlias::Flash),
        fixture.get(ModelAlias::Common),
        "flash и common фикстура обязаны различаться строкой"
    );
    assert_ne!(
        fixture.get(ModelAlias::Flash),
        fixture.get(ModelAlias::Smart),
        "flash и smart фикстура обязаны различаться строкой"
    );
    assert_ne!(
        fixture.get(ModelAlias::Common),
        fixture.get(ModelAlias::Smart),
        "common и smart фикстура обязаны различаться строкой"
    );
    for alias in ModelAlias::ALL {
        assert_eq!(
            fixture.get(alias).model.provider(),
            "test",
            "фикстура вне пика zai-coding-plan"
        );
    }
}

#[test]
fn fallbacks_parse_and_equal_main_normalizes_to_none() {
    let mains: HashMap<String, String> = [
        ("flash", "prov/flash#high"),
        ("common", "prov/common#high"),
        ("smart", "glm/smart#high"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let fallbacks: HashMap<String, String> =
        [("smart", "prov/common#high"), ("flash", "prov/flash#high")]
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
    let aliases = ModelAliases::from_maps(&mains, &fallbacks).expect("карты валидны");
    assert_eq!(
        aliases.fallback(ModelAlias::Smart).map(|m| m.model.id()),
        Some("common"),
        "фолбэк smart задан"
    );
    assert_eq!(
        aliases.fallback(ModelAlias::Flash),
        None,
        "фолбэк, равный основной, нормализован в отсутствие"
    );
    assert_eq!(aliases.fallback(ModelAlias::Common), None);
}

#[test]
fn fallback_with_unknown_alias_is_rejected() {
    let mains: HashMap<String, String> = [
        ("flash", "prov/flash#high"),
        ("common", "prov/common#high"),
        ("smart", "prov/smart#high"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let fallbacks: HashMap<String, String> = [("turbo", "prov/x#high")]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let err = ModelAliases::from_maps(&mains, &fallbacks).unwrap_err();
    assert!(err.contains("turbo"), "имя ключа названо: {err}");
}
