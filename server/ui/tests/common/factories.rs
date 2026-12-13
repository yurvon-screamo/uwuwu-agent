use uwuwu_ui::api::{
    channel_of_actor, AttachmentRow, CommentRow, ConnectionRow, CronRow, GoalRow, TaskCard, TaskRow,
};

pub fn connection_row(client_id: &str, name: &str, authorized: bool) -> ConnectionRow {
    ConnectionRow {
        client_id: client_id.into(),
        name: name.into(),
        redirect_uris: vec!["https://example.com/callback".into()],
        allowed_scopes: vec!["mcp:tools".into()],
        default_scopes: vec!["mcp:tools".into()],
        grant_types: vec!["authorization_code".into(), "refresh_token".into()],
        authorized,
        updated_ms: 1_700_000_000_000,
    }
}

pub fn task_row(number: i64, title: &str, status: &str) -> TaskRow {
    TaskRow {
        number,
        title: title.into(),
        status: status.into(),
        stage_slot: None,
        kind: Some("feature".into()),
        priority: "medium".into(),
        complexity: "regular".into(),
        depth: "full".into(),
    }
}

pub fn task_card(number: i64, title: &str) -> TaskCard {
    TaskCard {
        number,
        project: "uwuwu".into(),
        title: title.into(),
        status: "In Progress".into(),
        kind: Some("feature".into()),
        priority: "medium".into(),
        complexity: "regular".into(),
        depth: "full".into(),
        automerge: true,
        direct: false,
        branch: None,
        pr: None,
        prev_status: None,
        statement: String::new(),
        result: String::new(),
        comments: Vec::new(),
        sessions: Vec::new(),
        attachments: Vec::new(),
    }
}

pub fn comment_row(id: i64, actor_kind: &str, body: &str) -> CommentRow {
    CommentRow {
        id,
        actor_kind: actor_kind.into(),
        actor_ref: None,
        channel: channel_of_actor(actor_kind).to_string(),
        body: body.into(),
        reply_to: None,
        created_ms: 1_700_000_000_000,
    }
}

pub fn attachment_row(
    id: &str,
    filename: &str,
    content_type: &str,
    size: i64,
    comment_id: Option<i64>,
) -> AttachmentRow {
    AttachmentRow {
        id: id.into(),
        filename: filename.into(),
        content_type: content_type.into(),
        size: Some(size),
        comment_id,
        created_ms: 1_700_000_000_000,
    }
}

pub fn goal_row(id: i64, title: &str, status: &str) -> GoalRow {
    // Сиды целей с описанием (E2/F2 #2425): снимок списка показывает
    // описание под заголовком, как эталон, а не голую строку.
    let body = match id {
        1 => "Снимки экранов, клик-сценарии и контракт инвентаря на каждый экран UI.",
        2 => "Мобильный стек доски: колонки, карточка и вкладки без обрезок на узкой ширине.",
        _ => "",
    };
    GoalRow {
        id,
        title: title.into(),
        body: body.into(),
        status: status.into(),
    }
}

pub fn cron_row(name: &str, title: &str, schedule: &str) -> CronRow {
    CronRow {
        name: name.into(),
        title: title.into(),
        schedule: schedule.into(),
        project: "uwuwu".into(),
        agent: Some("developer".into()),
        last_fire_ms: None,
        next_fire_ms: None,
        body: String::new(),
    }
}

/// Набор строк доски всех семи групп, включая Draft отдельной колонкой.
pub fn board_rows() -> Vec<TaskRow> {
    vec![
        task_row(2371, "Тестовая экосистема веб-UI", "In Progress"),
        task_row(2368, "Жалобы серии: растяжка и мобильный стек", "Analys"),
        task_row(2373, "Человеческие подписи статусов", "Done"),
        task_row(2400, "Черновая строка владельца", "Draft"),
        task_row(2401, "Задача к выполнению", "Todo"),
        task_row(2402, "Строка на паузе", "Wait"),
        task_row(2403, "Требует слова владельца", "Needs attention"),
    ]
}
