//! Debug-сиды приложения для снимков и тестов (#2433, вынос из app.rs):
//! детерминированное состояние экранов без прод-поведения.

use super::app::{
    App, ConnectionModal, ConnectionsLoad, CronModal, DeviceDisconnect, DeviceModal, DevicesLoad,
    GoalModal, ProjectsLoad, ReasonModal, Screen, SecretsLoad, Tab,
};
use crate::api::{
    ConnectionRow, CronRow, DeviceRow, GoalRow, ProjectRow, SpawnSettings, TaskCard, TaskRow,
};

impl App {
    /// База workspace-сидов (#2416): один проект uwuwu, экран Workspace,
    /// список Loaded — прежние снапшоты досок остаются workspace-экраном.
    pub(crate) fn debug_workspace_seed(&mut self) {
        self.projects = vec![ProjectRow::new("uwuwu")];
        self.screen = Screen::Workspace;
        self.projects_load = ProjectsLoad::Loaded;
        self.project_selector_open = false;
    }

    /// Предзаполнить пароль экрана входа (#2416): password-поле не
    /// отдаёт значение в accesskit, ввод через type_text не пинится.
    pub fn debug_fill_login_password(&mut self, password: &str) {
        self.login_password = password.to_string();
    }

    /// Сид экрана входа (#2416): error пустой строки — без ошибки.
    pub fn debug_open_login(&mut self, error: &str) {
        self.screen = Screen::Login;
        self.login_pending = false;
        self.login_password = String::new();
        self.login_error = if error.is_empty() {
            None
        } else {
            Some(error.to_string())
        };
    }

    /// Сид общего списка проектов (#2416).
    pub fn debug_open_projects(&mut self, rows: Vec<ProjectRow>) {
        self.projects = rows;
        self.screen = Screen::Projects;
        self.projects_load = ProjectsLoad::Loaded;
        self.projects_in_flight = false;
        self.ensure_default_project();
    }

    /// Сид ошибки загрузки списка проектов (#2416, C3).
    pub fn debug_open_projects_error(&mut self, error: &str) {
        self.projects = Vec::new();
        self.screen = Screen::Projects;
        self.projects_load = ProjectsLoad::Failed(error.to_string());
        self.projects_in_flight = false;
    }

    /// Сид открытого попапа переключателя (#2416): детерминированное
    /// состояние вместо клика по ComboBox в kittest.
    pub fn debug_open_project_selector(&mut self) {
        self.screen = Screen::Workspace;
        self.project_selector_open = true;
    }

    /// Тестовый сид доски для снапшотов (kittest).
    pub fn debug_seed_board(&mut self, rows: Vec<TaskRow>) {
        self.board = rows;
        self.debug_workspace_seed();
    }

    /// Сид доски с явным флагом детализации «В работе» (#2371).
    pub fn debug_seed_detail(&mut self, rows: Vec<TaskRow>, detail: bool) {
        self.debug_seed_board(rows);
        self.detail_work = detail;
        self.tab = Tab::Board;
        self.card = None;
    }

    /// Сид открытой карточки задачи (#2371/#2370).
    pub fn debug_seed_card(&mut self, card: TaskCard) {
        self.debug_workspace_seed();
        self.tab = Tab::Board;
        self.card = Some(card);
    }

    /// Сид активной вкладки каналов комментариев (#2605): снапшоты
    /// ленты по каналам без клика харнесса.
    pub fn debug_set_comment_filter(&mut self, channel: &str) {
        self.comment_filter = channel.to_string();
    }

    /// Сид вкладки «Цели» (#2371).
    pub fn debug_seed_goals(&mut self, rows: Vec<GoalRow>) {
        self.debug_workspace_seed();
        self.goals = rows;
        self.tab = Tab::Goals;
        self.card = None;
    }

    /// Сид вкладки «Расписание» (#2371).
    pub fn debug_seed_crons(&mut self, rows: Vec<CronRow>) {
        self.debug_workspace_seed();
        self.crons = rows;
        self.tab = Tab::Schedule;
        self.card = None;
    }

    /// Просрочить автоопрос для тестов (#2392): следующий кадр обязан
    /// опросить текущий список, если не заблокирован.
    pub fn debug_expire_poll(&mut self) {
        self.last_poll_at = Some(-1_000_000.0);
    }

    /// Открыть модалку новой задачи с заданным названием (#2371).
    /// Остальные поля — дефолты создания; пустая строка даёт тест
    /// недоступности кнопки «Создать».
    pub fn debug_open_new_task(&mut self, title: &str) {
        self.debug_workspace_seed();
        self.new_task.open = true;
        self.new_task.title = title.to_string();
    }

    /// Открыть модалку причины с заданным действием и текстом (#2395).
    pub fn debug_open_reason(&mut self, action: &str, number: i64, reason: &str) {
        self.debug_workspace_seed();
        self.reason_modal = ReasonModal {
            attach: Default::default(),
            open: true,
            action: action.into(),
            number,
            reason: reason.into(),
            target: String::new(),
        };
    }

    /// Открыть модалку новой цели пустой (#2391, S4).
    pub fn debug_open_new_goal(&mut self) {
        self.debug_workspace_seed();
        self.goal_modal = GoalModal {
            attach: Default::default(),
            open: true,
            id: None,
            title: String::new(),
            body: String::new(),
            status: "open".into(),
        };
    }

    /// Открыть модалку правки цели по строке (#2391, S4).
    pub fn debug_open_goal(&mut self, row: crate::api::GoalRow) {
        self.debug_workspace_seed();
        self.goal_modal = GoalModal {
            attach: Default::default(),
            open: true,
            id: Some(row.id),
            title: row.title,
            body: row.body,
            status: row.status,
        };
    }

    /// Открыть модалку нового крона пустой (#2391, S4).
    pub fn debug_open_new_cron(&mut self) {
        self.debug_workspace_seed();
        self.cron_modal = CronModal {
            attach: Default::default(),
            open: true,
            name: String::new(),
            editing: false,
            title: String::new(),
            schedule: String::new(),
            project: self.project.clone(),
            agent: "developer".into(),
            body: String::new(),
        };
    }

    /// Открыть модалку правки крона по строке (#2391, S4).
    pub fn debug_open_cron(&mut self, row: crate::api::CronRow) {
        self.debug_workspace_seed();
        self.cron_modal = CronModal {
            attach: Default::default(),
            open: true,
            name: row.name,
            editing: true,
            title: row.title,
            schedule: row.schedule,
            project: row.project,
            agent: row.agent.unwrap_or_else(|| "developer".into()),
            body: row.body,
        };
    }

    /// Задать список проектов для селектора (#2391, S4): сиды по
    /// умолчанию ставят один проект uwuwu, сценарию селектора нужен
    /// второй.
    pub fn debug_seed_projects(&mut self, projects: Vec<ProjectRow>) {
        self.projects = projects;
        self.ensure_default_project();
    }

    /// Сид экрана устройств (#2415): Loaded с заданными строками,
    /// «сейчас» зафиксировано на DEBUG_DEVICES_NOW_MS.
    pub fn debug_seed_devices(&mut self, rows: Vec<DeviceRow>) {
        self.devices = rows;
        self.screen = Screen::Devices;
        self.devices_load = DevicesLoad::Loaded;
        self.devices_in_flight = false;
        self.devices_now_ms = Some(crate::api::DEBUG_DEVICES_NOW_MS);
    }

    /// Сид ошибки чтения списка устройств (#2415, C3-аналог проектов).
    pub fn debug_open_devices_error(&mut self, error: &str) {
        self.devices = Vec::new();
        self.screen = Screen::Devices;
        self.devices_load = DevicesLoad::Failed(error.to_string());
        self.devices_in_flight = false;
        self.devices_now_ms = Some(crate::api::DEBUG_DEVICES_NOW_MS);
    }

    /// Открыть модалку подключения поверх списка (#2415).
    pub fn debug_open_new_device(&mut self) {
        self.device_modal = DeviceModal {
            open: true,
            id: None,
            name: String::new(),
            spec: String::new(),
            url: String::new(),
            is_default: false,
            enabled: true,
            projects: Vec::new(),
            error: None,
        };
    }

    /// Открыть модалку редактирования устройства (#2415).
    pub fn debug_open_device(&mut self, row: DeviceRow) {
        self.device_modal = DeviceModal {
            open: true,
            id: Some(row.id),
            name: row.name.clone(),
            spec: row.spec.clone(),
            url: row.url.clone(),
            is_default: row.is_default,
            enabled: row.enabled,
            projects: row.projects.clone(),
            error: None,
        };
    }

    /// Открыть редактор карт моделей с готовыми данными (#2475 снимок).
    pub fn debug_open_spawn_settings(&mut self, data: SpawnSettings) {
        self.spawn_settings_modal.open = true;
        self.on_spawn_settings_list(data);
    }

    /// Открыть подтверждение отключения устройства (#2415).
    pub fn debug_open_device_disconnect(&mut self, row: DeviceRow) {
        self.device_disconnect = DeviceDisconnect {
            open: true,
            id: row.id,
            name: row.name,
            error: None,
        };
    }

    /// Сид экрана «Подключения» (#2375, глобальный с #2476).
    pub fn debug_seed_connections(&mut self, rows: Vec<ConnectionRow>) {
        self.debug_workspace_seed();
        self.connections = rows;
        self.connections_load = ConnectionsLoad::Loaded;
        self.screen = Screen::Connections;
        self.card = None;
    }

    /// Сид ошибки загрузки подключений (#2375).
    pub fn debug_open_connections_error(&mut self, error: &str) {
        self.debug_workspace_seed();
        self.connections = Vec::new();
        self.connections_load = ConnectionsLoad::Failed(error.to_string());
        self.screen = Screen::Connections;
        self.card = None;
    }

    /// Сид открытой модалки регистрации подключения (#2375).
    pub fn debug_open_connection_register(&mut self) {
        self.debug_workspace_seed();
        self.connections_load = ConnectionsLoad::Loaded;
        self.screen = Screen::Connections;
        self.card = None;
        self.connection_modal = ConnectionModal {
            open: true,
            editing_id: None,
            name: "Тестовый клиент".into(),
            redirect_uris: "https://example.com/callback".into(),
            scopes: String::new(),
            secret_ack: false,
        };
        self.registered_secret = None;
    }

    /// Сид экрана показанного секрета (#2375).
    pub fn debug_open_connection_registered(&mut self, client_id: &str, secret: &str) {
        self.debug_open_connection_register();
        self.registered_secret = Some((client_id.to_string(), secret.to_string()));
    }

    /// Сид подтверждения удаления подключения (#2375).
    pub fn debug_open_connection_delete(&mut self, client_id: &str, name: &str) {
        self.debug_workspace_seed();
        self.screen = Screen::Connections;
        self.card = None;
        self.delete_confirm = Some((client_id.to_string(), name.to_string()));
    }

    /// Сид гостевого экрана документации (#2446): список гайда и
    /// открытая первая статья, как после прихода DTO списка.
    pub fn debug_open_public_docs(&mut self) {
        self.screen = Screen::PublicDocs;
        let entry = |slug: &str, title: &str, group: &str| crate::public::PublicEntry {
            slug: slug.into(),
            title: title.into(),
            group: group.into(),
        };
        self.public = crate::public::PublicState {
            guide_title: "Работа в uwuwu".into(),
            load: crate::public::PublicLoad::Loaded,
            entries: vec![
                entry("вход-и-доступ/как-войти-в-первый-раз", "Как войти в первый раз", "Вход и доступ"),
                entry("вход-и-доступ/если-пароль-не-подошёл", "Если пароль не подошёл", "Вход и доступ"),
                entry("задачи/как-понять-что-происходит-в-проекте", "Как понять, что происходит в проекте", "Задачи"),
                entry("задачи/как-принять-решение-по-задаче", "Как принять решение по задаче", "Задачи"),
                entry("цели/как-поставить-цель", "Как поставить цель", "Цели"),
            ],
            active: Some("вход-и-доступ/как-войти-в-первый-раз".into()),
            doc: Some(crate::public::PublicDoc {
                slug: "вход-и-доступ/как-войти-в-первый-раз".into(),
                title: "Как войти в первый раз".into(),
                body: "1. Откройте адрес сервера в браузере.\n2. В поле «Пароль» введите пароль владельца.\n3. Нажмите «Войти».\n\nОткроется главный экран интерфейса.\n".into(),
            }),
            doc_loading: false,
            doc_error: None,
            query: String::new(),
            list_in_flight: false,
        };
    }

    /// Сид списка публичного гайда без открытой статьи (#2446):
    /// группы и счётчик видны, панель чтения пуста.
    pub fn debug_open_public_docs_list(&mut self) {
        self.debug_open_public_docs();
        self.public.active = None;
        self.public.doc = None;
    }

    /// Сид чтения статьи публичного гайда с картинкой (#2446):
    /// рамка `framed_image` по переписанному публичному URL ассета.
    pub fn debug_open_public_docs_image(&mut self) {
        self.debug_open_public_docs();
        self.public.active = Some("задачи/как-понять-что-происходит-в-проекте".into());
        self.public.doc = Some(crate::public::PublicDoc {
            slug: "задачи/как-понять-что-происходит-в-проекте".into(),
            title: "Как понять, что происходит в проекте".into(),
            body: "Прочитайте счётчики колонок: пустая колонка означает, что задач на этом этапе нет.\n\n![Доска проекта: по одной задаче в каждой колонке, красная колонка «Требует внимания»](/api/public/docs/assets/board-empty.png)\n\nКрасная колонка «Требует внимания» — первое место, куда смотреть.\n".into(),
        });
    }

    /// Сид пустого результата клиентского фильтра (#2446).
    pub fn debug_open_public_docs_search(&mut self) {
        self.debug_open_public_docs();
        self.public.query = "несуществующийраздел".into();
    }

    /// Сид ошибки загрузки публичного списка (#2446).
    pub fn debug_open_public_docs_error(&mut self) {
        self.screen = Screen::PublicDocs;
        self.public = crate::public::PublicState {
            load: crate::public::PublicLoad::Failed("Сервер недоступен".into()),
            ..crate::public::PublicState::default()
        };
    }

    /// Сид вкладки «Секреты» (#2507): Loaded с заданными строками.
    pub fn debug_seed_secrets(&mut self, rows: Vec<crate::api::SecretRow>) {
        self.debug_workspace_seed();
        self.secrets = rows;
        self.secrets_load = SecretsLoad::Loaded;
        self.secrets_in_flight = false;
        self.tab = Tab::Secrets;
        self.card = None;
    }

    /// Сид ошибки чтения списка секретов (#2507).
    pub fn debug_open_secrets_error(&mut self, error: &str) {
        self.debug_workspace_seed();
        self.secrets = Vec::new();
        self.secrets_load = SecretsLoad::Failed(error.to_string());
        self.secrets_in_flight = false;
        self.tab = Tab::Secrets;
        self.card = None;
    }

    /// Сид загрузки вкладки секретов (#2507): Loading без списка.
    pub fn debug_open_secrets_loading(&mut self) {
        self.debug_workspace_seed();
        self.secrets = Vec::new();
        self.secrets_load = SecretsLoad::Loading;
        self.tab = Tab::Secrets;
        self.card = None;
    }

    /// Сид открытой модалки создания секрета (#2507).
    pub fn debug_open_new_secret(&mut self) {
        self.secret_modal = crate::app::SecretModal {
            open: true,
            editing: false,
            name: String::new(),
            description: String::new(),
            value: String::new(),
            replace_value: false,
            show_value: false,
            error: None,
        };
    }

    /// Сид открытой модалки правки секрета (#2507).
    pub fn debug_open_secret(&mut self, row: crate::api::SecretRow) {
        self.open_edit_secret(&row);
    }

    /// Сид показанного значения секрета (#2507): снимок reveal-карты.
    pub fn debug_reveal_secret(&mut self, key: &str, value: &str) {
        self.revealed.insert(key.to_string(), value.to_string());
    }

    /// Сид подтверждения удаления секрета (#2507).
    pub fn debug_open_secret_delete(&mut self, key: &str) {
        self.secret_delete = Some(key.to_string());
        self.secret_delete_error = None;
    }

    pub fn debug_open_reason_reopen(&mut self, number: i64) {
        // Модалка живёт на workspace-экране (#2416): сид обязан туда
        // поставить, иначе на стартовом экране Projects её не видно.
        self.debug_workspace_seed();
        self.reason_modal = ReasonModal {
            attach: Default::default(),
            open: true,
            action: "reopen".into(),
            number,
            reason: "МCP-сервер перезапущен, токен обновлён.".into(),
            target: String::new(),
        };
    }
}
