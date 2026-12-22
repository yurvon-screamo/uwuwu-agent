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
        Self::from_config_with_fallbacks(alias_raw, &HashMap::new(), assignment_raw, peak_provider)
    }

    /// Карта с фолбэк-моделями алиасов (#2738): главная + резерв на
    /// каждый алиас, куда основная недоступна (пик/429).
    pub fn from_config_with_fallbacks(
        alias_raw: &HashMap<String, String>,
        fallback_raw: &HashMap<String, String>,
        assignment_raw: &HashMap<String, String>,
        peak_provider: &str,
    ) -> Result<Self, String> {
        let aliases = ModelAliases::from_maps(alias_raw, fallback_raw)?;
        // Единственный список ключей назначений (#2475 ревью Low):
        // лишние и недостающие ловит он же, рассинхрон невозможен.
        let mut allowed: Vec<&str> = [
            Agent::Developer,
            Agent::PlanReviewer,
            Agent::CodeQualityReviewer,
            Agent::Tester,
            Agent::TestReviewer,
            Agent::Analyst,
            Agent::Dreamer,
        ]
        .iter()
        .map(|agent| naming::agent_name(*agent))
        .collect();
        allowed.push("default");
        // Неизвестные ключи (легаси-роли вне ALL, напр. analyst-reviewer
        // после #2981) не роняют старт: warn + игнор — иначе старая строка
        // в PG-назначениях ломает деплой с уменьшенным списком ролей.
        // Недостающие ключи ролей из ALL — по-прежнему ошибка ниже.
        let mut extra: Vec<&str> = assignment_raw
            .keys()
            .map(String::as_str)
            .filter(|k| !allowed.contains(k))
            .collect();
        extra.sort_unstable();
        if !extra.is_empty() {
            tracing::warn!(
                keys = ?extra,
                "spawn_settings.assignments: неизвестные ключи назначений проигнорированы"
            );
        }
        let assignments = assignment_raw
            .iter()
            .filter(|(key, _)| allowed.contains(&key.as_str()))
            .map(|(key, value)| {
                ModelAlias::parse(value)
                    .map(|alias| (key.clone(), alias))
                    .map_err(|error| format!("[spawn_settings.assignments].{key}: {error}"))
            })
            .collect::<Result<HashMap<String, ModelAlias>, String>>()?;
        for key in &allowed {
            if !assignments.contains_key(*key) {
                return Err(format!(
                    "[spawn_settings.assignments].{key}: нет назначения"
                ));
            }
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

    /// Фолбэк-модель этапа (#2738): фолбэк сдвинутого алиаса слота,
    /// только если задан и отличен от основной модели этапа.
    pub fn fallback_for_stage(&self, slot: Slot, complexity: Complexity) -> Option<SpawnModel> {
        let alias = self.alias_for_stage(slot, complexity);
        self.aliases.fallback(alias).cloned()
    }

    /// Фолбэк-модель агента без сдвига (волны, дример).
    pub fn fallback_for_agent(&self, agent: Agent) -> Option<SpawnModel> {
        self.aliases.fallback(self.alias_for_agent(agent)).cloned()
    }

    /// Пик-резолв алиаса (#2738): в пик-окне модель пикового
    /// провайдера заменяется фолбэком алиаса, когда он задан и сам
    /// вне пикового провайдера.
    fn peak_resolve(&self, alias: ModelAlias, in_peak: bool) -> SpawnModel {
        let main = self.aliases.get(alias);
        if in_peak && main.model.provider() == self.peak_provider {
            if let Some(fb) = self.aliases.fallback(alias) {
                if fb.model.provider() != self.peak_provider {
                    return fb.clone();
                }
            }
        }
        main.clone()
    }

    /// Модель этапа с пик-фолбэком: вызывающий уже посчитал
    /// `in_peak` по своему окну (policy.peak.holds).
    pub fn peak_model_for_stage(
        &self,
        slot: Slot,
        complexity: Complexity,
        in_peak: bool,
    ) -> SpawnModel {
        self.peak_resolve(self.alias_for_stage(slot, complexity), in_peak)
    }

    /// Модель агента с пик-фолбэком (волны аналитики, дример).
    pub fn peak_model_for_agent(&self, agent: Agent, in_peak: bool) -> SpawnModel {
        self.peak_resolve(self.alias_for_agent(agent), in_peak)
    }

    /// Есть ли пик-фолбэк для этапа (#2738): основная модель пиковая,
    /// фолбэк задан и вне пикового провайдера. Гейт спавна по этому
    /// решению подменяет модель вместо DeferredPeak.
    pub fn peak_fallback_for_stage(
        &self,
        slot: Slot,
        complexity: Complexity,
        in_peak: bool,
    ) -> Option<SpawnModel> {
        if !in_peak {
            return None;
        }
        let main = self.for_stage(slot, complexity);
        if main.model.provider() != self.peak_provider {
            return None;
        }
        match self.fallback_for_stage(slot, complexity) {
            Some(fb) if fb.model.provider() != self.peak_provider => Some(fb),
            _ => None,
        }
    }

    /// Пик-фолбэк агента без сдвига (#2741): аналог
    /// `peak_fallback_for_stage` для волн и дримера.
    pub fn peak_fallback_for_agent(&self, agent: Agent, in_peak: bool) -> Option<SpawnModel> {
        if !in_peak {
            return None;
        }
        let main = self.for_agent(agent);
        if main.model.provider() != self.peak_provider {
            return None;
        }
        match self.fallback_for_agent(agent) {
            Some(fb) if fb.model.provider() != self.peak_provider => Some(fb),
            _ => None,
        }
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

/// Создание сессии с однократным ретраем на фолбэк-модели при 429
/// основной (#2738): фолбэк алиаса из карты, тот же шлюз/директория.
/// Транспортные и прочие отказы ретрая не получают.
pub async fn create_session_with_fallback(
    gateway: &crate::router::Gateway,
    spec: &crate::ports::SessionSpec,
    fallback: Option<&SpawnModel>,
) -> crate::error::UsecaseResult<String> {
    match gateway.create_session(spec).await {
        Ok(id) => Ok(id),
        Err(e) => {
            let Some(fb) =
                fallback.filter(|fb| fb.model != spec.model || fb.variant != spec.variant)
            else {
                return Err(e);
            };
            if !e.is_rate_limited() {
                return Err(e);
            }
            let mut retry = spec.clone();
            retry.model = fb.model.clone();
            retry.variant = fb.variant.clone();
            tracing::warn!(
                event = "spawn.fallback_rate_limit",
                main = %format!("{}/{}", spec.model.provider(), spec.model.id()),
                fallback = %format!("{}/{}", fb.model.provider(), fb.model.id()),
                error = %e,
                "429 основной модели — создание сессии повторено на фолбэке алиаса"
            );
            gateway.create_session(&retry).await
        }
    }
}
