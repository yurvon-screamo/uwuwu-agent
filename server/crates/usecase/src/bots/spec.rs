//! Парс док-спеки бота: fm-шапка (fm_lite, паритет кронов) → BotSpec.
//! Обязательные поля: model (алиас flash/common/smart или legacy
//! `provider/id[#variant]`), token_env, workspace. Алиас резолвится в
//! raw-модель через карту `[executor.model_aliases]`; неизвестный алиас —
//! громкая ошибка парса (молчаливый пропуск прячет опечатку владельца).

use crate::fm_lite;
use crate::model_aliases::{ModelAlias, ModelAliases};
use uwuwu_domain::{BotModel, BotSpec};

/// None/error-строки fm считаются незаданными.
fn field<'a>(fm: &'a std::collections::BTreeMap<String, String>, key: &str) -> Option<&'a str> {
    fm.get(key)
        .map(String::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

/// Парс док-спеки с канон-картой алиасов: точка входа для вызывающих без
/// серверного конфига. Прод-супервизор использует
/// [`parse_bot_doc_with_aliases`] — карту из `[executor.model_aliases]`.
pub fn parse_bot_doc(slug: &str, md: &str) -> Result<BotSpec, String> {
    parse_bot_doc_with_aliases(slug, md, &ModelAliases::canonical())
}

/// Парс док-спеки; Err — человекочитаемая причина (супервизор логирует
/// warn раз на тик — bot.spec_invalid). Алиас `model` резолвится через
/// переданную карту; legacy raw-id разбирается как раньше.
pub fn parse_bot_doc_with_aliases(
    slug: &str,
    md: &str,
    aliases: &ModelAliases,
) -> Result<BotSpec, String> {
    let fm = fm_lite::parse(md);
    let model_raw = field(&fm, "model").ok_or("нет fm model")?;
    let model = parse_model(model_raw, aliases)?;
    let token_env = field(&fm, "token_env")
        .ok_or("нет fm token_env")?
        .to_string();
    let workspace = field(&fm, "workspace")
        .ok_or("нет fm workspace")?
        .to_string();
    let name = slug.rsplit('/').next().unwrap_or(slug);
    Ok(BotSpec {
        slug: slug.to_string(),
        title: field(&fm, "title").unwrap_or(name).to_string(),
        enabled: field(&fm, "enabled")
            .map(|v| !v.eq_ignore_ascii_case("false"))
            .unwrap_or(true),
        model,
        token_env,
        owner: field(&fm, "owner").map(|v| v.trim_start_matches('@').to_string()),
        workspace,
        greeting: field(&fm, "greeting").map(String::from),
        agent: field(&fm, "agent").map(String::from),
        manual: fm_lite::strip(md).to_string(),
        // Уроки — соседний док, не fm этого дока: None = «не обогащено»
        // (супервизор дочитывает `bot/<имя>/Уроки` после парса; #1424).
        lessons: None,
    })
}

/// Алиас → raw-модель карты, legacy `provider/id[#variant]` → разбор как
/// раньше. Всё, что не алиас и не raw-id, — громкая ошибка с именем значения.
fn parse_model(raw: &str, aliases: &ModelAliases) -> Result<BotModel, String> {
    match ModelAlias::parse(raw) {
        Ok(alias) => {
            let spawn = aliases.get(alias);
            Ok(BotModel {
                provider: spawn.model.provider().to_string(),
                id: spawn.model.id().to_string(),
                variant: spawn.variant.clone(),
            })
        }
        Err(_) if raw.contains('/') => parse_raw_model(raw),
        Err(_) => Err(format!(
            "model: неизвестный алиас '{raw}' (flash/common/smart) или raw provider/id"
        )),
    }
}

fn parse_raw_model(raw: &str) -> Result<BotModel, String> {
    let (prov_id, variant) = raw
        .split_once('#')
        .map_or((raw, None), |(p, v)| (p, Some(v.trim().to_string())));
    let (provider, id) = prov_id
        .split_once('/')
        .ok_or("model не в форме provider/id")?;
    if provider.trim().is_empty() || id.trim().is_empty() {
        return Err("model: пустой provider или id".into());
    }
    Ok(BotModel {
        provider: provider.trim().to_string(),
        id: id.trim().to_string(),
        variant: variant.filter(|v| !v.is_empty()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "---\ntitle: Помощник\nmodel: opencode-go/hy4-flash-free#low\n\
token_env: UWUWU_BOT_TOKEN_HELPER\nowner: @operator\nworkspace: /home/operator/uwuwu-agent\n\
greeting: Привет!\nenabled: false\n---\n\n## Методичка\nсоздавай Draft";

    #[test]
    fn parses_full_doc() {
        let s = parse_bot_doc("bot/помощник", DOC).unwrap();
        assert_eq!(s.title, "Помощник");
        assert_eq!(s.model.provider, "opencode-go");
        assert_eq!(s.model.id, "hy4-flash-free");
        assert_eq!(s.model.variant.as_deref(), Some("low"));
        assert_eq!(s.token_env, "UWUWU_BOT_TOKEN_HELPER");
        assert_eq!(s.owner.as_deref(), Some("operator"), "@ срезается");
        assert_eq!(s.workspace, "/home/operator/uwuwu-agent");
        assert_eq!(s.greeting.as_deref(), Some("Привет!"));
        assert!(!s.enabled);
        assert!(s.manual.starts_with("## Методичка"));
    }

    #[test]
    fn defaults_and_variantless_model() {
        let md = "---\nmodel: p/id\ntoken_env: TOK\nworkspace: /w\n---\nтело";
        let s = parse_bot_doc("bot/имя", md).unwrap();
        assert_eq!(s.title, "имя", "дефолт тайтла — имя дока");
        assert!(s.enabled, "дефолт enabled");
        assert_eq!(s.model.variant, None);
        assert_eq!(s.owner, None);
        assert_eq!(s.manual, "тело");
    }

    #[test]
    fn enabled_false_is_case_insensitive() {
        // yaml-конвенция False/FALSE — тоже погашено
        for v in ["false", "False", "FALSE"] {
            let md = format!("---\nmodel: p/id\ntoken_env: TOK\nworkspace: /w\nenabled: {v}\n---");
            let s = parse_bot_doc("s", &md).unwrap();
            assert!(!s.enabled, "enabled: {v} должно гасить бота");
        }
    }

    fn custom_aliases() -> ModelAliases {
        ModelAliases::new(
            uwuwu_domain::SpawnModel::parse("flash-prov/flash-id#low").unwrap(),
            uwuwu_domain::SpawnModel::parse("common-prov/common-id").unwrap(),
            uwuwu_domain::SpawnModel::parse("smart-prov/smart-id#high").unwrap(),
        )
    }

    fn alias_doc(alias: &str) -> String {
        format!("---\nmodel: {alias}\ntoken_env: TOK\nworkspace: /w\n---\nтело")
    }

    #[test]
    fn alias_resolves_to_configured_raw_model() {
        let spec = parse_bot_doc_with_aliases("s", &alias_doc("smart"), &custom_aliases()).unwrap();
        assert_eq!(spec.model.provider, "smart-prov");
        assert_eq!(spec.model.id, "smart-id");
        assert_eq!(spec.model.variant.as_deref(), Some("high"));
    }

    #[test]
    fn alias_without_variant_has_no_variant() {
        let spec =
            parse_bot_doc_with_aliases("s", &alias_doc("common"), &custom_aliases()).unwrap();
        assert_eq!(spec.model.provider, "common-prov");
        assert_eq!(spec.model.variant, None);
    }

    #[test]
    fn unknown_alias_fails_loudly_with_name() {
        let error = parse_bot_doc_with_aliases("s", &alias_doc("ultrasmart"), &custom_aliases())
            .unwrap_err();
        assert!(error.contains("ultrasmart"), "{error}");
    }

    /// Алиас из `[executor.model_aliases]` (как его строит main) доезжает
    /// до BotModel: канон-карта в тесте не должна маскировать конфиг.
    #[test]
    fn config_map_drives_alias_resolution() {
        let raw: std::collections::HashMap<String, String> = [
            ("flash".into(), "flash-prov/flash-id#low".into()),
            ("common".into(), "common-prov/common-id".into()),
            ("smart".into(), "smart-prov/smart-id#high".into()),
        ]
        .into_iter()
        .collect();
        let aliases = ModelAliases::from_map(&raw).expect("карта конфига");
        let spec = parse_bot_doc_with_aliases("s", &alias_doc("smart"), &aliases).unwrap();
        assert_eq!(spec.model.provider, "smart-prov");
        assert_eq!(spec.model.id, "smart-id");
        assert_eq!(spec.model.variant.as_deref(), Some("high"));
    }

    /// Legacy fm: raw-id не должен резолвиться через карту алиасов.
    #[test]
    fn legacy_raw_model_ignores_alias_map() {
        let md = "---\nmodel: legacy-prov/legacy-id#low\ntoken_env: TOK\nworkspace: /w\n---\nтело";
        let spec = parse_bot_doc_with_aliases("s", md, &custom_aliases()).unwrap();
        assert_eq!(spec.model.provider, "legacy-prov");
        assert_eq!(spec.model.id, "legacy-id");
        assert_eq!(spec.model.variant.as_deref(), Some("low"));
    }

    /// Обёртка без конфига тоже обязана вернуть raw-модель, а не алиас.
    #[test]
    fn legacy_entry_point_resolves_canonical_alias() {
        let spec = parse_bot_doc("s", &alias_doc("smart")).unwrap();
        assert_eq!(spec.model.provider, "zai-coding-plan");
        assert_eq!(spec.model.id, "glm-5.4");
        assert_eq!(spec.model.variant.as_deref(), Some("high"));
    }

    /// Опечатка в регистре алиаса — не тихая подмена моделью по умолчанию.
    #[test]
    fn alias_case_typo_fails_loudly_with_name() {
        let error =
            parse_bot_doc_with_aliases("s", &alias_doc("Smart"), &custom_aliases()).unwrap_err();
        assert!(error.contains("Smart"), "{error}");
    }

    #[test]
    fn missing_or_broken_fields_fail_loudly() {
        assert!(parse_bot_doc("s", "без fm").is_err());
        assert!(
            parse_bot_doc("s", "---\ntitle: t\n---\nтело").is_err(),
            "нет model"
        );
        assert!(
            parse_bot_doc("s", "---\nmodel: без-слэша\nworkspace: /w\n---\n").is_err(),
            "model без provider/id"
        );
        assert!(
            parse_bot_doc("s", "---\nmodel: p/id\n---\n").is_err(),
            "нет workspace"
        );
    }

    /// #1664: LF-шапка и CRLF-тело доходят до парсера; ведущие пустые
    /// строки снимаются, переносы методички остаются.
    #[test]
    fn mixed_doc_manual_has_no_leading_blank_lines() {
        let md =
            "---\nmodel: p/id\ntoken_env: TOK\nworkspace: /w\n---\r\n\r\n## Методичка\r\nтекст";
        let spec = parse_bot_doc("bot/смешанный", md).unwrap();
        assert_eq!(spec.manual, "## Методичка\r\nтекст");
    }

    /// #1664: чистый CRLF-док доходит до `parse`, но LF-строгий парсер
    /// возвращает пустую карту — потребитель отказывает; до `strip` док
    /// не доходит.
    #[test]
    fn crlf_doc_is_rejected_by_lf_strict_parse() {
        let md = "---\r\nmodel: p/id\r\ntoken_env: TOK\r\nworkspace: /w\r\n---\r\n## Методичка";
        assert!(parse_bot_doc("bot/crlf", md).is_err());
    }
}
