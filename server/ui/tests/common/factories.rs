use uwuwu_ui::api::{
    channel_of_actor, AliasModel, AttachmentRow, CommentRow, ConnectionRow, CronRow, DeviceRow,
    GoalRow, SecretRow, SpawnSettings, TaskCard, TaskRow, DEBUG_DEVICES_NOW_MS,
};

/// Четыре секрета макета (#2507): ключи и описания детерминированы,
/// значений в типе строки нет по построению.
pub fn secret_rows() -> Vec<SecretRow> {
    vec![
        SecretRow {
            key: "SENTRY_AUTH_TOKEN".into(),
            description: Some("Токен Sentry для стенда".into()),
        },
        SecretRow {
            key: "OPENAI_API_KEY".into(),
            description: Some("Ключ OpenAI".into()),
        },
        SecretRow {
            key: "DATABASE_URL".into(),
            description: None,
        },
        SecretRow {
            key: "TELEGRAM_BOT_TOKEN".into(),
            description: Some("Бот уведомлений".into()),
        },
    ]
}

pub fn connection_row(client_id: &str, name: &str, authorized: bool) -> ConnectionRow {
    ConnectionRow {
        client_id: client_id.into(),
        name: name.into(),
        redirect_uris: vec!["https://example.com/callback".into()],
        allowed_scopes: vec!["mcp:tools".into()],
        default_scopes: vec!["mcp:tools".into()],
        grant_types: vec!["authorization_code".into(), "refresh_token".into()],
        authorized,
        paused: false,
        // Относительно «сейчас» (#2531 S8): карточка показывает
        // относительное время эталона — фиксированная дата 2023
        // давала дрейф снимка по дням.
        updated_ms: (uwuwu_ui::api::now_ms() - 240_000) as u64,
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
        close_needs_reason: false,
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

/// Сид расписания: русская подпись — как отдал бы сервер (S8-контракт,
/// Low #2508-ревью): снимок обязан показывать её, не фолбэк-сырьё.
fn cron_schedule_ru(schedule: &str) -> String {
    if let Some(time) = schedule.strip_prefix("daily ") {
        return format!("Каждый день {time}");
    }
    if let Some(mins) = schedule.strip_suffix('m') {
        if mins.chars().all(|c| c.is_ascii_digit()) && !mins.is_empty() {
            return format!("Каждые {mins} мин");
        }
    }
    schedule.to_string()
}

pub fn cron_row(name: &str, title: &str, schedule: &str) -> CronRow {
    CronRow {
        name: name.into(),
        title: title.into(),
        schedule: schedule.into(),
        schedule_ru: cron_schedule_ru(schedule),
        active: true,
        project: "uwuwu".into(),
        agent: Some("developer".into()),
        last_fire_ms: None,
        next_fire_ms: None,
        fails: 0,
        last_fail_ms: None,
        last_fail_reason: None,
        last_miss_ms: None,
        last_miss_reason: None,
        body: String::new(),
    }
}

/// Строка устройства сидов (#2415): возраст — от фиксированного
/// «сейчас» сидов, относительное время детерминировано.
pub fn device_row(id: i64, name: &str, spec: &str, online: bool, age_secs: i64) -> DeviceRow {
    DeviceRow {
        id,
        name: name.into(),
        spec: spec.into(),
        online,
        last_seen_ms: DEBUG_DEVICES_NOW_MS - age_secs * 1000,
        url: String::new(),
        is_default: false,
        enabled: true,
        projects: Vec::new(),
    }
}

/// Три устройства мока Stitch (#2415): детерминированное «виделось»
/// — 12 сек / 1 мин / 2 дня, как в макете `devices`.
pub fn device_rows() -> Vec<DeviceRow> {
    let mut first = device_row(
        1,
        "mac-studio-01",
        "macOS 15.2 · Apple M2 Ultra · 64 GB",
        true,
        12,
    );
    first.url = "https://opencode.uwuwu.net".to_string();
    first.is_default = true;
    first.projects = vec!["uwuwu".to_string()];
    vec![
        first,
        device_row(
            2,
            "linux-runner-eu",
            "Ubuntu 24.04 LTS · AMD EPYC · 32 GB",
            true,
            70,
        ),
        device_row(
            3,
            "dev-thinkpad",
            "Arch Linux · Ryzen 7 7840U · 32 GB",
            false,
            2 * 86_400 + 3_600,
        ),
    ]
}

/// Карты моделей сидов (#2475): продовая раскладка из spawn_settings.
pub fn spawn_settings() -> SpawnSettings {
    let pair = |pairs: &[(&str, &str)]| {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    };
    SpawnSettings {
        aliases: [
            ("flash", "meta/muse-ember-1.1#high"),
            ("common", "meta/muse-ember-1.1#high"),
            ("smart", "meta/muse-ember-1.1#max"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), AliasModel::Plain(v.to_string())))
        .collect(),
        assignments: pair(&[
            ("default", "common"),
            ("developer", "flash"),
            ("plan-reviewer", "smart"),
            ("code-quality-reviewer", "smart"),
            ("tester", "flash"),
            ("test-reviewer", "smart"),
            ("analyst", "common"),
            ("analyst-reviewer", "common"),
            ("dreamer", "flash"),
        ]),
    }
}

/// Длинные значения без пробелов (#2415 приёмка): имя и конфигурация
/// длинными токенами — класс, ловивший наезд на мобильной ширине.
pub fn device_long_rows() -> Vec<DeviceRow> {
    vec![
        device_row(
            1,
            "worker-gpu-very-long-hostname-without-spaces-01.example.internal",
            "Ubuntu-24.04-LTS·AMD-EPYC-9654·128GB-RAM·NVMe-2x3.84TB-RAID10",
            true,
            12,
        ),
        device_row(
            2,
            "backup-node-with-an-extremely-long-name-that-keeps-going-02",
            "Debian-12·QEMU-KVM·8vCPU·64GB-RAM·virtio-scsi-disk-4TB",
            false,
            5 * 86_400,
        ),
    ]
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
