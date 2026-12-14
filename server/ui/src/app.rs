//! Приложение UI задач (#1531 С7 v1): доска, карточка, цели, расписание.

use crate::api::{
    Api, ConnectionRow, CronRow, DeviceRow, GoalRow, Msg, ProjectRow, SpawnSettings, TaskCard,
    TaskRow,
};
use crate::theme;
use egui::RichText;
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

/// Модалка регистрации подключения (#2375): redirect URI построчно.
pub(crate) struct ConnectionModal {
    pub(crate) open: bool,
    pub(crate) name: String,
    pub(crate) redirect_uris: String,
    pub(crate) scopes: String,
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
    pub(crate) direct: bool,
    pub(crate) draft: bool,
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
    /// Детерминированное «сейчас» сидов (#2415): None в проде.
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
                name: String::new(),
                redirect_uris: String::new(),
                scopes: String::new(),
            },
            registered_secret: None,
            delete_confirm: None,
            connection_error: None,
            comment_text: String::new(),
            comment_attach: Default::default(),
            attach_focus: None,
            attach_seq: 0,
            comment_filter: "Все".into(),
            reply_to: None,
            awaiting_comment: false,
            save_pending: None,
            status_line: String::new(),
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
                direct: false,
                draft: false,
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
        self.connection_error = None;
        self.connections_load = ConnectionsLoad::Loading;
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
    /// «Сейчас» для относительного времени устройств (#2415):
    /// сид-оверрайд у снапшотов, иначе системное время.
    pub(crate) fn devices_now(&self) -> i64 {
        self.devices_now_ms.unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or_default()
        })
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
        }
    }

    fn poll(&mut self) {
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
                Msg::DevicesFailed(e) => self.on_devices_failed(e),
                Msg::SpawnSettings(data) => self.on_spawn_settings_list(data),
                Msg::SpawnSettingsFailed(e) => {
                    self.spawn_settings_modal.error = Some(e);
                }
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

/// Текст переключателя проектов макета: ◈ + ИМЯ ПРОЕКТА (mint) + шеврон.
fn project_label(name: &str) -> egui::text::LayoutJob {
    use egui::text::{ByteIndex, LayoutSection};
    let fmt = |color| egui::TextFormat {
        font_id: egui::FontId::monospace(13.0),
        color,
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::default();
    let push = |job: &mut egui::text::LayoutJob, text: &str, color| {
        let start = job.text.len();
        job.text.push_str(text);
        job.sections.push(LayoutSection {
            leading_space: 0.0,
            byte_range: ByteIndex(start)..ByteIndex(start + text.len()),
            format: fmt(color),
        });
    };
    push(&mut job, "◈ ", theme::MINT);
    push(&mut job, &name.to_uppercase(), theme::MINT);
    // Кастомный попап (#2416) рисует шеврон сам — ComboBox больше нет.
    push(&mut job, " ▾", theme::TEXT_DIM);
    job
}

impl App {
    fn project_combo(&mut self, ui: &mut egui::Ui) {
        let current = self.project.clone();
        // Видимая подпись «Проект» убрана по слову владельца (#2368) —
        // доступное имя отдаём только дереву доступности (#2371).
        // Компактный бокс переключателя макета: тёмная заливка, волосная
        // рамка, поля кнопки меньше дефолтных (scoped-стиль, #2370).
        ui.scope(|ui| {
            let style = ui.style_mut();
            style.visuals.widgets.inactive.bg_fill = theme::alpha(theme::FIELD_BG, 235);
            style.visuals.widgets.inactive.weak_bg_fill = theme::alpha(theme::FIELD_BG, 235);
            style.visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, theme::BORDER);
            style.visuals.widgets.hovered.bg_fill = theme::alpha(theme::SURFACE_HIGHEST, 180);
            style.visuals.widgets.hovered.weak_bg_fill = theme::alpha(theme::SURFACE_HIGHEST, 180);
            style.visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, theme::MINT);
            style.spacing.button_padding = egui::vec2(10.0, 5.0);
            // Кастомный попап вместо ComboBox (#2416): ComboBox не
            // открывается в egui_kittest — снятие project-selector-popup
            // требует детерминированного Area-попапа под кнопкой.
            let btn = egui::Button::new(project_label(&current)).min_size(egui::vec2(150.0, 0.0));
            let resp = ui.add(btn);
            resp.clone().accessible_name("Проект");
            if resp.clicked() {
                let was = self.project_selector_open;
                self.project_selector_open = !was;
            }
            if self.project_selector_open {
                self.project_selector_popup(ui, &resp);
            }
        });
    }

    /// Попап переключателя проектов (#2416): Area под кнопкой,
    /// ◈ + имя у пунктов, галочка у текущего; клик выбирает и
    /// закрывает, клик вне попапа (и не по кнопке) закрывает.
    fn project_selector_popup(&mut self, ui: &mut egui::Ui, button: &egui::Response) {
        let current = self.project.clone();
        let pos = egui::pos2(button.rect.left(), button.rect.bottom() + 4.0);
        let mut chosen: Option<String> = None;
        let popup = egui::Area::new(egui::Id::unique("project_selector_popup"))
            .fixed_pos(pos)
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(theme::SURFACE_HIGH)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .inner_margin(egui::Margin::same(6))
                    .corner_radius(egui::CornerRadius::same(6))
                    .show(ui, |ui| {
                        ui.set_width(220.0);
                        ui.vertical(|ui| {
                            chosen = popup_items(ui, &self.project_names(), &current);
                        });
                    })
                    .response
                    .rect
            });
        if let Some(p) = chosen {
            self.project = p;
            self.card = None;
            self.project_selector_open = false;
            self.refresh_board();
            self.refresh_goals();
            return;
        }
        // Клик вне попапа и кнопки закрывает (#2416).
        let clicked_outside = ui.ctx().input(|i| {
            i.pointer.any_click()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|pos| !popup.inner.contains(pos) && !button.rect.contains(pos))
        });
        if clicked_outside {
            self.project_selector_open = false;
        }
    }

    fn tabs_row(&mut self, ui: &mut egui::Ui) {
        for (tab, name) in [
            (Tab::Board, "Доска"),
            (Tab::Goals, "Цели"),
            (Tab::Schedule, "Расписание"),
        ] {
            let active = self.tab == tab;
            let text =
                RichText::new(name).color(if active { theme::TEXT } else { theme::TEXT_DIM });
            let btn = egui::Button::new(text)
                .fill(if active {
                    theme::SURFACE_HIGHEST
                } else {
                    egui::Color32::TRANSPARENT
                })
                .stroke(egui::Stroke::NONE)
                .corner_radius(egui::CornerRadius::ZERO);
            if ui.add(btn).clicked() {
                self.tab = tab;
                match tab {
                    Tab::Board => self.refresh_board(),
                    Tab::Goals => self.refresh_goals(),
                    Tab::Schedule => self.refresh_crons(),
                }
            }
        }
    }

    /// Кнопка возврата на общий список проектов (#2416).
    fn projects_button(&mut self, ui: &mut egui::Ui) {
        let btn = egui::Button::new(RichText::new("Проекты").color(theme::TEXT_DIM))
            .fill(egui::Color32::TRANSPARENT)
            .stroke(egui::Stroke::NONE)
            .corner_radius(egui::CornerRadius::ZERO);
        if ui.add(btn).clicked() {
            self.screen = Screen::Projects;
            self.project_selector_open = false;
            self.card = None;
            self.refresh_projects();
        }
    }

    fn new_task_button(&mut self, ui: &mut egui::Ui) {
        if crate::widgets::primary_button(ui, "+  Новая задача") {
            // Свежая модалка — чистый фокус (ревью раунда 3 Low-2): paste
            // без клика в поле уходит в дефолт «Постановка», не в поле
            // прошлой сессии.
            self.attach_focus = None;
            self.new_task.open = true;
        }
        if !self.status_line.is_empty() {
            ui.label(RichText::new(&self.status_line).color(theme::TEXT_DIM));
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top")
            .frame(
                egui::Frame::new()
                    .fill(theme::alpha(theme::SURFACE_LOW, 217))
                    // Узкий экран (#2443): поля шапки уже, иначе второй
                    // этаж тулбара на 300pt не влезает.
                    .inner_margin(egui::Margin::symmetric(
                        if ui.available_width() < 620.0 { 8 } else { 16 },
                        10,
                    )),
            )
            .show(ui, |ui| {
                // Полупрозрачная подложка поверх фоновой атмосферы:
                // точки и свечения просвечивают сквозь панель (#2370).
                crate::backdrop::paint(ui.painter(), ui.max_rect());
                ui.painter().rect_filled(
                    ui.max_rect(),
                    egui::CornerRadius::ZERO,
                    theme::alpha(theme::SURFACE_LOW, 175),
                );
                let bottom = egui::pos2(ui.max_rect().right(), ui.max_rect().bottom() - 0.5);
                ui.painter().line_segment(
                    [
                        egui::pos2(ui.max_rect().left(), ui.max_rect().bottom() - 0.5),
                        bottom,
                    ],
                    egui::Stroke::new(1.0, theme::BORDER),
                );
                // Узкий экран (#2368): строки вместо одной переполненной.
                // Планшетный диапазон держит одну строку как эталон
                // board_tablet (C4 #2425): переполнение начинается ~620.
                if ui.available_width() < 620.0 {
                    // Два этажа вместо трёх (#2443): вкладки и первичное
                    // действие делят вторую строку; паддинги кнопок на
                    // узкой ширине сжаты, иначе на 300pt вторая строка
                    // переполнялась и «Расписание» уезжало под кнопку
                    // (доказано снимком board-300).
                    ui.scope(|ui| {
                        let st = ui.style_mut();
                        st.spacing.button_padding = egui::vec2(3.0, 6.0);
                        // Шрифт кнопок 13pt на узкой ширине: на 300pt
                        // иначе вкладка «Расписание» не влезала целиком.
                        st.text_styles
                            .insert(egui::TextStyle::Button, egui::FontId::proportional(13.0));
                        ui.horizontal(|ui| {
                            self.projects_button(ui);
                            self.project_combo(ui);
                        });
                        ui.horizontal(|ui| {
                            self.tabs_row(ui);
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    self.new_task_button(ui);
                                },
                            );
                        });
                    });
                    return;
                }
                ui.horizontal(|ui| {
                    self.projects_button(ui);
                    self.project_combo(ui);
                    ui.separator();
                    self.tabs_row(ui);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.new_task_button(ui);
                    });
                });
            });
    }
}

/// Пункты попапа переключателя (#2416): выбранный проект, если кликнут.
/// Глифа ✓ в шрифте UI нет (тофу на снимке) — текущий пункт метит ●.
fn popup_items(ui: &mut egui::Ui, names: &[String], current: &str) -> Option<String> {
    let mut chosen = None;
    for p in names {
        let is_current = p == current;
        let mark = if is_current { "● " } else { "  " };
        let item = egui::RichText::new(format!("{mark}◈ {p}"))
            .monospace()
            .color(theme::TEXT);
        if ui.selectable_label(is_current, item).clicked() {
            chosen = Some(p.clone());
        }
    }
    chosen
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll();
        let now = ui.ctx().input(|i| i.time);
        self.tick_poll(now);
        // Экраны (#2416): Login без top_bar и модалок, Projects со
        // своей шапкой, Workspace — прежний контур доски целиком.
        match self.screen {
            Screen::Login => self.login_view(ui),
            Screen::Projects => {
                self.projects_top_bar(ui, Screen::Projects);
                self.projects_view(ui);
            }
            Screen::Devices => {
                self.projects_top_bar(ui, Screen::Devices);
                self.devices_view(ui);
                self.modals(ui.ctx());
            }
            Screen::Connections => {
                self.projects_top_bar(ui, Screen::Connections);
                self.connections_view(ui);
                self.modals(ui.ctx());
            }
            Screen::Workspace => {
                self.top_bar(ui);
                match self.tab {
                    Tab::Board => self.board_view(ui),
                    Tab::Goals => self.goals_view(ui),
                    Tab::Schedule => self.schedule_view(ui),
                }
                self.modals(ui.ctx());
            }
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(200));
    }
}

impl App {
    /// База workspace-сидов (#2416): один проект uwuwu, экран Workspace,
    /// список Loaded — прежние снапшоты досок остаются workspace-экраном.
    fn debug_workspace_seed(&mut self) {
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
            name: "Тестовое подключение".into(),
            redirect_uris: "https://example.com/callback".into(),
            scopes: String::new(),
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
