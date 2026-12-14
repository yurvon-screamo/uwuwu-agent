//! Карта моделей спавнов (#1154, #1684): raw-модель живёт на алиасе
//! flash/common/smart, агенты и `default` ссылаются на алиас. Сервер кладёт
//! модель в тело спавна (`SessionSpec.model`), деф-файлы агентов моделей
//! не несут. Уровень алиаса доступен в рантайме для сдвига из #1689.
//! Носитель значений — `spawn_settings` реестра (#2475, до этого —
//! `Config`, uwuwu#1798): канон-фолбэков и второго raw-слоя нет.

use crate::model_aliases::{ModelAlias, ModelAliases};
use crate::naming;
use std::collections::HashMap;
use uwuwu_domain::{Agent, Complexity, Slot, SpawnModel, SpawnPolicy};

/// Peak-гейт применяется только к этапам целевого провайдера.
pub fn peak_applies(model: &SpawnModel, provider: &str) -> bool {
    model.model.provider() == provider
}

/// Право high-приоритета обходить пик (#2206, слово владельца 09.12):
/// ревьюер-стадии его не имеют — даже high ждёт конца окна.
pub fn peak_high_bypass(slot: Slot) -> bool {
    !slot.is_review()
}

/// Один механизм фильтра пика для всех точек гейта (#1680/#1689):
/// нецелевой провайдер работает в окне, `SpawnPolicy` копируется.
pub fn peak_policy_for_model(
    policy: SpawnPolicy,
    model: &SpawnModel,
    provider: &str,
) -> SpawnPolicy {
    if peak_applies(model, provider) {
        policy
    } else {
        let mut filtered = policy;
        filtered.peak.enabled = false;
        filtered
    }
}

#[derive(Debug, Clone)]
pub struct SpawnModels {
    aliases: ModelAliases,
    assignments: HashMap<String, ModelAlias>,
    /// Провайдер peak-окна из `[pipeline] peak_provider` — часть того же
    /// загруженного конфига, что и карты (uwuwu#1798).
    peak_provider: String,
}

impl SpawnModels {
    pub fn new(
        aliases: ModelAliases,
        assignments: HashMap<String, ModelAlias>,
        peak_provider: String,
    ) -> Self {
        Self {
            aliases,
            assignments,
            peak_provider,
        }
    }

    /// Две карты из `spawn_settings` (реестр, #2475) и провайдер пика.
    /// Неполная карта — отказ с именем ключа: неполное состояние невозможно
    /// и здесь, и на старте сервера (uwuwu#1798, контракт 4).
    pub fn from_config(
        alias_raw: &HashMap<String, String>,
        assignment_raw: &HashMap<String, String>,
        peak_provider: &str,
    ) -> Result<Self, String> {
        let aliases = ModelAliases::from_map(alias_raw)?;
        // Лишний ключ назначения — отказ с именем (#2475 ревью Low:
        // до переезда это ловил validate конфига; алиасы from_map
        // неизвестные ключи отклоняют симметрично).
        let mut allowed: Vec<&str> = [
            Agent::Developer,
            Agent::PlanReviewer,
            Agent::CodeQualityReviewer,
            Agent::Tester,
            Agent::TestReviewer,
            Agent::Analyst,
            Agent::AnalystReviewer,
            Agent::Dreamer,
        ]
        .iter()
        .map(|agent| naming::agent_name(*agent))
        .collect();
        allowed.push("default");
        let mut extra: Vec<&str> = assignment_raw
            .keys()
            .map(String::as_str)
            .filter(|k| !allowed.contains(k))
            .collect();
        extra.sort_unstable();
        if let Some(key) = extra.first() {
            return Err(format!(
                "[spawn_settings.assignments].{key}: лишний ключ назначения"
            ));
        }
        let assignments = assignment_raw
            .iter()
            .map(|(key, value)| {
                ModelAlias::parse(value)
                    .map(|alias| (key.clone(), alias))
                    .map_err(|error| format!("[spawn_settings.assignments].{key}: {error}"))
            })
            .collect::<Result<HashMap<String, ModelAlias>, String>>()?;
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
            let key = naming::agent_name(agent);
            if !assignments.contains_key(key) {
                return Err(format!(
                    "[spawn_settings.assignments].{key}: нет назначения"
                ));
            }
        }
        if !assignments.contains_key("default") {
            return Err("[spawn_settings.assignments].default: нет назначения".to_string());
        }
        Ok(Self::new(aliases, assignments, peak_provider.to_string()))
    }

    /// Провайдер для пик-гейта — из загруженного конфига, без статики.
    pub fn peak_provider(&self) -> &str {
        &self.peak_provider
    }

    /// Ключи карты (агенты + default) — кросс-гвард с конфигом.
    pub fn keys(&self) -> Vec<&str> {
        let mut keys: Vec<&str> = self.assignments.keys().map(String::as_str).collect();
        keys.sort_unstable();
        keys
    }

    /// Модель по ключу: алиас назначения → raw-модель алиаса.
    pub fn get(&self, key: &str) -> Option<&SpawnModel> {
        self.assignments
            .get(key)
            .map(|alias| self.aliases.get(*alias))
    }

    /// Алиас ключа — доступен в рантайме для сдвига уровня (#1689).
    pub fn alias_for_key(&self, key: &str) -> Option<ModelAlias> {
        self.assignments.get(key).copied()
    }

    fn alias_required(&self, key: &str) -> ModelAlias {
        self.alias_for_key(key).unwrap_or_else(|| {
            panic!("[spawn_settings.assignments].{key}: нет назначения (uwuwu#1798)")
        })
    }

    pub fn alias_for_agent(&self, agent: Agent) -> ModelAlias {
        self.alias_required(naming::agent_name(agent))
    }

    pub fn model_for_alias(&self, alias: ModelAlias) -> &SpawnModel {
        self.aliases.get(alias)
    }

    /// Карта алиасов для потребителей вне конвейера (боты, #1767).
    pub fn aliases(&self) -> &ModelAliases {
        &self.aliases
    }

    /// Сдвиг сложности (#1689): алиас ключа сдвигается на уровень до
    /// выбора raw-модели. Приоритет сюда не передаётся — только Complexity.
    pub fn for_key_shifted(&self, key: &str, complexity: Complexity) -> SpawnModel {
        self.model_for_alias(self.alias_required(key).shift(complexity.tier_delta()))
            .clone()
    }

    /// Уровень, на котором реально уходит сессия — для поля `alias` в логах.
    pub fn alias_for_key_shifted(&self, key: &str, complexity: Complexity) -> ModelAlias {
        self.alias_required(key).shift(complexity.tier_delta())
    }

    /// То же для агента конвейера: один вызов для всех стадийных спавнов.
    pub fn for_agent_shifted(&self, agent: Agent, complexity: Complexity) -> SpawnModel {
        self.for_key_shifted(naming::agent_name(agent), complexity)
    }

    /// Модель этапа конвейера: именованный слот берёт модель своего
    /// агента со сдвигом сложности, безымянный — default (#1923).
    pub fn for_stage(&self, slot: Slot, complexity: Complexity) -> SpawnModel {
        Agent::of_slot(slot)
            .map(|agent| self.for_agent_shifted(agent, complexity))
            .unwrap_or_else(|| self.for_default())
    }

    /// Уровень алиаса той же модели этапа — для поля `alias` логов.
    pub fn alias_for_stage(&self, slot: Slot, complexity: Complexity) -> ModelAlias {
        Agent::of_slot(slot)
            .map(|agent| self.alias_for_key_shifted(naming::agent_name(agent), complexity))
            .unwrap_or_else(|| self.alias_for_key_shifted("default", complexity))
    }

    /// Модель агента конвейера (по имени из naming::agent_name).
    pub fn for_agent(&self, agent: Agent) -> SpawnModel {
        self.get(naming::agent_name(agent))
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "[spawn_settings.assignments].{}: нет назначения",
                    naming::agent_name(agent)
                )
            })
    }

    /// Модель bootstrap-сессий подготовки env (ключ "default").
    pub fn for_default(&self) -> SpawnModel {
        self.get("default")
            .cloned()
            .unwrap_or_else(|| panic!("[spawn_settings.assignments].default: нет назначения"))
    }
}

/// Тестовая раскладка назначений: пара с алиасами и провайдером пика —
/// единый фикстур для всех сцен тика (uwuwu#1798).
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn test_assignments() -> HashMap<String, ModelAlias> {
    [
        ("default", ModelAlias::Common),
        ("developer", ModelAlias::Flash),
        ("plan-reviewer", ModelAlias::Smart),
        ("code-quality-reviewer", ModelAlias::Smart),
        ("tester", ModelAlias::Flash),
        ("test-reviewer", ModelAlias::Smart),
        ("analyst", ModelAlias::Common),
        ("analyst-reviewer", ModelAlias::Common),
        ("dreamer", ModelAlias::Smart),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

#[cfg(any(test, feature = "test-support"))]
pub fn models_fixture() -> SpawnModels {
    SpawnModels::new(
        crate::model_aliases::ModelAliases::test_aliases(),
        test_assignments(),
        "zai-coding-plan".to_string(),
    )
}
