//! Тесты коммитнутых носителей конфига (#1831): единый список носителей
//! с корнем — общее знание для load-теста в config.rs и пина величины
//! (ревью круг 2: читатель списка носителей находит его по имени
//! модуля); вынесено из инлайнового `mod tests` config.rs — рост
//! file-complexity тронутого файла — Common.

/// Коммитнутые носители — единый список для тестов загрузки и пинов:
/// шестой носитель добавляется в одном месте.
pub(crate) const COMMITTED_CONFIG_RELS: [&str; 5] = [
    "config.toml",
    "config.example.toml",
    "ops/config.memory.toml",
    "ops/config.memory-multi.toml",
    "ops/config.mock.toml",
];

/// Корень repo-relative путей носителей (каталог server/).
pub(crate) fn committed_configs_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Пин величины по всем коммитнутым носителям (#1831): HTTP-таймауты
/// механизма #1726 обязаны быть в секундной шкале — миллисекундная
/// проводка любого секундного значения даёт ≥ 1000 и краснеет,
/// легитимные секунды проходят. Верхняя граница 999: HTTP-таймаут
/// больше ~17 минут — безумие, а не шкала. Отношение «таймаут <
/// tick poll_sec» пинится на живом носителе (пины потребителей) —
/// у ops-стендов poll_sec ужимлен ради скорости, инвариант там
/// намеренно не держится. Прямое чтение файлов, не снимок runtime_values —
/// покрытие всех носителей, не только живого.
#[test]
fn committed_configs_http_timeouts_are_seconds_scale() {
    // [bots] снесена (#2318): gate_http_timeout_secs живёт в [executor];
    // tg_http_timeout_secs переехал в [notify] (дефолт 35 в коде) —
    // коммитнутые носители [notify] не включают, пинить нечего.
    let keys = [
        ("github", "http_timeout_secs"),
        ("executor", "gate_http_timeout_secs"),
        ("search", "connect_secs"),
        ("search", "query_total_secs"),
        ("search", "batch_total_secs"),
    ];
    for rel in COMMITTED_CONFIG_RELS {
        let path = committed_configs_root().join(rel);
        let src =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let cfg: toml::Value = src.parse().unwrap_or_else(|e| panic!("{rel}: {e}"));
        for (section, key) in keys {
            let secs = cfg
                .get(section)
                .and_then(|t| t.get(key))
                .and_then(|v| v.as_integer())
                .unwrap_or_else(|| panic!("{rel}: нет [{section}] {key}"))
                as u64;
            assert!(
                (1..=999).contains(&secs),
                "{rel}: [{section}] {key} = {secs} вне секундной шкалы 1..=999 (#1831)"
            );
        }
    }
}
