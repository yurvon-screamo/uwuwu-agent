//! Приложение UI задач (#1531 С7 v1): доска, карточка, цели, расписание.

use crate::api::{
    Api, ConnectionRow, CronRow, DeviceRow, GoalRow, Msg, ProjectRow, SpawnSettings, TaskCard,
    TaskRow,
};
use crate::theme;
use std::sync::mpsc::{Receiver, Sender};

/// Интервал автообновления списков short polling-ом (#2392, слово
/// владельца: 30 секунд; SSE/WS для редких мутаций доски не нужны —
/// REST уже есть, поллинг даёт задержку ≤ интервала без долгоживущих
/// соединений и реконнектов).
pub(crate) const POLL_INTERVAL_SECS: f64 = 30.0;

/// Пора ли очередного опроса: прошло ≥ интервала от прошлого запуска.
fn poll_due(last: f64, now: f64) -> bool {
    now - last >= POLL_INTERVAL_SECS
}

pub const STATUSES: [&str; 15] = [
    "Draft",
    "Analys",
    "Review Analys",
    "Todo",
    "Design",
    "Plan review",
    "In Progress",
    "Result review",
    "Testing",
    "Testing review",
    "Review",
    "Done",
    "Needs attention",
    "Wait",
    "Deleted",
];

pub const GROUPS: [(&str, &[&str]); 7] = [
    // Draft — самостоятельный столбец вне аналитики (#2373, слово владельца).
    ("Черновики", &["Draft"]),
    ("Аналитика", &["Analys", "Review Analys"]),
    ("На паузе", &["Wait"]),
    // «К выполнению» — только Todo; Design и Plan review уже в работе (#2368).
    ("К выполнению", &["Todo"]),
    (
        "В работе",
        &[
            "Design",
            "Plan review",
            "In Progress",
            "Result review",
            "Testing",
            "Testing review",
        ],
    ),
    ("Требует внимания", &["Needs attention"]),
    ("Готово", &["Review", "Done"]),
];

pub fn group_of(status: &str) -> usize {
    GROUPS
        .iter()
        .position(|(_, ss)| ss.contains(&status))
        .unwrap_or(0)
}

#[derive(PartialEq, Clone, Copy)]
pub(crate) enum Tab {
    Board,
    Goals,
    Schedule,
    Docs,
    Secrets,
}

/// Экран приложения (#2416): вход, общий список проектов, workspace
/// проекта с вкладками Tab. Старт — Projects: первый ответ 401
/// уводит на Login, успешный список остаётся на Projects.
#[derive(PartialEq, Clone, Copy)]
pub(crate) enum Screen {
    Login,
    Projects,
    Workspace,
    Devices,
    Connections,
    Experience,
    /// Публичная документация гостя без авторизации (#2446).
    PublicDocs,
}

/// Состояние загрузки общего списка проектов (#2416, C3): ошибка
/// видна текстом с повтором, пустое состояние при Loading не вспыхивает.
#[derive(PartialEq)]
pub(crate) enum ProjectsLoad {
    Loading,
    Loaded,
    Failed(String),
}

/// Состояние загрузки списка устройств (#2415): как у проектов —
/// ошибка видна текстом с повтором, пустое состояние при сбое
/// чтения не вспыхивает и не маскирует ошибку под «пусто».
#[derive(PartialEq)]
pub(crate) enum DevicesLoad {
    Loading,
    Loaded,
    Failed(String),
}

/// Состояние загрузки экрана подключений (#2375): образец
/// ProjectsLoad — пустой список при Loading не вспыхивает.
#[derive(PartialEq)]
pub(crate) enum ConnectionsLoad {
    Loading,
    Loaded,
    Failed(String),
}

/// Состояние загрузки вкладки секретов (#2507): образец DevicesLoad,
/// пустой список при Loading не вспыхивает.
#[derive(PartialEq)]
pub(crate) enum SecretsLoad {
    Loading,
    Loaded,
    Failed(String),
}

/// Модалка создания/правки секрета (#2507): имя при правке только
/// чтение; пустое значение при правке — «не менять» (кодировка PUT
/// среза 2); ошибка сервера — внутри окна.
pub(crate) struct SecretModal {
    pub(crate) open: bool,
    pub(crate) editing: bool,
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) value: String,
    /// Явная замена значения при правке (#2595): поле значения видно
    /// и уходит в PUT только при включённом тоггле.
    pub(crate) replace_value: bool,
    pub(crate) show_value: bool,
    pub(crate) error: Option<String>,
}

/// Модалка регистрации подключения (#2375): redirect URI построчно.
pub(crate) struct ConnectionModal {
    pub(crate) open: bool,
    /// Редактирование существующего клиента (#2531 S5): Some(id) —
    /// та же модалка, сохранение уходит PATCH, не POST.
    pub(crate) editing_id: Option<String>,
    pub(crate) name: String,
    pub(crate) redirect_uris: String,
    pub(crate) scopes: String,
    /// Чекбокс «Я скопировал и сохранил секрет клиента» экрана
    /// секрета (S11 #2508): гейтит «Готово».
    pub(crate) secret_ack: bool,
}
/// Режим постановки новой задачи (S6 #2508): один enum вместо
/// пары флагов direct/draft; в payload маппится прежними полями.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum TaskMode {
    Normal,
    Direct,
    Draft,
}

pub(crate) struct NewTaskModal {
    pub(crate) attach_statement: crate::attach::AttachState,
    pub(crate) attach_result: crate::attach::AttachState,
    pub(crate) open: bool,
    pub(crate) title: String,
    pub(crate) statement: String,
    pub(crate) result: String,
    pub(crate) kind: String,
    pub(crate) depth: String,
    pub(crate) priority: String,
    pub(crate) complexity: String,
    pub(crate) automerge: bool,
    pub(crate) mode: TaskMode,
}

pub(crate) struct GoalModal {
    pub(crate) attach: crate::attach::AttachState,
    pub(crate) open: bool,
    pub(crate) id: Option<i64>,
    pub(crate) title: String,
    pub(crate) body: String,
    pub(crate) status: String,
}

/// Модалка подключения/редактирования устройства (#2415):
/// `error` — текст отказа сохранения внутри окна, не `status_line`.
pub(crate) struct DeviceModal {
    pub(crate) open: bool,
    pub(crate) id: Option<i64>,
    pub(crate) name: String,
    pub(crate) spec: String,
    /// Адрес гейтвея исполнителя (#2475); пустой — не исполнитель.
    pub(crate) url: String,
    pub(crate) is_default: bool,
    pub(crate) enabled: bool,
    /// Выбранные проекты устройства (чекбоксы, только правка #2475).
    pub(crate) projects: Vec<String>,
    pub(crate) error: Option<String>,
}

/// Ключи назначений карт моделей в порядке редактора (#2475).
pub(crate) const SPAWN_ASSIGNMENT_KEYS: [&str; 9] = [
    "default",
    "developer",
    "plan-reviewer",
    "code-quality-reviewer",
    "tester",
    "test-reviewer",
    "analyst",
    "analyst-reviewer",
    "dreamer",
];

/// Редактор карт моделей спавна (#2475): алиасы и назначения; ошибка
/// сохранения — внутри окна, как у модалки устройства.
pub(crate) struct SpawnSettingsModal {
    pub(crate) open: bool,
    pub(crate) loaded: bool,
    pub(crate) flash: String,
    pub(crate) common: String,
    pub(crate) smart: String,
    /// (агент, выбранный алиас): порядок ключей фиксирован для снимков.
    pub(crate) assignments: Vec<(String, String)>,
    pub(crate) error: Option<String>,
}

/// Подтверждение жёсткого отключения устройства (#2415): кого
/// отключаем и текст ошибки удаления внутри окна.
pub(crate) struct DeviceDisconnect {
    pub(crate) open: bool,
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) error: Option<String>,
}

pub(crate) struct CronModal {
    pub(crate) attach: crate::attach::AttachState,
    pub(crate) open: bool,
    pub(crate) name: String,
    pub(crate) editing: bool,
    pub(crate) title: String,
    pub(crate) schedule: String,
    pub(crate) project: String,
    pub(crate) agent: String,
    pub(crate) body: String,
}

pub(crate) struct ReasonModal {
    pub(crate) attach: crate::attach::AttachState,
    pub(crate) open: bool,
    pub(crate) action: String,
    pub(crate) number: i64,
    pub(crate) reason: String,
    /// Выбранная стадия возврата в пикере NA-без-prev (#2409): пустая —
    /// ещё не выбрана (action `status:` без цели в самом действии).
    pub(crate) target: String,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum SaveKind {
    NewTask,
    Goal,
    Cron,
    Reason,
    Device,
    DeviceDisconnect,
    SpawnSettings,
    Connection,
    ConnectionDelete,
    /// PATCH паузы/имени/scope (#2531 S5): перечитывает список.
    ConnectionPatch,
    Secret,
    SecretDelete,
}

pub struct App {
    pub(crate) api: Api,
    pub(crate) tx_clone: Sender<Msg>,
    pub(crate) rx: Receiver<Msg>,
    pub(crate) projects: Vec<ProjectRow>,
    pub(crate) project: String,
    pub(crate) screen: Screen,
    pub(crate) projects_load: ProjectsLoad,
    pub(crate) projects_in_flight: bool,
    pub(crate) login_password: String,
    pub(crate) login_show_password: bool,
    pub(crate) login_error: Option<String>,
    pub(crate) login_pending: bool,
    pub(crate) project_selector_open: bool,
    pub(crate) tab: Tab,
    pub(crate) board: Vec<TaskRow>,
    pub(crate) card: Option<TaskCard>,
    pub(crate) goals: Vec<GoalRow>,
    pub(crate) crons: Vec<CronRow>,
    pub(crate) devices: Vec<DeviceRow>,
    pub(crate) devices_load: DevicesLoad,
    pub(crate) devices_in_flight: bool,
    /// Детерминированное «сейчас» сидов (#2415): только тестовый контур
    /// (фича `test-support`), в прод-сборке поля нет.
    #[cfg(feature = "test-support")]
    pub(crate) devices_now_ms: Option<i64>,
    pub(crate) device_modal: DeviceModal,
    pub(crate) device_disconnect: DeviceDisconnect,
    pub(crate) spawn_settings_modal: SpawnSettingsModal,
    pub(crate) connections: Vec<ConnectionRow>,
    pub(crate) connections_load: ConnectionsLoad,
    pub(crate) connection_modal: ConnectionModal,
    /// Секрет свежего подключения (#2375): только Msg::Registered
    /// ставит; закрытие модалки, 401 и выход очищают.
    pub(crate) registered_secret: Option<(String, String)>,
    /// Подтверждение удаления подключения по образцу ReasonModal.
    pub(crate) delete_confirm: Option<(String, String)>,
    /// Текст ошибки последней регистрации/удаления в модалке (#2375).
    pub(crate) connection_error: Option<String>,
    pub(crate) comment_text: String,
    pub(crate) comment_attach: crate::attach::AttachState,
    pub(crate) attach_focus: Option<crate::attach::AttachTarget>,
    pub(crate) attach_seq: u64,
    pub(crate) comment_filter: String,
    pub(crate) reply_to: Option<i64>,
    pub(crate) awaiting_comment: bool,
    /// Модалка, ждущая ответа сохранения (#2368): закрывается только
    /// по Done(Ok); Done(Err) оставляет её открытой с вводом целым.
    pub(crate) save_pending: Option<SaveKind>,
    pub(crate) status_line: String,
    /// Текст ошибки, баннер по которому уже закрыт крестиком (S2 #2508).
    pub(crate) error_banner_dismissed: String,
    pub(crate) new_task: NewTaskModal,
    pub(crate) goal_modal: GoalModal,
    pub(crate) cron_modal: CronModal,
    pub(crate) reason_modal: ReasonModal,
    pub(crate) commonmark: egui_commonmark::CommonMarkCache,
    pub(crate) detail_work: bool,
    /// Время прошлого автоопроса (egui-время, сек) (#2392); None — опроса
    /// ещё не было, первый кадр лишь ставит отметку.
    pub(crate) last_poll_at: Option<f64>,
    /// Автоопрос уже в полёте: второй не запускаем, его ошибку не шумим.
    pub(crate) poll_in_flight: bool,
    /// Вики-контексты (#2414): Документация проекта и глобальный Опыт.
    pub(crate) wiki_docs: crate::wiki::WikiState,
    pub(crate) wiki_exp: crate::wiki::WikiState,
    /// Публичная документация гостя (#2446): отдельное состояние,
    /// авторизованной вики не касается.
    pub(crate) public: crate::public::PublicState,
    /// Вкладка секретов (#2507): список без значений, карта показанных
    /// значений (снимок момента reveal, решение 2 плана).
    pub(crate) secrets: Vec<crate::api::SecretRow>,
    pub(crate) secrets_load: SecretsLoad,
    pub(crate) secrets_in_flight: bool,
    pub(crate) revealed: std::collections::HashMap<String, String>,
    /// Reveal-запросы в полёте по ключу (#2507 ревью): двойной клик
    /// «Показать» не плодит второй GET и второе событие в лог.
    pub(crate) revealing: std::collections::HashSet<String>,
    /// Ключи, для которых клик «Копировать» сделан до reveal:
    /// значение копируется в буфер сразу по приходу ответа (#2551-ревью).
    pub(crate) copy_after_reveal: std::collections::HashSet<String>,
    pub(crate) secret_modal: SecretModal,
    /// Подтверждение удаления секрета: ключ + ошибка внутри окна.
    pub(crate) secret_delete: Option<String>,
    pub(crate) secret_delete_error: Option<String>,
}

impl App {
    pub fn new(
        api: Api,
        tx: Sender<Msg>,
        rx: Receiver<Msg>,
        cc: &eframe::CreationContext<'_>,
    ) -> Self {
        theme::apply(&cc.egui_ctx);
        // Картинки markdown по вечным URL (#2374 С4): штатные загрузчики
        // egui (http через ehttp на wasm); paste-слушатель ставится один
        // раз здесь, файлы приходят Msg::AttachFile в egui-цикл.
        egui_extras::install_image_loaders(&cc.egui_ctx);
        #[cfg(target_arch = "wasm32")]
        crate::web_transport::install_paste_listener(tx.clone());
        let mut app = Self {
            api,
            tx_clone: tx,
            rx,
            projects: Vec::new(),
            project: "uwuwu".into(),
            screen: Screen::Projects,
            projects_load: ProjectsLoad::Loading,
            projects_in_flight: false,
            login_password: String::new(),
            login_show_password: false,
            login_error: None,
            login_pending: false,
            project_selector_open: false,
            tab: Tab::Board,
            board: Vec::new(),
            card: None,
            goals: Vec::new(),
            crons: Vec::new(),
            devices: Vec::new(),
            devices_load: DevicesLoad::Loading,
            devices_in_flight: false,
            #[cfg(feature = "test-support")]
            devices_now_ms: None,
            device_modal: DeviceModal {
                open: false,
                id: None,
                name: String::new(),
                spec: String::new(),
                url: String::new(),
                is_default: false,
                enabled: true,
                projects: Vec::new(),
                error: None,
            },
            device_disconnect: DeviceDisconnect {
                open: false,
                id: 0,
                name: String::new(),
                error: None,
            },
            spawn_settings_modal: SpawnSettingsModal {
                open: false,
                loaded: false,
                flash: String::new(),
                common: String::new(),
                smart: String::new(),
                assignments: Vec::new(),
                error: None,
            },
            connections: Vec::new(),
            connections_load: ConnectionsLoad::Loading,
            connection_modal: ConnectionModal {
                open: false,
                editing_id: None,
                name: String::new(),
                redirect_uris: String::new(),
                scopes: String::new(),
                secret_ack: false,
            },
            registered_secret: None,
            delete_confirm: None,
            connection_error: None,
            comment_text: String::new(),
            comment_attach: Default::default(),
            attach_focus: None,
            attach_seq: 0,
            comment_filter: String::new(), // пуст = ещё не выбран; резолвится в первый таб при рендере (#2530)
            reply_to: None,
            awaiting_comment: false,
            save_pending: None,
            status_line: String::new(),
            error_banner_dismissed: String::new(),
            new_task: NewTaskModal {
                attach_statement: Default::default(),
                attach_result: Default::default(),
                open: false,
                title: String::new(),
                statement: String::new(),
                result: String::new(),
                kind: "feature".into(),
                depth: "full".into(),
                priority: "medium".into(),
                complexity: "regular".into(),
                automerge: true,
                mode: TaskMode::Normal,
            },
            goal_modal: GoalModal {
                attach: Default::default(),
                open: false,
                id: None,
                title: String::new(),
                body: String::new(),
                status: "open".into(),
            },
            cron_modal: CronModal {
                attach: Default::default(),
                open: false,
                name: String::new(),
                editing: false,
                title: String::new(),
                schedule: String::new(),
                project: String::new(),
                agent: "developer".into(),
                body: String::new(),
            },
            reason_modal: ReasonModal {
                attach: Default::default(),
                open: false,
                action: String::new(),
                number: 0,
                reason: String::new(),
                target: String::new(),
            },
            commonmark: egui_commonmark::CommonMarkCache::default(),
            detail_work: false,
            last_poll_at: None,
            poll_in_flight: false,
            wiki_docs: crate::wiki::WikiState::default(),
            wiki_exp: crate::wiki::WikiState::default(),
            public: crate::public::PublicState::default(),
            secrets: Vec::new(),
            secrets_load: SecretsLoad::Loading,
            secrets_in_flight: false,
            revealed: std::collections::HashMap::new(),
            revealing: std::collections::HashSet::new(),
            copy_after_reveal: std::collections::HashSet::new(),
            secret_modal: SecretModal {
                open: false,
                editing: false,
                name: String::new(),
                description: String::new(),
                value: String::new(),
                replace_value: false,
                show_value: false,
                error: None,
            },
            secret_delete: None,
            secret_delete_error: None,
        };
        app.refresh_projects();
        app
    }

    pub(crate) fn refresh_projects(&mut self) {
        self.projects_in_flight = true;
        self.api.spawn_projects(self.tx());
    }

    /// Имена проектов списком (потребители поля Vec<ProjectRow>).
    pub(crate) fn project_names(&self) -> Vec<String> {
        self.projects.iter().map(|p| p.name.clone()).collect()
    }

    /// Проект по умолчанию после прихода списка (#2416): uwuwu, если
    /// есть, иначе первый; текущий выбор не трогаем, пока он в списке.
    pub(crate) fn ensure_default_project(&mut self) {
        if self.projects.iter().any(|p| p.name == self.project) {
            return;
        }
        if let Some(uwuwu) = self.projects.iter().find(|p| p.name == "uwuwu") {
            self.project = uwuwu.name.clone();
        } else if let Some(first) = self.projects.first() {
            self.project = first.name.clone();
        }
    }

    /// Открыть доску проекта с общего списка (#2416): workspace,
    /// вкладка Доска, карточка сброшена; доска грузится при открытии.
    pub(crate) fn open_project(&mut self, name: String) {
        self.project = name;
        self.screen = Screen::Workspace;
        self.tab = Tab::Board;
        self.card = None;
        self.project_selector_open = false;
        self.refresh_board();
    }

    /// Кука истекла (#2416, C2): любой экран, кроме Login, уходит на
    /// экран входа; полётные флаги и черновики сброшены, поле пароля
    /// пусто (старый ввод не показываем), ошибка нейтральна.
    pub(crate) fn enter_login_on_401(&mut self) {
        self.screen = Screen::Login;
        self.login_pending = false;
        self.login_error = None;
        self.login_password.clear();
        self.save_pending = None;
        self.poll_in_flight = false;
        self.projects_in_flight = false;
        self.devices_in_flight = false;
        self.awaiting_comment = false;
        self.card = None;
        self.project_selector_open = false;
        self.projects_load = ProjectsLoad::Loading;
        self.devices_load = DevicesLoad::Loading;
        // Модалки устройств на экране входа не живут (#2415): прежний
        // ввод с ошибкой не должен всплыть после повторного входа.
        self.device_modal.open = false;
        self.device_modal.error = None;
        self.device_disconnect.open = false;
        self.device_disconnect.error = None;
        // Секрет подключений на экране входа не живёт (#2375): 401 сбрасывает
        // показ секрета и модалки контура одним местом.
        self.registered_secret = None;
        self.delete_confirm = None;
        self.connection_modal.open = false;
        self.wiki_docs = crate::wiki::WikiState::default();
        self.wiki_exp = crate::wiki::WikiState::default();
        self.connection_error = None;
        self.connections_load = ConnectionsLoad::Loading;
        // Показанные значения секретов на экране входа не живут (#2507).
        self.revealed.clear();
        self.revealing.clear();
        self.secret_modal.open = false;
        self.secret_modal.error = None;
        self.secret_delete = None;
        self.secret_delete_error = None;
        self.secrets_load = SecretsLoad::Loading;
        self.secrets_in_flight = false;
    }
    pub(crate) fn refresh_board(&self) {
        self.api.spawn_board(self.tx(), self.project.clone());
    }
    pub(crate) fn refresh_goals(&self) {
        self.api.spawn_goals(self.tx(), self.project.clone());
    }
    pub(crate) fn refresh_crons(&self) {
        self.api.spawn_crons(self.tx());
    }
    /// Перечитать список секретов без сброса Loaded (опрос и
    /// перечитывание после мутации не моргают списком).
    pub(crate) fn refresh_secrets(&mut self) {
        self.secrets_in_flight = true;
        self.api.spawn_secrets(self.tx(), self.project.clone());
    }
    /// Вход на вкладку секретов (#2507): Loading и чтение списка.
    pub(crate) fn load_secrets(&mut self) {
        self.secrets_load = SecretsLoad::Loading;
        self.refresh_secrets();
    }
    /// Перечитать список устройств без сброса Loaded (опрос и
    /// перечитывание после мутации не моргают списком).
    pub(crate) fn refresh_devices(&mut self) {
        self.devices_in_flight = true;
        self.api.spawn_devices(self.tx());
    }
    /// Вход на экран устройств (#2415): Loading и чтение списка.
    pub(crate) fn open_devices(&mut self) {
        self.screen = Screen::Devices;
        self.devices_load = DevicesLoad::Loading;
        self.refresh_devices();
    }
    /// Пришёл список устройств (#2415): Loaded, полётные флаги сняты.
    pub(crate) fn on_devices_list(&mut self, list: Vec<DeviceRow>) {
        self.devices_in_flight = false;
        self.poll_in_flight = false;
        self.devices = list;
        self.devices_load = DevicesLoad::Loaded;
    }
    /// Пришли карты моделей (#2475): поля редактора заполнены из
    /// spawn_settings; назначения — в фиксированном порядке ключей.
    pub(crate) fn on_spawn_settings_list(&mut self, data: SpawnSettings) {
        let m = &mut self.spawn_settings_modal;
        m.flash = data.aliases.get("flash").cloned().unwrap_or_default();
        m.common = data.aliases.get("common").cloned().unwrap_or_default();
        m.smart = data.aliases.get("smart").cloned().unwrap_or_default();
        m.assignments = SPAWN_ASSIGNMENT_KEYS
            .iter()
            .map(|key| {
                (
                    key.to_string(),
                    data.assignments
                        .get(*key)
                        .cloned()
                        .unwrap_or_else(|| "common".to_string()),
                )
            })
            .collect();
        m.loaded = true;
        m.error = None;
    }
    /// Ошибка чтения списка устройств (#2415): отдельный канал
    /// (как ConnectionsFailed #2375) — не трогает `save_pending`
    /// модалок; 401 уводит на вход, иначе экран Failed с повтором.
    pub(crate) fn on_devices_failed(&mut self, e: String) {
        self.devices_in_flight = false;
        self.poll_in_flight = false;
        if e.starts_with("HTTP 401") && self.screen != Screen::Login {
            self.enter_login_on_401();
        } else {
            self.devices_load = DevicesLoad::Failed(e);
        }
    }
    /// «Сейчас» для относительного времени устройств (#2415):
    /// сид-оверрайд у снапшотов, иначе системное время.
    pub(crate) fn devices_now(&self) -> i64 {
        // #2502/#2520: единый механизм времени UI — api::now_ms()
        // (JS Date на wasm, SystemTime нативно); в тестовом контуре
        // сид-оверрайд сильнее.
        #[cfg(feature = "test-support")]
        {
            if let Some(seeded) = self.devices_now_ms {
                return seeded;
            }
        }
        crate::api::now_ms()
    }
    pub(crate) fn refresh_connections(&self) {
        self.api.spawn_connections(self.tx());
    }
    /// Вход на глобальный экран подключений (#2476): реестр OAuth —
    /// серверный, не проектный; экран живёт в общей шапке рядом с
    /// устройствами (паттерн #2415), а не вкладкой Workspace (#2375).
    pub(crate) fn open_connections(&mut self) {
        self.screen = Screen::Connections;
        self.load_connections();
    }
    /// Первая загрузка экрана (#2375): вход ставит
    /// Loading, чтобы пустой список не вспыхнул до ответа.
    pub(crate) fn load_connections(&mut self) {
        self.connections_load = ConnectionsLoad::Loading;
        self.refresh_connections();
    }
    pub(crate) fn tx(&self) -> Sender<Msg> {
        self.tx_clone.clone()
    }

    /// Открытая модалка или незавершённое сохранение блокируют автоопрос
    /// (#2392): пришедшие данные не должны трогать ввод владельца; после
    /// закрытия следующий же кадр делает пропущенный опрос.
    fn auto_poll_blocked(&self) -> bool {
        [
            self.new_task.open,
            self.goal_modal.open,
            self.cron_modal.open,
            self.reason_modal.open,
            self.device_modal.open,
            self.device_disconnect.open,
            self.connection_modal.open,
            self.delete_confirm.is_some(),
            self.save_pending.is_some(),
            self.awaiting_comment,
            self.login_pending,
            self.wiki_docs.editing.is_some(),
            self.wiki_exp.editing.is_some(),
            self.secret_modal.open,
            self.secret_delete.is_some(),
        ]
        .contains(&true)
    }

    /// Тик short polling (#2392): раз в POLL_INTERVAL_SECS перечитывает
    /// текущий список (доска + открытая карточка, цели или расписание).
    fn tick_poll(&mut self, now: f64) {
        let Some(last) = self.last_poll_at else {
            self.last_poll_at = Some(now);
            return;
        };
        if self.poll_in_flight || self.auto_poll_blocked() || !poll_due(last, now) {
            return;
        }
        self.last_poll_at = Some(now);
        // Экран проектов (#2416): автоопрос перечитывает список
        // (в т.ч. повтор после Failed); Login опрос не делает.
        match self.screen {
            Screen::Login => return,
            Screen::Projects => {
                self.poll_in_flight = true;
                self.refresh_projects();
                return;
            }
            Screen::Devices => {
                self.poll_in_flight = true;
                self.refresh_devices();
                return;
            }
            Screen::Connections => {
                self.poll_in_flight = true;
                self.refresh_connections();
                return;
            }
            // Опыт (#2414): глобальный экран доску не опрашивает.
            Screen::Experience => return,
            // Публичные доки (#2446): гость опросов не делает вовсе.
            Screen::PublicDocs => return,
            Screen::Workspace => {}
        }
        self.poll_in_flight = true;
        match self.tab {
            Tab::Board => {
                self.refresh_board();
                if let Some(card) = &self.card {
                    let n = card.number;
                    self.api.spawn_card(self.tx(), n);
                }
            }
            Tab::Goals => self.refresh_goals(),
            Tab::Schedule => self.refresh_crons(),
            // Вики (#2414): автоопрос не перечитывает дерево — черновик
            // и открытый снимок живут до явного перечитывания/сохранения.
            Tab::Docs => {}
            // Секреты (#2507): опрос перечитывает только ключи и
            // описания; показанные значения в карте не освежаются.
            Tab::Secrets => self.refresh_secrets(),
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            // Контур подключений (#2375) вынесен в connections_view.
            let Some(msg) = self.take_connection_msg(msg) else {
                continue;
            };
            match msg {
                Msg::Projects(list) => self.on_projects_list(list),
                Msg::Login(result) => self.on_login_result(result),
                Msg::LoggedOut => self.on_logged_out(),
                Msg::Board(rows) => {
                    self.board = rows;
                    self.poll_in_flight = false;
                }
                Msg::Card(card) => {
                    self.card = Some(*card);
                    self.status_line.clear();
                    self.poll_in_flight = false;
                }
                Msg::Goals(g) => {
                    self.goals = g;
                    self.poll_in_flight = false;
                }
                Msg::Crons(c) => {
                    self.crons = c;
                    self.poll_in_flight = false;
                }
                Msg::Devices(d) => self.on_devices_list(d),
                Msg::SpawnSettings(data) => self.on_spawn_settings_list(data),
                Msg::SpawnSettingsFailed(e) => {
                    self.spawn_settings_modal.error = Some(e);
                }
                Msg::DevicesFailed(e) => self.on_devices_failed(e),
                Msg::WikiList(ctx, prefix, r) => self.on_wiki_list(ctx, prefix, r),
                Msg::WikiDoc(ctx, prefix, slug, r) => self.on_wiki_doc(ctx, prefix, slug, r),
                Msg::WikiSaved(ctx, prefix, r) => self.on_wiki_saved(ctx, prefix, r),
                Msg::WikiDeleted(ctx, prefix, r) => self.on_wiki_deleted(ctx, prefix, r),
                Msg::PublicList(r) => self.on_public_list(r),
                Msg::PublicDoc(slug, r) => self.on_public_doc(slug, r),
                Msg::Secrets(list) => self.on_secrets_list(list),
                Msg::SecretsFailed(e) => self.on_secrets_failed(e),
                Msg::SecretRevealed {
                    project,
                    key,
                    value,
                } => self.on_secret_revealed(ctx, &project, &key, value),
                // Варианты подключений разобраны take_connection_msg выше.
                Msg::Connections(_) | Msg::ConnectionsFailed(_) | Msg::Registered { .. } => {}
                Msg::AttachFile { name, bytes } => {
                    self.on_attach_file(name, bytes);
                }
                Msg::AttachDone {
                    token,
                    field,
                    name,
                    result,
                } => {
                    self.on_attach_done(token, field, &name, result);
                }
                Msg::Done(Ok(v)) => {
                    // Предупреждения тела (причина/вложения не записаны,
                    // ревью Common-5) видны владельцу поверх «Готово».
                    let warnings: Vec<String> = ["reason_warning", "attachments_warning"]
                        .iter()
                        .filter_map(|k| v.get(*k).and_then(|w| w.as_str()).map(str::to_string))
                        .collect();
                    self.on_done_ok();
                    if !warnings.is_empty() {
                        self.status_line = format!("Внимание: {}", warnings.join("; "));
                    }
                }
                Msg::Done(Err(e)) => {
                    if let Some(e) = self.on_done_error(e) {
                        if self.poll_in_flight {
                            // Ошибка автоопроса (#2392): молча, следующий цикл
                            // пробует снова; статус-строка не шумит.
                            self.poll_in_flight = false;
                        } else {
                            self.status_line = format!("Ошибка: {e}");
                        }
                    }
                }
            }
        }
    }
}

// Подписи опций дословно совпадают с пилюлями theme.rs (#2443 ревью
// C2: доска и селекты раньше говорили разными словами об одном).
pub(crate) const KIND_OPTIONS: [(&str, &str); 8] = [
    ("feature", "Фича"),
    ("bug", "Баг"),
    ("spike", "Спайк"),
    ("docs", "Док"),
    ("other", "Прочее"),
    ("refactoring", "Рефакторинг"),
    ("qa", "Тесты"),
    ("infrastructure", "Инфра"),
];
pub(crate) const PRIORITY_OPTIONS: [(&str, &str); 3] = [
    ("high", "Высокий"),
    ("medium", "Средний"),
    ("low", "Низкий"),
];
pub(crate) const COMPLEXITY_OPTIONS: [(&str, &str); 3] = [
    ("regular", "Обычная"),
    ("high", "Сложная"),
    ("low", "Простая"),
];
pub(crate) const DEPTH_OPTIONS: [(&str, &str); 3] = [
    ("full", "Полный"),
    ("lite", "Упрощённый"),
    ("fast", "Быстрый"),
];

/// Выпадашка enum-поля (#2368/#2370/#2371): в закрытом виде — та же
/// подпись, что в списке. `label_id` — видимая подпись поля рядом:
/// комбобокс получает доступное имя через `labelled_by`; без подписи
/// имя даёт сам id. Явная ширина — у `enum_combo_w` (колонки модалок).
/// Параметры выпадашки: id соли, ширина и доступное имя через подпись.
pub(crate) struct ComboCfg<'a> {
    pub id: &'a str,
    pub width: f32,
    pub label_id: Option<egui::Id>,
}

pub(crate) fn enum_combo_w(
    ui: &mut egui::Ui,
    cfg: ComboCfg,
    value: &mut String,
    opts: &[(&str, &str)],
) {
    let ComboCfg {
        id,
        width,
        label_id,
    } = cfg;
    let selected = opts
        .iter()
        .find(|(v, _)| *v == value.as_str())
        .map(|(_, l)| *l)
        .unwrap_or(value.as_str())
        .to_string();
    // Ширина не больше доступной: колонки модалок уже́ заданной ширины
    // на узком экране не должны вылезать за окно (ревью #2370).
    let width = width.min(ui.available_width());
    let resp = egui::ComboBox::from_id_salt(id)
        .selected_text(selected)
        .width(width)
        .show_ui(ui, |ui| {
            for (v, label) in opts {
                ui.selectable_value(value, (*v).to_string(), *label);
            }
        })
        .response;
    // Тонкий шеврон пейтером вместо залитого треугольника egui
    // во всех модальных селектах (#2551-ревью Common).
    crate::widgets::combo_chevron(ui, resp.rect);
    match label_id {
        Some(id) => {
            resp.labelled_by(id);
        }
        None => {
            resp.accessible_name(id);
        }
    }
}

pub(crate) fn stage_label(slot: &str) -> &str {
    // Подписи стадий — как на пилюлях макета (#2370).
    match slot {
        "design" => "Проработка плана",
        "dev" => "Разработка",
        "plan-review" => "Проверка плана",
        "result-review" => "Проверка кода",
        "test" => "Тестирование",
        "test-review" => "Проверка тестов",
        _ => slot,
    }
}

pub(crate) fn actor_label(kind: &str) -> &str {
    match kind {
        "owner" => "Владелец",
        "developer" => "Разработка",
        "design" => "Дизайн",
        "analyst" => "Аналитика",
        "tester" => "Тестирование",
        "plan-reviewer" => "Ревью плана",
        "code-quality-reviewer" => "Ревью кода",
        "test-reviewer" => "Ревью тестов",
        "system" => "Система",
        "unknown" => "Легаси",
        _ => "Агент",
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll(ui.ctx());
        let now = ui.ctx().input(|i| i.time);
        self.tick_poll(now);
        // Экраны (#2416): Login без top_bar и модалок, Projects со
        // своей шапкой, Workspace — прежний контур доски целиком.
        match self.screen {
            Screen::Login => self.login_view(ui),
            Screen::Projects => {
                self.projects_top_bar(ui, Screen::Projects);
                self.error_banner(ui);
                self.projects_view(ui);
            }
            Screen::Devices => {
                self.projects_top_bar(ui, Screen::Devices);
                self.error_banner(ui);
                self.devices_view(ui);
                self.modals(ui.ctx());
            }
            Screen::Connections => {
                self.projects_top_bar(ui, Screen::Connections);
                self.error_banner(ui);
                self.connections_view(ui);
                self.modals(ui.ctx());
            }
            Screen::Experience => {
                self.projects_top_bar(ui, Screen::Experience);
                self.error_banner(ui);
                self.experience_view(ui);
                // Модалки вики (#2414 ревью High-1): без этого вызова
                // подтверждения Опыта не рендерятся вовсе.
                self.modals(ui.ctx());
            }
            Screen::PublicDocs => self.public_view(ui),
            Screen::Workspace => {
                // Открытая карточка задачи несёт контекстный топбар
                // вместо проектного (S7 #2508, card_top_bar); баннер
                // ошибки — общий для обоих (ошибки действий карточки
                // раньше не показывались вовсе).
                if let Some(card) = self.card.clone() {
                    self.card_top_bar(ui, &card);
                } else {
                    self.top_bar(ui);
                }
                self.error_banner(ui);
                match self.tab {
                    Tab::Board => self.board_view(ui),
                    Tab::Goals => self.goals_view(ui),
                    Tab::Schedule => self.schedule_view(ui),
                    Tab::Docs => self.wiki_docs_view(ui),
                    Tab::Secrets => self.secrets_view(ui),
                }
                self.modals(ui.ctx());
            }
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_cover_canon_statuses() {
        for s in STATUSES {
            if s == "Deleted" {
                continue; // Deleted на доске нет (REST отдаёт без него)
            }
            let g = group_of(s);
            assert!(GROUPS[g].1.contains(&s), "{s}");
        }
        assert_eq!(group_of("Review"), 6);
        assert_eq!(group_of("Needs attention"), 5);
        assert_eq!(group_of("Draft"), 0);
    }

    /// Единый словарь подписей (#2443 ревью C2): селекты и пилюли доски
    /// не должны разойтись словами или регистром снова.
    #[test]
    fn options_match_pill_labels() {
        for (v, label) in KIND_OPTIONS {
            assert_eq!(theme::kind_pill(v).0, label, "kind {v}");
        }
        for (v, label) in PRIORITY_OPTIONS {
            assert_eq!(theme::priority_pill(v).0, label, "priority {v}");
        }
        for (v, label) in COMPLEXITY_OPTIONS {
            assert_eq!(theme::complexity_pill(v).0, label, "complexity {v}");
        }
    }

    #[test]
    fn poll_due_after_interval_only() {
        // #2392: 30 секунд — порог; раньше не опрашиваем, ровно в срок — да.
        assert!(!poll_due(100.0, 100.0));
        assert!(!poll_due(100.0, 129.9));
        assert!(poll_due(100.0, 130.0));
        assert!(poll_due(100.0, 300.0), "пропущенный из-за модалки — сразу");
    }
}
