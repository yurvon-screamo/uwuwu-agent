use super::factories::{
    attachment_row, board_rows, comment_row, connection_row, cron_row, device_long_rows,
    device_row, device_rows, goal_row, secret_rows, spawn_settings, task_card, task_row,
};
use uwuwu_ui::api::ProjectRow;
use uwuwu_ui::app::App;

/// Сид карточки с ветками авторов комментариев (#2605): владелец,
/// OAuth-снимок, роли пары аналитики, исторический `agent` и tick —
/// по вкладкам каналов.
fn seed_card_authors(app: &mut App, filter: &str) {
    let mut card = task_card(2605, "Комментарии задач: роль автора");
    card.statement = "В комментариях не видно роль автора.".into();
    card.result = "Роль автора видна подписью.".into();
    let mut oauth = comment_row(2, "oauth", "Комментарий внешнего агента (Grok).");
    oauth.channel = "user".into();
    oauth.actor_ref = Some("Grok".into());
    let mut legacy = comment_row(5, "agent", "Исторический комментарий без автора.");
    legacy.channel = "analys".into();
    let mut tick = comment_row(7, "tick", "Системная запись конвейера.");
    tick.channel = "system".into();
    card.comments = vec![
        comment_row(1, "owner", "Вопрос владельца."),
        oauth,
        comment_row(3, "developer", "Отчёт исполнителя."),
        comment_row(4, "analyst", "Разбор строки аналитиком."),
        comment_row(6, "analyst-reviewer", "Вердикт ревью аналитики."),
        legacy,
        tick,
    ];
    app.debug_seed_card(card);
    app.debug_set_comment_filter(filter);
}

/// Сид экрана по имени из инвентаря — общий для снапшотов и захвата
/// (#2391, S2: константа DOC_SCREENS удалена, единственный источник —
/// `inventory.toml`; имя сида — поле `seed` записи).
pub fn seed_for_screen(app: &mut App, screen: &str) {
    match screen {
        "board" => app.debug_seed_board(board_rows()),
        // Объём (#2508 S5/L3): 300 задач по всем статусам канона —
        // рендер доски на презентационном объёме без паники.
        "board-volume" => {
            const STATUSES: [&str; 15] = [
                "Draft", "Analys", "Review Analys", "Todo", "Design", "Plan review",
                "In Progress", "Result review", "Testing", "Testing review", "Review",
                "Done", "Needs attention", "Wait", "Deleted",
            ];
            let rows: Vec<uwuwu_ui::api::TaskRow> = (0..300)
                .map(|i| {
                    task_row(
                        5000 + i as i64,
                        &format!("Объёмная задача презентации номер {}", i + 1),
                        STATUSES[i % STATUSES.len()],
                    )
                })
                .collect();
            app.debug_seed_board(rows)
        }
        "board-mobile" => app.debug_seed_board(vec![
            task_row(
                1606,
                "Будильник фабрики: повторная доставка при умершем ходе + событийное направление (MCP Events)",
                "Analys",
            ),
            task_row(
                1695,
                "Постмержная проба алиасов моделей #1684: свежие сессии и каталог redmi",
                "Todo",
            ),
            task_row(
                2359,
                "env-gc: окружения закрытых строк с untracked-грязью молча копятся до ENOSPC хоста (инстанс #2355) — эскалация DIRTY/FOREIGN-остатков и страж диска",
                "Needs attention",
            ),
        ]),
        "card" => {
            let mut card = task_card(2371, "Тестовая экосистема веб-UI по образцу foilcap");
            card.statement = "Собрать контур UI-тестов: снапшоты, клики, defect-batch.".into();
            card.result = "Контур собран и зелёный в CI.".into();
            card.comments = vec![comment_row(1, "developer", "Первый комментарий в карточке.")];
            app.debug_seed_card(card);
        }
        "card-comments" => {
            // Каналы комментариев (#2399): юзерский отдельно, пара
            // разработчик+ревьюер кода — в одной вкладке «Разработка».
            let mut card = task_card(2399, "Комментарии задачи по каналам");
            card.statement = "Каналы: юзерский отдельно, пары исполнитель+ревьювер.".into();
            card.result = "Контур каналов собран.".into();
            card.comments = vec![
                comment_row(1, "owner", "Вопрос владельца по задаче."),
                comment_row(2, "developer", "Отчёт исполнителя владельцу."),
                comment_row(3, "code-quality-reviewer", "Вердикт ревьюера кода."),
                comment_row(4, "tester", "Отчёт тестировщика."),
            ];
            app.debug_seed_card(card);
        }
        // #2605: подписи авторов по каналам — снимок каждой вкладки
        // ленты (user: владелец+OAuth-снимок; analys: роли пары и
        // исторический пояс; system: tick).
        "card-authors-user" => seed_card_authors(app, "user"),
        "card-authors-analys" => seed_card_authors(app, "analys"),
        "card-authors-system" => seed_card_authors(app, "system"),
        "board-card" => {
            let mut card = task_card(
                2359,
                "env-gc: окружения закрытых строк с untracked-грязью молча копятся до ENOSPC хоста",
            );
            card.status = "Needs attention".into();
            card.kind = Some("infrastructure".into());
            card.priority = "high".into();
            card.branch = Some("work/task-2396-long-branch-name-bez-probelov".into());
            card.pr = Some("https://agent.uwuwu.net/wiki/Experience/cli/Stitch%20MCP%20v2%20%D0%B8%20design-%D1%81%D0%B8%D0%BD%D0%BA%20%D1%8D%D1%82%D0%B0%D0%BB%D0%BE%D0%BD%D0%BE%D0%B2%20(DESIGN_V2,%20%D0%BE%D0%B4%D0%B8%D0%BD%20Chromium)".into());
            card.statement = "## Постановка\n\nПолный текст постановки задачи здесь.".into();
            card.result = "**Где живёт:** wiki-ранбук «Umami Self-Host Runbook (ADR-054 §7)» — https://agent.uwuwu.net/wiki/Projects/origa/%D0%A0%D0%B0%D0%BD%D0%B1%D1%83%D0%BA%D0%B8/Umami%20Self-Host%20Runbook%20(ADR-054%20%C2%A77) ; репозиторного PR нет (docs-only), bare-url конец.\n\nИтог коротко: причина найдена, фикс описан.\n\n<https://example.com/wiki/Experience/cli/Stitch%20MCP%20v2%20и%20design-синк%20%D0%B4%D0%B5%D0%B7%D0%B0%D0%B9%D0%BD%D0%B0-Chromium>\n\n[https://example.com/wiki/Experience/cli/Stitch%20MCP%20v2%20и%20design-синк%20%D0%B4%D0%B5%D0%B7%D0%B0%D0%B9%D0%BD%D0%B0-Chromium](https://example.com/wiki/Experience/cli/Stitch%20MCP%20v2%20и%20design-синк%20%D0%B4%D0%B5%D0%B7%D0%B0%D0%B9%D0%BD%D0%B0-Chromium)".into();
            app.debug_seed_card(card);
        }
        "card-long-key" => {
            // #2449 (red): точный абзац Итога #2441 — пресайненный bare-URL,
            // затем «(ключ blobs/…png);» — длинный токен пути уезжал влево
            // за панель в проде (скрин владельца 2026-12-14).
            let mut card = task_card(
                2441,
                "Атмосферный слой: мягкие светящиеся орбы с блюром как на эталонах Stitch (снятие ограничения А3 из #2425)",
            );
            card.status = "Needs attention".into();
            card.kind = Some("feature".into());
            card.priority = "medium".into();
            card.complexity = "high".into();
            card.branch = Some("work/task-2441".into());
            card.pr = Some("https://github.com/yurvon-screamo/uwuwu-agent/pull/755".into());
            card.result = "Скриншоты результата: доска — https://uwuwu-blobs.t3.storageapi.dev/blobs/uwuwu/2441/6557a286-ca6d-4871-9e3a-7dc0baff2ae3-board-empty-2441.png?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=tid_daaZIUU_tqchJDrzIfUCdZXfcyFTYCDTYBsFwqrJrQuhd__xgl%2F20261213%2Fauto%2Fs3%2Faws4_request&X-Amz-Date=20261213T130628Z&X-Amz-Expires=604800&X-Amz-SignedHeaders=host&X-Amz-Signature=81cf8c28e8dabc396c13106d03581d975f9601a51bd464ff0947390ce5013c9b (ключ blobs/uwuwu/2441/6557a286-ca6d-4871-9e3a-7dc0baff2ae3-board-empty-2441.png); карточка — https://uwuwu-blobs.t3.storageapi.dev/blobs/uwuwu/2441/2eacd2fc-9b69-4a5f-851f-d381bf4f8719-card-desktop-2441.png?X-Amz-Algorithm=AWS4-HMAC-SHA256 конец.".into();
            app.debug_seed_card(card);
        }
        "card-na-picker" => {
            let mut card = task_card(
                2359,
                "env-gc: окружения закрытых строк с untracked-грязью молча копятся до ENOSPC хоста",
            );
            card.status = "Needs attention".into();
            card.prev_status = None;
            // Пикер NA-без-prev — инлайн в экшен-блоке (#2937).
            app.debug_seed_card(card);
        }
        "card-delete-armed" => {
            let mut card = task_card(2371, "Тестовая экосистема веб-UI по образцу foilcap");
            card.statement = "Собрать контур UI-тестов: снапшоты, клики, defect-batch.".into();
            card.result = "Контур собран и зелёный в CI.".into();
            app.debug_seed_card(card);
            app.debug_arm_delete(2371);
        }
        "card-empty-reason" => {
            let mut card = task_card(2371, "Тестовая экосистема веб-UI по образцу foilcap");
            card.status = "Needs attention".into();
            card.prev_status = Some("Testing".into());
            card.statement = "Собрать контур UI-тестов: снапшоты, клики, defect-batch.".into();
            app.debug_seed_card(card);
            app.debug_show_reason_hint(2371);
        }
        "card-reply-hint" => {
            let mut card = task_card(2371, "Тестовая экосистема веб-UI по образцу foilcap");
            card.statement = "Собрать контур UI-тестов: снапшоты, клики, defect-batch.".into();
            card.comments = vec![comment_row(5, "owner", "Комментарий для ответа.")];
            app.debug_seed_card(card);
            app.debug_set_reply_to(5);
        }
        "card-error" => {
            let mut card = task_card(2371, "Тестовая экосистема веб-UI по образцу foilcap");
            card.statement = "Собрать контур UI-тестов: снапшоты, клики, defect-batch.".into();
            app.debug_seed_card(card);
            app.debug_seed_error("Ошибка: сервер недоступен");
        }
        "card-busy" => {
            let mut card = task_card(2371, "Тестовая экосистема веб-UI по образцу foilcap");
            card.statement = "Собрать контур UI-тестов: снапшоты, клики, defect-batch.".into();
            card.result = "Контур собран и зелёный в CI.".into();
            app.debug_seed_card(card);
            app.debug_mark_sending();
        }
        "card-inline-image" => {
            let mut card = task_card(2374, "Картинка в постановке и комментарии");
            card.statement = "Картинка в постановке:\n\n![inline-photo.jpg](file://tests/fixtures/inline-photo.jpg)\n\nТекст после картинки.".into();
            card.comments = vec![comment_row(
                1,
                "owner",
                "Гифка в комментарии:\n\n![inline-anim.gif](file://tests/fixtures/inline-anim.gif)",
            )];
            app.debug_seed_card(card);
        }
        "card-attachments" => {
            // Привязка показом (C2 раунда 2): shot.png — ссылкой в
            // постановке, отчёт — ссылкой в итоге, лог — comment_id.
            let mut card = task_card(2374, "Вложения задачи и картинка в постановке");
            card.statement = "Постановка с вложениями ниже.\n\n![shot.png](/attachments/3f8a1c2e-4b5d-4e6f-8a9b-0c1d2e3f4a5b)".into();
            card.result = "Итог с вложенным отчётом ниже.\n\n[отчёт](/attachments/9c8b7a6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d)".into();
            card.attachments = vec![
                attachment_row(
                    "3f8a1c2e-4b5d-4e6f-8a9b-0c1d2e3f4a5b",
                    "shot.png",
                    "image/png",
                    12_288,
                    None,
                ),
                attachment_row(
                    "9c8b7a6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d",
                    "очень-длинное-имя-итогового-отчёта-по-задаче-2374-финальная-версия.pdf",
                    "application/pdf",
                    1_572_864,
                    None,
                ),
                attachment_row(
                    "7d6c5b4a-3e2f-4a1b-9c8d-7e6f5a4b3c2d",
                    "worker.log",
                    "text/plain",
                    12_288,
                    Some(1),
                ),
            ];
            card.comments = vec![comment_row(1, "owner", "Отчёт приложен ниже.")];
            app.debug_seed_card(card);
        }
        "board-narrow-long-titles" => app.debug_seed_board(vec![
            task_row(
                2359,
                "env-gc: окружения закрытых строк с untracked-грязью молча копятся до ENOSPC хоста (инстанс #2355) — эскалация DIRTY/FOREIGN-остатков и страж диска",
                "Needs attention",
            ),
            task_row(
                2265,
                "RU-интерфейс смешивает термины и единицы: «ON»/«KUN» рядом с «[онъёми]/[кунъёми], «10 МВ» рядом с «150 МБ», переводы в примерах счётных выведены одной строкой через дефисы (uwuwu#2247)",
                "In Progress",
            ),
        ]),
        "board-card-wide" => {
            let mut card = task_card(
                2359,
                "env-gc: окружения закрытых строк с untracked-грязью молча копятся до ENOSPC хоста",
            );
            card.status = "Needs attention".into();
            card.kind = Some("infrastructure".into());
            card.priority = "high".into();
            card.statement = "## Постановка\n\nПолный текст постановки задачи здесь.".into();
            card.result = "Итог коротко: причина найдена, фикс описан.".into();
            app.debug_seed_card(card);
        }
        "new-task" => app.debug_open_new_task("Название новой задачи"),
        "goal-new" => app.debug_open_new_goal(),
        "cron-new" => app.debug_open_new_cron(),
        "goals" => app.debug_seed_goals(vec![
            goal_row(1, "Довести UI до тестового контура", "open"),
            goal_row(2, "Закрыть серию жалоб на мобильный стек", "closed"),
        ]),
        "schedule" => app.debug_seed_crons(vec![
            cron_row("night-check", "Ночная проверка", "daily 03:00"),
            cron_row("hourly-sync", "Часовой синк", "60m"),
        ]),
        "board-detail" => app.debug_seed_detail(board_rows(), true),
        "board-long-token" => app.debug_seed_board(vec![task_row(
            2399,
            "board/repo_write2w_patch_cells: DIRTY/FOREIGN-остатков-и-мусора",
            "Needs attention",
        )]),
        // Экраны #2416: общий список проектов, вход, попап переключателя.
        "projects" => {
            // Метрики сида — от «сейчас» теста: подписи давности
            // («2 мин назад», «3 ч назад») не дрейфуют между прогонами.
            let now = uwuwu_ui::api::now_ms();
            let mut uwuwu = ProjectRow::new("uwuwu");
            uwuwu.needs_attention_count = 2;
            uwuwu.in_work_count = 4;
            uwuwu.total_count = 17;
            uwuwu.last_activity_ms = Some(now - 90_000);
            let foilcap = ProjectRow {
                name: "foilcap".into(),
                description: "Второй контур фабрики".into(),
                device: Some("redmi".into()),
                needs_attention_count: 0,
                in_work_count: 2,
                total_count: 9,
                last_activity_ms: Some(now - 3 * 3_600_000),
            };
            app.debug_open_projects(vec![uwuwu, foilcap])
        }
        "projects-empty" => app.debug_open_projects(vec![]),
        "projects-error" => {
            app.debug_open_projects_error("HTTP 503: ui unavailable in memory mode")
        }
        // Объём (#2508 S7/L3): карточка с тредом на 200 комментариев.
        "card-volume" => {
            const ACTORS: [&str; 7] = [
                "owner", "developer", "design", "analyst", "tester", "plan-reviewer", "system",
            ];
            let mut card = task_card(9100, "Объёмный тред презентации");
            card.comments = (0..200)
                .map(|i| {
                    comment_row(
                        7000 + i as i64,
                        ACTORS[i % ACTORS.len()],
                        &format!("Комментарий объёма номер {} в треде задачи.", i + 1),
                    )
                })
                .collect();
            app.debug_seed_card(card)
        }
        // Вики (#2414): Документация и Опыт.
        "docs-read" => app.debug_seed_wiki_docs(),
        "docs-edit" => app.debug_open_wiki_edit(),
        "docs-new" => app.debug_open_wiki_new(),
        "docs-empty" => app.debug_open_wiki_empty(),
        "docs-error" => app.debug_open_wiki_error(),
        "experience-read" => app.debug_open_experience(),
        // Публичная документация гостя (#2446).
        "public-list" => app.debug_open_public_docs_list(),
        "public-read" => app.debug_open_public_docs(),
        "public-image" => app.debug_open_public_docs_image(),
        "public-search" => app.debug_open_public_docs_search(),
        "public-error" => app.debug_open_public_docs_error(),
        "experience-edit" => app.debug_open_experience_edit(),
        "experience-new" => app.debug_open_experience_new(),
        "login" => app.debug_open_login(""),
        "login-filled" => {
            app.debug_open_login("");
            app.debug_fill_login_password("секрет");
        }
        "login-error" => app.debug_open_login("Неверный логин или пароль. Осталось 2 попытки."),
        // Экран устройств (#2415): список мока, пусто, ошибка чтения
        // и три состояния диалогов поверх списка.
        "devices" => app.debug_seed_devices(device_rows()),
        "devices-one" => app.debug_seed_devices(vec![device_rows()[0].clone()]),
        "devices-five" => {
            let mut rows = device_rows();
            rows.push(device_row(
                4,
                "gpu-runner-04",
                "Ubuntu 24.04 · NVIDIA L40S · 48 GB",
                true,
                300,
            ));
            rows.push(device_row(
                5,
                "backup-node-05",
                "Debian 12 · 8 vCPU · 32 GB",
                false,
                3 * 86_400,
            ));
            app.debug_seed_devices(rows)
        }
        "devices-long" => app.debug_seed_devices(device_long_rows()),
        "devices-empty" => app.debug_seed_devices(vec![]),
        "devices-error" => {
            app.debug_open_devices_error("HTTP 503: ui unavailable in memory mode")
        }
        "device-new" => {
            app.debug_seed_devices(device_rows());
            app.debug_open_new_device();
        }
        "device-edit" => {
            app.debug_seed_devices(device_rows());
            app.debug_seed_projects(vec![
                ProjectRow::new("uwuwu"),
                ProjectRow::new("foilcap"),
            ]);
            app.debug_open_device(device_rows()[0].clone());
        }
        "device-disconnect" => {
            app.debug_seed_devices(device_rows());
            app.debug_open_device_disconnect(device_rows()[2].clone());
        }
        "spawn-settings" => {
            app.debug_seed_devices(device_rows());
            app.debug_open_spawn_settings(spawn_settings());
        }
        "project-selector" => {
            app.debug_seed_board(board_rows());
            app.debug_seed_projects(vec![ProjectRow::new("uwuwu"), ProjectRow::new("foilcap")]);
            app.debug_open_project_selector();
        }
        "connections" => app.debug_seed_connections(vec![
            connection_row("client-alpha", "Основной клиент", true),
            connection_row("client-beta", "", false),
        ]),
        "connections-empty" => app.debug_seed_connections(vec![]),
        "connections-error" => {
            app.debug_open_connections_error("Контур OAuth на этом сервере недоступен.")
        }
        "connection-register" => app.debug_open_connection_register(),
        "connection-registered" => {
            app.debug_open_connection_registered("client-new", "test-secret-value")
        }
        "connection-delete" => {
            app.debug_seed_connections(vec![connection_row(
                "client-alpha",
                "Основной клиент",
                true,
            )]);
            app.debug_open_connection_delete("client-alpha", "Основной клиент");
        }
        // Вкладка «Секреты» (#2507): список мока, пусто, загрузка,
        // ошибка и диалоги поверх списка.
        "secrets" => app.debug_seed_secrets(secret_rows()),
        "secrets-empty" => app.debug_seed_secrets(vec![]),
        "secrets-loading" => app.debug_open_secrets_loading(),
        "secrets-error" => {
            app.debug_open_secrets_error("HTTP 503: ui unavailable in memory mode")
        }
        "secrets-modal-create" => {
            app.debug_seed_secrets(secret_rows());
            app.debug_open_new_secret();
        }
        "secrets-modal-edit" => {
            app.debug_seed_secrets(secret_rows());
            app.debug_open_secret(secret_rows()[0].clone());
        }
        "secrets-delete" => {
            app.debug_seed_secrets(secret_rows());
            app.debug_open_secret_delete("SENTRY_AUTH_TOKEN");
        }
        "secrets-revealed" => {
            app.debug_seed_secrets(secret_rows());
            app.debug_reveal_secret("SENTRY_AUTH_TOKEN", "sentryvalue2507");
        }
        "secrets-mobile" => app.debug_seed_secrets(secret_rows()),
        "secrets-volume" => app.debug_seed_secrets(
            (0..60)
                .map(|i| uwuwu_ui::api::SecretRow {
                    key: format!("SECRET_{i:03}"),
                    description: Some(format!("Описание секрета номер {}", i + 1)),
                })
                .collect(),
        ),
        other => panic!("неизвестный экран инвентаря: {other}"),
    }
}
