//! #2399 (tester): легаси-строки карточки без серверного канала
//! выводят канал из роли автора по той же таблице пар, что и
//! бэкфилл миграции V9; без пары — системный, не пользовательский.

use uwuwu_ui::api::{channel_of_actor, CommentRow};

fn row(actor_kind: &str, channel: &str) -> CommentRow {
    CommentRow {
        id: 1,
        actor_kind: actor_kind.to_string(),
        actor_ref: None,
        channel: channel.to_string(),
        body: "текст".to_string(),
        reply_to: None,
        created_ms: 0,
    }
}

#[test]
fn legacy_row_without_channel_follows_actor_pairs() {
    // Arrange + Act + Assert: пары исполнитель+ревьювер одной вкладкой.
    assert_eq!(row("developer", "").channel_name(), "dev");
    assert_eq!(row("code-quality-reviewer", "").channel_name(), "dev");
    assert_eq!(row("analyst", "").channel_name(), "analys");
    // Этап ревью аналитики удалён (#2981): у исторического актёра пары нет.
    assert_eq!(row("analyst-reviewer", "").channel_name(), "system");
    assert_eq!(row("design", "").channel_name(), "design");
    assert_eq!(row("plan-reviewer", "").channel_name(), "design");
    assert_eq!(row("tester", "").channel_name(), "test");
    assert_eq!(row("test-reviewer", "").channel_name(), "test");
    assert_eq!(row("owner", "").channel_name(), "user");
}

#[test]
fn unpaired_actor_falls_back_to_system_not_user() {
    assert_eq!(row("system", "").channel_name(), "system");
    assert_eq!(row("agent", "").channel_name(), "system");
    assert_eq!(row("unknown", "").channel_name(), "system");
    assert_eq!(channel_of_actor("dreamer"), "system");
}

#[test]
fn server_channel_wins_over_actor_fallback() {
    // Серверное значение канала старше вывода по актору: строка
    // разработчика в пользовательском канале не уезжает в dev.
    assert_eq!(row("developer", "user").channel_name(), "user");
}
