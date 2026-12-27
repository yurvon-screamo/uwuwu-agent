//! Манифест-мост route-coverage пин-теста (#1329): маршруты роутера
//! mock_opencode в роутерной форме (с /api). Файл вне mod-дерева — в
//! пин-тест включается через #[path] (tests/mock_route_coverage.rs),
//! прод-код не участвует.
//!
//! Цепочка правды: вызовы клиента ⊆ MOCK_ROUTES ⊆ роутер мока.
//! Проб-тест ходит по маршруту как есть (base + путь), скан-тест
//! срезает ведущий /api при сравнении.

/// Маршруты роутера мока: (method, path). {id} — единственный плейсхолдер.
pub const MOCK_ROUTES: &[(&str, &str)] = &[
    ("POST", "/api/session"),
    ("GET", "/api/session"),
    ("GET", "/api/session/{id}"),
    ("DELETE", "/api/session/{id}"),
    ("POST", "/api/session/{id}/abort"),
    ("POST", "/api/session/{id}/age"),
    // Контроль-ручка #1857 (незавершённая компакция) — в манифесте на
    // равных с /age: pin-проба гоняет её живьём на каждом прогоне
    ("POST", "/api/session/{id}/compaction"),
    // Карточка без сообщения — сдвиг `time.updated` attach-клиентом UI
    // (#2961), в манифесте на равных с /age
    ("POST", "/api/session/{id}/touch"),
    // Терминальный хвост #2793 (idle failed + error / assistant aborted):
    // стендовая ручка мёртвого хода, тоже в манифесте на равных
    ("POST", "/api/session/{id}/turn-outcome"),
    ("POST", "/api/session/{id}/interrupt"),
    ("POST", "/api/session/{id}/prompt"),
    ("POST", "/api/session/{id}/command"),
    ("POST", "/api/session/{id}/shell"),
    ("POST", "/api/session/{id}/agent"),
    ("POST", "/api/session/{id}/model"),
    ("GET", "/api/session/{id}/message"),
    ("POST", "/api/session/{id}/compact"),
    // Перенос сессии в другой каталог (uwuwu#3258): девелопер пары едет в env батча
    ("POST", "/api/session/{id}/move"),
    ("GET", "/api/experimental/job"),
    ("GET", "/api/model"),
    // Префлайт спавна (#2519): клиентская проба + контрольная ручка
    // переключения статуса посреди сценария
    ("GET", "/api/mcp"),
    ("POST", "/api/mcp/status"),
    // Актуализация снимка MCP (#2658): клиентский connect-переход +
    // disconnect мока и контрольный список переходов (пин-проба
    // гоняет все три живьём)
    ("POST", "/api/experimental/mcp/{id}/connect"),
    ("POST", "/api/experimental/mcp/{id}/disconnect"),
    ("GET", "/api/mcp/transitions"),
    ("GET", "/api/experimental/session/{id}/export"),
];

/// Канонизация для сравнения: срез query, ведущий /api, {…} → {id}.
pub fn canonical(path: &str) -> String {
    let no_query = path.split('?').next().unwrap_or(path);
    let no_api = no_query.strip_prefix("/api").unwrap_or(no_query);
    normalize_placeholders(no_api)
}

/// Ручная нормализация плейсхолдеров {…} → {id} (regex запрещён).
fn normalize_placeholders(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut chars = path.chars();
    while let Some(c) = chars.next() {
        if c == '{' {
            for closing in chars.by_ref() {
                if closing == '}' {
                    break;
                }
            }
            out.push_str("{id}");
        } else {
            out.push(c);
        }
    }
    out
}
