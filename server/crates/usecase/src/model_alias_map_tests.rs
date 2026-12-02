//! Как agents из карты моделей (#1154) читают алиасы (#1684). Тесты
//! контракта `SpawnModels`: раскладка, матрица секций, громкие отказы.

use crate::model_aliases::{ModelAlias, ModelAliases};
use crate::spawn_models::{
    canonical_assignments, peak_applies, peak_policy_for_model, SpawnModels,
};
use std::collections::HashMap;
use uwuwu_domain::{Agent, Complexity, PeakWindow, SpawnModel, SpawnPolicy};

fn strings(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

/// uwuwu#1726: канон из загруженного конфига, без литералов моделей.
fn canonical_raws() -> HashMap<String, String> {
    crate::runtime_cfg::executor::aliases()
}

fn canonical_assignment_raws() -> HashMap<String, String> {
    strings(&[
        ("default", "common"),
        ("developer", "flash"),
        ("plan-reviewer", "smart"),
        ("code-quality-reviewer", "smart"),
        ("tester", "flash"),
        ("test-reviewer", "smart"),
        ("analyst", "common"),
        ("analyst-reviewer", "common"),
        ("dreamer", "common"),
    ])
}

#[test]
fn complexity_shift_moves_alias_before_raw_model_selection() {
    let models =
        SpawnModels::from_config(Some(&canonical_raws()), Some(&canonical_assignment_raws()))
            .expect("явная карта валидна");
    let aliases = canonical_raws();
    let flash = SpawnModel::parse(&aliases["flash"]).unwrap();
    let common = SpawnModel::parse(&aliases["common"]).unwrap();
    let smart = SpawnModel::parse(&aliases["smart"]).unwrap();

    assert_eq!(
        models.for_agent_shifted(Agent::Developer, Complexity::Regular),
        flash,
        "общая сложность — без сдвига"
    );
    assert_eq!(
        models.for_agent_shifted(Agent::Developer, Complexity::High),
        common,
        "высокая — flash→common"
    );
    assert_eq!(
        models.for_agent_shifted(Agent::Developer, Complexity::Low),
        flash,
        "низкая на нижней границе — flash остаётся flash"
    );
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
}

#[test]
fn peak_filter_follows_shifted_model_including_synthetic_map() {
    let policy = SpawnPolicy {
        cup: 10,
        peak: PeakWindow {
            enabled: true,
            start_min: 360,
            end_min: 600,
        },
    };
    let models =
        SpawnModels::from_config(Some(&canonical_raws()), Some(&canonical_assignment_raws()))
            .expect("явная карта валидна");
    let shifted_reviewer = models.for_agent_shifted(Agent::PlanReviewer, Complexity::Low);
    assert!(!peak_applies(&shifted_reviewer));
    assert!(
        !peak_policy_for_model(policy, &shifted_reviewer)
            .peak
            .enabled
    );

    // Синтетическая карта: common→smart даёт присутствие под peak GLM.
    let synthetic = SpawnModels::from_config(
        Some(&canonical_raws()),
        Some(&strings(&[("tester", "common")])),
    )
    .expect("синтетическая карта валидна");
    let shifted_tester = synthetic.for_agent_shifted(Agent::Tester, Complexity::High);
    let smart_raw = canonical_raws();
    assert_eq!(
        shifted_tester,
        SpawnModel::parse(&smart_raw["smart"]).unwrap()
    );
    assert!(peak_applies(&shifted_tester));
    assert_eq!(peak_policy_for_model(policy, &shifted_tester), policy);
}

#[test]
fn canonical_carries_owner_model_map() {
    let models = SpawnModels::canonical();
    let aliases = canonical_raws();
    let flash = SpawnModel::parse(&aliases["flash"]).unwrap();
    let common = SpawnModel::parse(&aliases["common"]).unwrap();
    let smart = SpawnModel::parse(&aliases["smart"]).unwrap();

    for agent in [Agent::Developer, Agent::Tester] {
        assert_eq!(models.for_agent(agent), flash, "{agent:?} — flash");
    }
    for agent in [Agent::Analyst, Agent::Dreamer] {
        assert_eq!(models.for_agent(agent), common, "{agent:?} — common");
    }
    for agent in [
        Agent::PlanReviewer,
        Agent::CodeQualityReviewer,
        Agent::TestReviewer,
    ] {
        assert_eq!(models.for_agent(agent), smart, "{agent:?} — smart");
    }
    assert_eq!(
        models.for_agent(Agent::AnalystReviewer),
        common,
        "AnalystReviewer — common"
    );
    assert_eq!(models.for_default(), common, "bootstrap — common");
}

#[test]
fn alias_level_stays_available_at_runtime() {
    let models = SpawnModels::canonical();
    assert_eq!(models.alias_for_agent(Agent::Tester), ModelAlias::Flash);
    assert_eq!(
        models.alias_for_agent(Agent::PlanReviewer),
        ModelAlias::Smart
    );
    assert_eq!(models.alias_for_agent(Agent::Analyst), ModelAlias::Common);
    assert_eq!(models.alias_for_key("default"), Some(ModelAlias::Common));
    let aliases = canonical_raws();
    assert_eq!(
        models.model_for_alias(ModelAlias::Common),
        &SpawnModel::parse(&aliases["common"]).unwrap()
    );
}

#[test]
fn absent_sections_fall_back_to_full_canon() {
    let models = SpawnModels::from_config(None, None).unwrap();
    assert_eq!(
        models.for_agent(Agent::Tester),
        SpawnModels::canonical().for_agent(Agent::Tester)
    );
    assert_eq!(
        models.for_agent(Agent::Developer),
        SpawnModels::canonical().for_agent(Agent::Developer)
    );
}

#[test]
fn aliases_only_keep_canonical_assignments() {
    let aliases = strings(&[
        ("flash", "p/new-flash#high"),
        ("common", "p/common#high"),
        ("smart", "p/smart#high"),
    ]);
    let models = SpawnModels::from_config(Some(&aliases), None).unwrap();
    let want = SpawnModel::parse("p/new-flash#high").unwrap();
    assert_eq!(
        models.for_agent(Agent::Developer),
        want,
        "Разработчик — новый flash"
    );
    let common_want = SpawnModel::parse("p/common#high").unwrap();
    assert_eq!(
        models.for_default(),
        common_want,
        "bootstrap — канон (common), не новый flash"
    );
    assert_eq!(models.for_agent(Agent::Tester), want, "tester — flash");
}

#[test]
fn assignments_only_keep_canonical_aliases() {
    let assignments = strings(&[
        ("default", "flash"),
        ("developer", "smart"),
        ("tester", "flash"),
    ]);
    let models = SpawnModels::from_config(None, Some(&assignments)).unwrap();
    let aliases = canonical_raws();
    assert_eq!(
        models.for_agent(Agent::Developer),
        SpawnModel::parse(&aliases["smart"]).unwrap()
    );
    assert_eq!(
        models.for_agent(Agent::Tester),
        SpawnModel::parse(&aliases["flash"]).unwrap()
    );
}

#[test]
fn both_sections_resolve_to_flat_models() {
    let models =
        SpawnModels::from_config(Some(&canonical_raws()), Some(&canonical_assignment_raws()))
            .unwrap();
    let canonical = SpawnModels::canonical();
    assert_eq!(models.keys(), canonical.keys());
    for key in canonical.keys() {
        assert_eq!(models.alias_for_key(key), canonical.alias_for_key(key));
        assert_eq!(models.get(key), canonical.get(key));
    }
}

#[test]
fn custom_assignment_moves_agent_and_its_runtime_alias() {
    let aliases = strings(&[
        ("flash", "p/flash-custom#high"),
        ("common", "p/common-custom#high"),
        ("smart", "p/smart-custom#high"),
    ]);
    let assignments = strings(&[
        ("default", "smart"),
        ("tester", "flash"),
        ("developer", "flash"),
    ]);
    let models = SpawnModels::from_config(Some(&aliases), Some(&assignments)).unwrap();
    let flash = SpawnModel::parse("p/flash-custom#high").unwrap();
    let smart = SpawnModel::parse("p/smart-custom#high").unwrap();
    assert_eq!(models.for_agent(Agent::Tester), flash);
    assert_eq!(models.alias_for_agent(Agent::Tester), ModelAlias::Flash);
    assert_eq!(models.for_agent(Agent::Developer), flash);
    assert_eq!(models.alias_for_agent(Agent::Developer), ModelAlias::Flash);
    // bootstrap идёт через for_default(), а не get(): default ≠ developer
    // ловит и подмену моделью developer, и жёсткий flash-алиас в методе.
    assert_eq!(models.for_default(), smart);
    assert_eq!(models.alias_for_key("default"), Some(ModelAlias::Smart));
    assert_eq!(
        models.get("analyst"),
        None,
        "пропущенный ключ не должен тихо появляться в карте"
    );
}

#[test]
fn unknown_alias_in_assignment_is_loud() {
    let assignments = strings(&[("tester", "turbo")]);
    let error = SpawnModels::from_config(None, Some(&assignments)).unwrap_err();
    assert!(error.contains("[executor.models].tester"), "{error}");
    assert!(error.contains("turbo"), "{error}");
}

#[test]
fn incomplete_alias_section_names_missing_key() {
    let aliases = strings(&[("flash", "p/flash#high"), ("common", "p/common#high")]);
    let error = SpawnModels::from_config(Some(&aliases), None).unwrap_err();
    // Имя ключа в кавычках: счётчик «получено ключей 2» и безымённый
    // «нет алиаса smart» этот пин не проходят.
    assert_eq!(error, "[executor.model_aliases]: нет алиаса 'smart'");
}

#[test]
fn two_missing_aliases_name_each() {
    let aliases = strings(&[("flash", "p/flash#high")]);
    let error = SpawnModels::from_config(Some(&aliases), None).unwrap_err();
    assert!(error.contains("'common'"), "{error}");
    assert!(error.contains("'smart'"), "{error}");
}

#[test]
fn extra_alias_key_is_loud() {
    let mut aliases = canonical_raws();
    aliases.insert("turbo".into(), "p/turbo#high".into());
    let error = SpawnModels::from_config(Some(&aliases), None).unwrap_err();
    assert!(error.contains("turbo"), "{error}");
}

#[test]
fn bad_raw_in_alias_section_names_alias() {
    let mut aliases = canonical_raws();
    aliases.insert("smart".into(), "без-слэша".into());
    let error = SpawnModels::from_config(Some(&aliases), None).unwrap_err();
    assert!(error.contains("[executor.model_aliases].smart"), "{error}");
}

#[test]
fn missing_agent_key_falls_back_to_canon() {
    let aliases = ModelAliases::canonical();
    let assignments = HashMap::from([("dreamer".to_string(), ModelAlias::Flash)]);
    let models = SpawnModels::new(aliases, assignments);
    assert_eq!(
        models.for_agent(Agent::Tester),
        SpawnModels::canonical().for_agent(Agent::Tester)
    );
    assert_eq!(models.for_default(), SpawnModels::canonical().for_default());
    assert_eq!(
        models.for_agent(Agent::Dreamer),
        SpawnModel::parse(&crate::runtime_cfg::executor::aliases()["flash"]).unwrap(),
        "явный ключ побеждает канон"
    );
}

#[test]
fn missing_default_key_logs_key_missing_and_uses_canon() {
    use crate::pipeline::degraded_list_support::{has_exact_field, trap_events};
    let aliases = ModelAliases::canonical();
    let assignments = HashMap::from([("developer".to_string(), ModelAlias::Flash)]);
    let models = SpawnModels::new(aliases, assignments);

    let (guard, records) = trap_events();
    let model = models.for_default();
    drop(guard);

    assert_eq!(model, SpawnModels::canonical().for_default());
    assert!(
        has_exact_field(
            &records.lock().unwrap(),
            "event",
            "spawn_models.key_missing"
        ),
        "пропуск default — громкий warn, не тихая подмена"
    );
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
fn one_alias_edit_changes_whole_group() {
    let mut aliases = canonical_raws();
    aliases.insert("flash".into(), "p/new-flash#high".into());
    let models = SpawnModels::from_config(Some(&aliases), None).unwrap();
    let want = SpawnModel::parse("p/new-flash#high").unwrap();
    for key in ["developer", "tester"] {
        assert_eq!(models.get(key), Some(&want), "{key} — новый flash");
    }
    for key in ["default", "analyst"] {
        assert_eq!(
            models.get(key),
            Some(&SpawnModel::parse(&aliases["common"]).unwrap()),
            "{key} — common, правка flash его не задевает (#1830, #1833)"
        );
    }
}

#[test]
fn canonical_assignments_cover_every_agent() {
    let assignments = canonical_assignments();
    for agent in [
        Agent::Developer,
        Agent::PlanReviewer,
        Agent::CodeQualityReviewer,
        Agent::Tester,
        Agent::TestReviewer,
        Agent::Analyst,
        Agent::AnalystReviewer,
        Agent::Dreamer,
    ] {
        assert!(
            assignments.contains_key(crate::naming::agent_name(agent)),
            "нет назначения для {agent:?}"
        );
    }
}
