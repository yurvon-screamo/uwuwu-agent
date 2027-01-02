use serde_json::Value;

use super::session_compact::compact_export;

/// Живой прогон (uwuwu#2977): полный дамп производственной сессии из
/// `UWUWU_COMPACT_LIVE_DUMP` прогоняется через новую проекцию. Агрегаты
/// без содержимого — в отчёт. Файл в репозиторий не коммитится.
#[test]
#[ignore = "нужен полный дамп: UWUWU_COMPACT_LIVE_DUMP=<path>"]
fn live_dump_projection_aggregates() {
    let Ok(path) = std::env::var("UWUWU_COMPACT_LIVE_DUMP") else {
        panic!("UWUWU_COMPACT_LIVE_DUMP не задан")
    };
    let full = std::fs::read_to_string(&path).expect("прочитать дамп");
    let compact = compact_export(&full);
    let full_json: Value = serde_json::from_str(&full).expect("полный дамп — JSON");
    let compact_json: Value = serde_json::from_str(&compact).expect("компакт — JSON");

    let texts = |v: &Value| -> Vec<String> {
        v["messages"]
            .as_array()
            .expect("messages")
            .iter()
            .filter(|m| m["parts"].is_array())
            .flat_map(|m| m["parts"].as_array().expect("parts"))
            .filter(|p| p["type"] == "text" && p.get("files").is_none())
            .map(|p| p["text"].to_string())
            .collect()
    };
    assert_eq!(
        texts(&full_json),
        texts(&compact_json),
        "тексты сообщений дословно"
    );

    let markers: Vec<&str> = compact
        .split("[truncated: showing 2000 of ")
        .skip(1)
        .map(|tail| tail.split(" chars]").next().unwrap_or(""))
        .collect();
    let max_total = markers
        .iter()
        .filter_map(|n| n.parse::<usize>().ok())
        .max()
        .expect("есть маркеры усечения");
    println!(
        "полный {} знаков, компакт {} знаков, сообщений {}, маркеров усечения {}, крупнейший вывод {}, \
         меток omitted {}, base64 в компакте: {}",
        full.chars().count(),
        compact.chars().count(),
        compact_json["messages"].as_array().map(Vec::len).unwrap_or(0),
        markers.len(),
        max_total,
        compact.matches("[omitted in compact:").count(),
        compact.contains("base64,")
    );
    assert!(!compact.contains("base64,"), "тела файлов остались");
}
