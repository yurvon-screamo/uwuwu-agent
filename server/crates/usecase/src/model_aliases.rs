//! Уровни моделей (#1684): алиас flash/common/smart указывает на raw-модель
//! один раз, агенты ссылаются на алиас. Порядок вариантов задаёт лестницу,
//! которой воспользуется сдвиг +1/-1 из #1689; здесь сдвига нет.

use std::collections::HashMap;
use uwuwu_domain::SpawnModel;

/// Уровень модели. Порядок объявления — лестница flash < common < smart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModelAlias {
    Flash,
    Common,
    Smart,
}

impl ModelAlias {
    pub const ALL: [Self; 3] = [Self::Flash, Self::Common, Self::Smart];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Flash => "flash",
            Self::Common => "common",
            Self::Smart => "smart",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "flash" => Ok(Self::Flash),
            "common" => Ok(Self::Common),
            "smart" => Ok(Self::Smart),
            _ => Err(format!(
                "неизвестный алиас модели '{raw}' (flash/common/smart)"
            )),
        }
    }

    /// Сдвиг на `delta` уровней по лестнице ALL с отсечением на границах
    /// (#1689): flash - 1 = flash, smart + 1 = smart. Четвёртого уровня нет.
    pub fn shift(self, delta: i8) -> Self {
        // Исчерпывающий match: новый вариант enum не скомпилируется без
        // явного уровня, паники в пути спавна нет.
        let level = match self {
            Self::Flash => 0i8,
            Self::Common => 1,
            Self::Smart => 2,
        };
        match (level + delta).clamp(0, 2) {
            0 => Self::Flash,
            1 => Self::Common,
            _ => Self::Smart,
        }
    }
}

/// Сырые модели тестовой фикстуры алиасов (#2629): единый источник для
/// `test_aliases()`, fallback-карты memory-режима в бинаре сервера и
/// ожиданий стендов. Безусловные, а не под `test-support`: их потребляет
/// прод-бинырь (`memory_spawn_models` в main.rs), а интеграционные тесты
/// сервера видят usecase через dev-зависимость с `test-support`.
/// Гард `stand_tests.sh` сверяет common-константу с литералом фазы 16
/// `e2e.sh` (shell Rust-константы импортировать не может).
pub const TEST_FIXTURE_FLASH_MODEL: &str = "test/flash-model#high";
/// См. `TEST_FIXTURE_FLASH_MODEL`.
pub const TEST_FIXTURE_COMMON_MODEL: &str = "test/common-model#high";
/// См. `TEST_FIXTURE_FLASH_MODEL`.
pub const TEST_FIXTURE_SMART_MODEL: &str = "test/smart-model#max";

/// Raw-модели трёх алиасов — единственный носитель raw-модели (#1684).
/// Фолбэк-модель алиаса (#2738): когда основная недоступна (пик-окно
/// провайдера, HTTP 429), спавн уходит на неё. Отсутствует — алиас
/// без фолбэка, прежнее поведение.
#[derive(Debug, Clone)]
pub struct ModelAliases {
    flash: SpawnModel,
    common: SpawnModel,
    smart: SpawnModel,
    fallbacks: HashMap<ModelAlias, SpawnModel>,
}

impl ModelAliases {
    pub fn new(flash: SpawnModel, common: SpawnModel, smart: SpawnModel) -> Self {
        Self {
            flash,
            common,
            smart,
            fallbacks: HashMap::new(),
        }
    }

    /// Фолбэк алиаса (#2738), если задан и отличен от основной модели.
    pub fn fallback(&self, alias: ModelAlias) -> Option<&SpawnModel> {
        let fb = self.fallbacks.get(&alias)?;
        (fb != self.get(alias)).then_some(fb)
    }

    /// Тестовый фикстур алиасов (uwuwu#2312): синтетическая тройка,
    /// единственная точка крейта. Провайдер `test` никогда не попадает
    /// под пик `zai-coding-plan`; три модели различны намеренно —
    /// при равных строках перестановка алиасов тестам невидима.
    #[cfg(any(test, feature = "test-support"))]
    pub fn test_aliases() -> Self {
        let raw: HashMap<String, String> = [
            ("flash", TEST_FIXTURE_FLASH_MODEL),
            ("common", TEST_FIXTURE_COMMON_MODEL),
            ("smart", TEST_FIXTURE_SMART_MODEL),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        Self::from_map(&raw).expect("fixture aliases валидны")
    }

    pub fn get(&self, alias: ModelAlias) -> &SpawnModel {
        match alias {
            ModelAlias::Flash => &self.flash,
            ModelAlias::Common => &self.common,
            ModelAlias::Smart => &self.smart,
        }
    }

    /// `[spawn_settings.aliases]` → три алиаса без фолбэков.
    pub fn from_map(raw: &HashMap<String, String>) -> Result<Self, String> {
        Self::from_maps(raw, &HashMap::new())
    }

    /// Основная + фолбэк карты (#2738). Неполный или лишний раздел
    /// отклоняется: тихой подмены одной из моделей быть не должно.
    /// Фолбэк обязан быть известным алиасом; фолбэк, равный основной,
    /// нормализуется в отсутствие (резолв сравнениями не занимается).
    pub fn from_maps(
        raw: &HashMap<String, String>,
        fallbacks_raw: &HashMap<String, String>,
    ) -> Result<Self, String> {
        let mut unknown: Vec<&str> = raw
            .keys()
            .map(String::as_str)
            .filter(|key| ModelAlias::parse(key).is_err())
            .collect();
        unknown.sort_unstable();
        if let Some(key) = unknown.first() {
            return Err(format!(
                "[spawn_settings.aliases]: неизвестный алиас '{key}' (flash/common/smart)"
            ));
        }
        let missing: Vec<&str> = ModelAlias::ALL
            .iter()
            .map(|alias| alias.as_str())
            .filter(|name| !raw.contains_key(*name))
            .collect();
        if !missing.is_empty() {
            return Err(format!(
                "[spawn_settings.aliases]: нет алиаса '{}'",
                missing.join("', '")
            ));
        }
        let value_of = |alias: ModelAlias| -> Result<SpawnModel, String> {
            let value = raw.get(alias.as_str()).ok_or_else(|| {
                format!("[spawn_settings.aliases]: нет алиаса {}", alias.as_str())
            })?;
            SpawnModel::parse(value)
                .map_err(|error| format!("[spawn_settings.aliases].{}: {error}", alias.as_str()))
        };
        let mut aliases = Self::new(
            value_of(ModelAlias::Flash)?,
            value_of(ModelAlias::Common)?,
            value_of(ModelAlias::Smart)?,
        );
        for (key, value) in fallbacks_raw {
            let alias = ModelAlias::parse(key)
                .map_err(|error| format!("[spawn_settings.fallbacks].{key}: {error}"))?;
            let fb = SpawnModel::parse(value)
                .map_err(|error| format!("[spawn_settings.fallbacks].{key}: {error}"))?;
            if fb != *aliases.get(alias) {
                aliases.fallbacks.insert(alias, fb);
            }
        }
        Ok(aliases)
    }
}
