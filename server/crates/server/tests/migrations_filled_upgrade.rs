//! Заполненный апгрейд миграций с DML-бэкфиллом (uwuwu#2381): схема
//! предыдущей версии, строки старой формы, ход до головы тем же
//! refinery-путём, что прод, и пословные ассерты результата. Пустая
//! схема бэкфилл не видит — инстанс #2373 (V6 пала на проде).
//!
//! Шаблон для следующих DML-миграций: `pg_test_at(prev)` -> seed строк
//! старой формы -> `migrate` до головы -> пословные ассерты по полям.
//! Новых каркасов не нужно.

#[allow(dead_code)]
#[path = "../src/db/mod.rs"]
mod db;
#[allow(dead_code)]
mod search;

use search::support::{pg_test_at, PgTest};

/// (number, тело до миграции, statement на голове, result на голове).
/// Имена колонок на голове — statement/result: V7 переименовала
/// postanovka/itog из V6 поверх бэкфилла. Строка 238102 — буквальная
/// регрессия #2373: ожидание выведено из V6__split_body.sql:49-50,67-68
/// до прогона (npos — переводная строка перед следующим заголовком,
/// поэтому в statement входит сама строка `## Дальше` без разделителя).
/// Строка 238107 добавлена тестером: тело ровно `## Итог` — ветка
/// точного совпадения V6 (hpos=0), ожидание пусто/пусто; асимметрия с
/// голым заголовком в конце тела (Q-1 плана) не пинится как норма.
const CASES: [(i64, &str, &str, &str); 7] = [
    (
        238101,
        "## Итог\nИтоговый текст в начале",
        "",
        "Итоговый текст в начале",
    ),
    (
        238102,
        "Постановка задачи\n## Итог\nИтог с escape \\z и \\d+\n## Дальше\nХвост после итога",
        "Постановка задачи## Дальше\nХвост после итога",
        "Итог с escape \\z и \\d+",
    ),
    (
        238103,
        "Текст постановки\n## Итог\nФинальный итог",
        "Текст постановки",
        "Финальный итог",
    ),
    (
        238104,
        "Просто текст без секции",
        "Просто текст без секции",
        "",
    ),
    (238105, "", "", ""),
    (
        238106,
        "Текст до секции\n## Итог (кратко)\nТекст итога",
        "Текст до секции",
        "Текст итога",
    ),
    (238107, "## Итог", "", ""),
];

async fn assert_cases(pg: &PgTest) {
    let client = pg.pool.get().await.expect("client");
    for (number, _body, statement, result) in CASES {
        let row = client
            .query_one(
                "SELECT statement, result FROM tasks WHERE number = $1",
                &[&number],
            )
            .await
            .expect("строка задачи");
        let got: (String, String) = (row.get(0), row.get(1));
        assert_eq!(
            got,
            (statement.to_string(), result.to_string()),
            "строка {number}"
        );
    }
}

#[tokio::test]
async fn filled_upgrade_through_v6_split_body() {
    let Some(pg) = pg_test_at("migrations-filled", 5).await else {
        return;
    };
    {
        let client = pg.pool.get().await.expect("client");
        let version: i32 = client
            .query_one("SELECT max(version) FROM refinery_schema_history", &[])
            .await
            .expect("version")
            .get(0);
        assert_eq!(version, 5, "схема ровно на предыдущей версии");
        let body_cols: i64 = client
            .query_one(
                "SELECT count(*) FROM information_schema.columns \
                 WHERE table_name = 'tasks' AND column_name = 'body'",
                &[],
            )
            .await
            .expect("body column")
            .get(0);
        assert_eq!(body_cols, 1, "колонка body ещё на месте (V6 её дропает)");
        for (number, body, _statement, _result) in CASES {
            client
                .execute(
                    "INSERT INTO tasks (number, project, title, status, body) \
                     VALUES ($1, 'uwuwu', $2, 'Todo', $3)",
                    &[&number, &format!("Заполненный апгрейд {number}"), &body],
                )
                .await
                .expect("seed строки старой формы");
        }
    }
    db::migrations::migrate(&pg.url)
        .await
        .expect("апгрейд до головы на заполненной схеме");
    assert_cases(&pg).await;
    // Повтор пинит идемпотентность прогона refinery (история не даёт
    // переисполнить V6), а не перезапуск тела миграции.
    db::migrations::migrate(&pg.url)
        .await
        .expect("повтор идемпотентен");
    assert_cases(&pg).await;
    pg.cleanup().await;
}
