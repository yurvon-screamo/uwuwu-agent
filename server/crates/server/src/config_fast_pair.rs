//! Секция `[fast_pair]` (uwuwu#3258): подключение проектов к мастер-паре
//! fast-строк и пороги пары. Вынесен из config.rs — канон размеров (uwuwu#2333).

use super::config::Config;
use serde::Deserialize;

/// Секция `[fast_pair]` (uwuwu#3258): проекты, где fast-строки закрывает
/// мастер-пара (один батч — одна ветка, один PR).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FastPairCfg {
    /// Имена проектов (как `[[project]].name`), подключённые к паре.
    pub projects: Vec<String>,
    /// Автокомпакт девелопера пары при занятости контекста ≥ этого числа
    /// токенов (UC-5 владельца: 500k).
    #[serde(default = "default_fast_pair_tokens")]
    pub dev_compact_tokens: u64,
    /// Кулдаун между адмиссиями компакта девелопера (метка до POST).
    #[serde(default = "default_fast_pair_cooldown_ms")]
    pub compact_cooldown_ms: u64,
}

fn default_fast_pair_tokens() -> u64 {
    500_000
}

fn default_fast_pair_cooldown_ms() -> u64 {
    600_000
}

/// Проект поименован в `[fast_pair]` — доска ведётся мастер-парой.
pub(crate) fn applies(cfg: &Config, project: &str) -> bool {
    cfg.fast_pair
        .as_ref()
        .is_some_and(|c| c.projects.iter().any(|p| p.trim() == project))
}

/// Политика пары для тика: порог компакта и кулдаун.
pub(crate) fn policy(cfg: &Config) -> Option<uwuwu_usecase::FastPairPolicy> {
    cfg.fast_pair
        .as_ref()
        .map(|c| uwuwu_usecase::FastPairPolicy {
            dev_compact_tokens: c.dev_compact_tokens,
            compact_cooldown_ms: c.compact_cooldown_ms,
        })
}
