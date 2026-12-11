//! Приложение UI задач (#1531 С7 v1): доска, карточка, цели, расписание.

use crate::api::{Api, CronRow, GoalRow, Msg, TaskCard, TaskRow};
use crate::theme;
use egui::{Color32, RichText, ScrollArea};
use std::sync::mpsc::{Receiver, Sender};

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

pub const GROUPS: [(&str, &[&str]); 6] = [
    ("Аналитика", &["Draft", "Analys", "Review Analys"]),
    ("На паузе", &["Wait"]),
    ("К выполнению", &["Todo", "Design", "Plan review"]),
    (
        "В работе",
        &["In Progress", "Result review", "Testing", "Testing review"],
    ),
    ("Требуется внимания", &["Needs attention"]),
    ("Готово", &["Review", "Done"]),
];

pub fn group_of(status: &str) -> usize {
    GROUPS
        .iter()
        .position(|(_, ss)| ss.contains(&status))
        .unwrap_or(0)
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Board,
    Goals,
    Schedule,
}

struct NewTaskModal {
    open: bool,
    title: String,
    body: String,
    priority: String,
    complexity: String,
    automerge: bool,
}

struct GoalModal {
    open: bool,
    id: Option<i64>,
    title: String,
    body: String,
    status: String,
}

struct CronModal {
    open: bool,
    name: String,
    editing: bool,
    title: String,
    schedule: String,
    project: String,
    agent: String,
    body: String,
}

struct ReasonModal {
    open: bool,
    action: String,
    number: i64,
    reason: String,
}

pub struct App {
    api: Api,
    tx_clone: Sender<Msg>,
    rx: Receiver<Msg>,
    projects: Vec<String>,
    project: String,
    tab: Tab,
    board: Vec<TaskRow>,
    card: Option<TaskCard>,
    goals: Vec<GoalRow>,
    show_closed_goals: bool,
    crons: Vec<CronRow>,
    comment_text: String,
    comment_filter: String,
    status_line: String,
    new_task: NewTaskModal,
    goal_modal: GoalModal,
    cron_modal: CronModal,
    reason_modal: ReasonModal,
    commonmark: egui_commonmark::CommonMarkCache,
    collapsed_work: bool,
}

impl App {
    pub fn new(
        api: Api,
        tx: Sender<Msg>,
        rx: Receiver<Msg>,
        cc: &eframe::CreationContext<'_>,
    ) -> Self {
        theme::apply(&cc.egui_ctx);
        let mut app = Self {
            api,
            tx_clone: tx,
            rx,
            projects: Vec::new(),
            project: "uwuwu".into(),
            tab: Tab::Board,
            board: Vec::new(),
            card: None,
            goals: Vec::new(),
            show_closed_goals: false,
            crons: Vec::new(),
            comment_text: String::new(),
            comment_filter: "Все".into(),
            status_line: String::new(),
            new_task: NewTaskModal {
                open: false,
                title: String::new(),
                body: String::new(),
                priority: "medium".into(),
                complexity: "regular".into(),
                automerge: true,
            },
            goal_modal: GoalModal {
                open: false,
                id: None,
                title: String::new(),
                body: String::new(),
                status: "open".into(),
            },
            cron_modal: CronModal {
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
                open: false,
                action: String::new(),
                number: 0,
                reason: String::new(),
            },
            commonmark: egui_commonmark::CommonMarkCache::default(),
            collapsed_work: false,
        };
        app.refresh_projects();
        app
    }

    fn refresh_projects(&self) {
        self.api.spawn_projects(self.tx());
    }
    fn refresh_board(&self) {
        self.api.spawn_board(self.tx(), self.project.clone());
    }
    fn refresh_goals(&self) {
        self.api.spawn_goals(self.tx(), self.project.clone());
    }
    fn refresh_crons(&self) {
        self.api.spawn_crons(self.tx());
    }
    fn tx(&self) -> Sender<Msg> {
        self.tx_clone.clone()
    }

    fn poll(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Projects(list) => {
                    if !list.is_empty() {
                        self.projects = list;
                        if !self.projects.contains(&self.project) {
                            self.project = self.projects[0].clone();
                        }
                        self.refresh_board();
                    }
                }
                Msg::Board(rows) => self.board = rows,
                Msg::Card(card) => self.card = Some(*card),
                Msg::Goals(g) => self.goals = g,
                Msg::Crons(c) => self.crons = c,
                Msg::Done(Ok(_)) => {
                    self.status_line = "Готово".into();
                    self.refresh_board();
                    if let Some(card) = &self.card {
                        let n = card.number;
                        self.api.spawn_card(self.tx(), n);
                    }
                }
                Msg::Done(Err(e)) => self.status_line = format!("Ошибка: {e}"),
            }
        }
    }
}

fn actor_label(kind: &str) -> &str {
    match kind {
        "owner" => "Владелец",
        "developer" => "Разработка",
        "design" => "Дизайн",
        "analyst" => "Аналитика",
        "tester" => "Тестирование",
        "plan-reviewer" | "code-quality-reviewer" | "test-reviewer" => "Ревью",
        "system" => "Система",
        "unknown" => "Легаси",
        _ => "Агент",
    }
}

fn itog_section(body: &str) -> Option<String> {
    let mut out = String::new();
    let mut inside = false;
    for line in body.lines() {
        let t = line.trim();
        if t == "## Итог" {
            inside = true;
            continue;
        }
        if inside && t.starts_with("## ") {
            break;
        }
        if inside {
            out.push_str(line);
            out.push('\n');
        }
    }
    if out.trim().is_empty() {
        None
    } else {
        Some(out)
    }
}

impl App {
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top")
            .frame(egui::Frame::new().fill(theme::SURFACE_LOW))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("◈ uwuwu").color(theme::MINT).strong());
                    ui.separator();
                    let current = self.project.clone();
                    egui::ComboBox::from_label("Проект")
                        .selected_text(current.clone())
                        .width(160.0)
                        .show_ui(ui, |ui| {
                            for p in self.projects.clone() {
                                if ui.selectable_label(p == current, &p).clicked() {
                                    self.project = p;
                                    self.card = None;
                                    self.refresh_board();
                                    self.refresh_goals();
                                }
                            }
                        });
                    ui.separator();
                    for (tab, name) in [
                        (Tab::Board, "Доска"),
                        (Tab::Goals, "Цели"),
                        (Tab::Schedule, "Расписание"),
                    ] {
                        if ui.selectable_label(self.tab == tab, name).clicked() {
                            self.tab = tab;
                            match tab {
                                Tab::Board => self.refresh_board(),
                                Tab::Goals => self.refresh_goals(),
                                Tab::Schedule => self.refresh_crons(),
                            }
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button(RichText::new("＋ Новая задача").color(theme::MINT))
                            .clicked()
                        {
                            self.new_task.open = true;
                        }
                        if !self.status_line.is_empty() {
                            ui.label(RichText::new(&self.status_line).color(theme::TEXT_DIM));
                        }
                    });
                });
            });
    }

    fn board_view(&mut self, ui: &mut egui::Ui) {
        if self.card.is_some() {
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(theme::BG))
                .show(ui, |ui| {
                    if ui.button("← К доске").clicked() {
                        self.card = None;
                    }
                    if self.card.is_some() {
                        self.card_view(ui);
                    }
                });
            return;
        }
        let columns_data: Vec<Vec<TaskRow>> = GROUPS
            .iter()
            .enumerate()
            .map(|(gi, _)| {
                self.board
                    .iter()
                    .filter(|t| group_of(&t.status) == gi)
                    .cloned()
                    .collect()
            })
            .collect();
        let collapsed = self.collapsed_work;
        let mut clicked: Option<i64> = None;
        let mut toggle_collapse = false;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BG))
            .show(ui, |ui| {
                ui.columns(6, |cols| {
                    for (gi, (name, _statuses)) in GROUPS.iter().enumerate() {
                        let col = &mut cols[gi];
                        let rows = &columns_data[gi];
                        let danger = *name == "Требуется внимания";
                        col.label(
                            RichText::new(format!("{name} · {}", rows.len()))
                                .strong()
                                .color(if danger { theme::ERROR } else { theme::TEXT }),
                        );
                        if *name == "В работе"
                            && col
                                .button(if collapsed {
                                    "Развернуть"
                                } else {
                                    "Свернуть"
                                })
                                .clicked()
                        {
                            toggle_collapse = true;
                        }
                        col.separator();
                        ScrollArea::vertical()
                            .id_salt(format!("board-col-{gi}"))
                            .show(col, |ui| {
                                for t in rows {
                                    let resp = egui::Frame::new()
                                        .fill(theme::SURFACE)
                                        .stroke(egui::Stroke::new(1.0, theme::BORDER))
                                        .inner_margin(egui::Margin::same(8))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(format!(
                                                    "#{}  {}",
                                                    t.number, t.title
                                                ))
                                                .strong(),
                                            );
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} · {} · {}",
                                                    t.status,
                                                    t.kind.as_deref().unwrap_or("—"),
                                                    if t.priority.is_empty() {
                                                        "—".into()
                                                    } else {
                                                        t.priority.clone()
                                                    }
                                                ))
                                                .color(theme::TEXT_DIM)
                                                .small(),
                                            );
                                        })
                                        .response;
                                    if resp.clicked() {
                                        clicked = Some(t.number);
                                    }
                                }
                            });
                    }
                });
            });
        if toggle_collapse {
            self.collapsed_work = !self.collapsed_work;
        }
        if let Some(n) = clicked {
            self.api.spawn_card(self.tx(), n);
        }
    }

    fn card_view(&mut self, ui: &mut egui::Ui) {
        let Some(mut card) = self.card.clone() else {
            return;
        };
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("#{}", card.number))
                    .monospace()
                    .color(theme::TEXT_DIM),
            );
            if ui.button("Вернуть в работу").clicked() {
                self.reason_modal = ReasonModal {
                    open: true,
                    action: "reopen".into(),
                    number: card.number,
                    reason: String::new(),
                };
            }
            if ui
                .button(RichText::new("Закрыть").color(theme::ERROR))
                .clicked()
            {
                self.reason_modal = ReasonModal {
                    open: true,
                    action: "close".into(),
                    number: card.number,
                    reason: String::new(),
                };
            }
            if ui.button("Удалить").clicked() {
                self.api.spawn_send(
                    self.tx(),
                    "DELETE".into(),
                    format!("/api/tasks/{}", card.number),
                    serde_json::json!({}),
                );
                self.card = None;
            }
            if card.status == "Deleted" && ui.button("Восстановить").clicked() {
                self.api.spawn_send(
                    self.tx(),
                    "POST".into(),
                    format!("/api/tasks/{}/restore", card.number),
                    serde_json::json!({}),
                );
            }
        });
        ui.label(RichText::new(&card.title).size(22.0).strong());
        ui.separator();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new("Итог").strong().color(theme::MINT));
                ScrollArea::vertical()
                    .id_salt("card-itog")
                    .max_height(180.0)
                    .show(ui, |ui| match itog_section(&card.body) {
                        Some(itog) => {
                            egui_commonmark::CommonMarkViewer::new().show(
                                ui,
                                &mut self.commonmark,
                                &itog,
                            );
                        }
                        None => {
                            ui.label(
                                RichText::new("Секции «Итог» в теле нет.").color(theme::TEXT_DIM),
                            );
                        }
                    });
            });
            ui.separator();
            ui.vertical(|ui| {
                ui.label(RichText::new("Параметры").strong().color(theme::MINT));
                egui::Grid::new("params").num_columns(2).show(ui, |ui| {
                    ui.label("Статус");
                    let mut st = card.status.clone();
                    egui::ComboBox::from_id_salt("status_combo")
                        .selected_text(st.clone())
                        .show_ui(ui, |ui| {
                            for s in STATUSES {
                                ui.selectable_value(&mut st, s.to_string(), s);
                            }
                        });
                    if st != card.status {
                        let over = card.status == "Done" || card.status == "Deleted";
                        let body = if over {
                            serde_json::json!({ "status": st, "override_status": true })
                        } else {
                            serde_json::json!({ "status": st })
                        };
                        self.api.spawn_send(
                            self.tx(),
                            "PATCH".into(),
                            format!("/api/tasks/{}", card.number),
                            body,
                        );
                        card.status = st;
                    }
                    ui.end_row();
                    ui.label("Тип");
                    ui.label(card.kind.clone().unwrap_or_else(|| "—".into()));
                    ui.end_row();
                    ui.label("Приоритет");
                    ui.label(if card.priority.is_empty() {
                        "—".into()
                    } else {
                        card.priority.clone()
                    });
                    ui.end_row();
                    ui.label("Сложность");
                    ui.label(&card.complexity);
                    ui.end_row();
                    ui.label("Глубина");
                    ui.label(&card.depth);
                    ui.end_row();
                    ui.label("Direct");
                    ui.label(if card.direct { "да" } else { "нет" });
                    ui.end_row();
                    ui.label("Автомерж");
                    ui.label(if card.automerge { "вкл" } else { "выкл" });
                    ui.end_row();
                    ui.label("Ветка");
                    ui.label(card.branch.clone().unwrap_or_else(|| "—".into()));
                    ui.end_row();
                    ui.label("PR");
                    match &card.pr {
                        Some(pr) => {
                            ui.hyperlink(pr.clone());
                        }
                        None => {
                            ui.label("—");
                        }
                    }
                    ui.end_row();
                });
            });
        });
        ui.separator();
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui_commonmark::CommonMarkViewer::new().show(
                    ui,
                    &mut self.commonmark,
                    &card.body.clone(),
                );
                ui.separator();
                ui.label(RichText::new("Комментарии").strong().color(theme::MINT));
                ui.horizontal(|ui| {
                    let mut kinds: Vec<String> =
                        card.comments.iter().map(|c| c.actor_kind.clone()).collect();
                    kinds.sort();
                    kinds.dedup();
                    for f in std::iter::once("Все".to_string()).chain(kinds.iter().cloned()) {
                        if ui
                            .selectable_label(self.comment_filter == f, actor_label(&f))
                            .clicked()
                        {
                            self.comment_filter = f.clone();
                        }
                    }
                });
                for c in &card.comments {
                    if self.comment_filter != "Все" && c.actor_kind != self.comment_filter {
                        continue;
                    }
                    ui.label(
                        RichText::new(format!("{} · {}", actor_label(&c.actor_kind), c.created_ms))
                            .color(theme::TEXT_DIM)
                            .small(),
                    );
                    egui_commonmark::CommonMarkViewer::new().show(
                        ui,
                        &mut self.commonmark,
                        &c.body,
                    );
                    ui.separator();
                }
                ui.text_edit_multiline(&mut self.comment_text);
                if ui.button("Отправить").clicked() && !self.comment_text.trim().is_empty()
                {
                    let text = self.comment_text.clone();
                    self.api.spawn_send(
                        self.tx(),
                        "POST".into(),
                        format!("/api/tasks/{}/comments", card.number),
                        serde_json::json!({ "text": text }),
                    );
                    self.comment_text.clear();
                }
            });
    }

    fn goals_view(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BG))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("＋ Цель").clicked() {
                        self.goal_modal = GoalModal {
                            open: true,
                            id: None,
                            title: String::new(),
                            body: String::new(),
                            status: "open".into(),
                        };
                    }
                    ui.checkbox(&mut self.show_closed_goals, "Показать завершённые");
                });
                ScrollArea::vertical().show(ui, |ui| {
                    let mut edit: Option<GoalRow> = None;
                    let mut del: Option<i64> = None;
                    for g in self.goals.clone() {
                        if g.status == "closed" && !self.show_closed_goals {
                            continue;
                        }
                        let label = if g.status == "closed" {
                            "Достигнута"
                        } else {
                            "В работе"
                        };
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("#{} {}", g.id, g.title)).strong());
                            ui.label(RichText::new(label).color(theme::TEXT_DIM));
                            if ui.button("✎").clicked() {
                                edit = Some(g.clone());
                            }
                            if ui.button("🗑").clicked() {
                                del = Some(g.id);
                            }
                        });
                        if !g.body.is_empty() {
                            ui.label(&g.body);
                        }
                        ui.separator();
                    }
                    if let Some(g) = edit {
                        self.goal_modal = GoalModal {
                            open: true,
                            id: Some(g.id),
                            title: g.title,
                            body: g.body,
                            status: g.status,
                        };
                    }
                    if let Some(id) = del {
                        self.api.spawn_send(
                            self.tx(),
                            "DELETE".into(),
                            format!("/api/projects/{}/goals/{id}", self.project),
                            serde_json::json!({}),
                        );
                    }
                });
            });
    }

    fn schedule_view(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BG))
            .show(ui, |ui| {
                if ui.button("＋ Расписание").clicked() {
                    self.cron_modal = CronModal {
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
                ScrollArea::vertical().show(ui, |ui| {
                    let mut edit: Option<CronRow> = None;
                    let mut del: Option<String> = None;
                    for c in self.crons.clone() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&c.title).strong());
                            ui.label(
                                RichText::new(format!("{} · {}", c.schedule, c.project))
                                    .color(theme::TEXT_DIM)
                                    .monospace(),
                            );
                            if ui.button("✎").clicked() {
                                edit = Some(c.clone());
                            }
                            if ui.button("🗑").clicked() {
                                del = Some(c.name.clone());
                            }
                        });
                        ui.separator();
                    }
                    if let Some(c) = edit {
                        self.cron_modal = CronModal {
                            open: true,
                            name: c.name,
                            editing: true,
                            title: c.title,
                            schedule: c.schedule,
                            project: c.project,
                            agent: "developer".into(),
                            body: c.body,
                        };
                    }
                    if let Some(name) = del {
                        self.api.spawn_send(
                            self.tx(),
                            "DELETE".into(),
                            format!("/api/crons/{name}"),
                            serde_json::json!({}),
                        );
                    }
                });
            });
    }

    fn modals(&mut self, ctx: &egui::Context) {
        if self.new_task.open {
            let mut close = false;
            let mut open_new_task = self.new_task.open;
            egui::Window::new("Новая задача").open(&mut open_new_task).show(ctx, |ui| {
                ui.label("Название"); ui.text_edit_singleline(&mut self.new_task.title);
                ui.label("Приоритет"); ui.text_edit_singleline(&mut self.new_task.priority);
                ui.label("Сложность"); ui.text_edit_singleline(&mut self.new_task.complexity);
                ui.checkbox(&mut self.new_task.automerge, "Автомерж");
                ui.label("Постановка"); ui.text_edit_multiline(&mut self.new_task.body);
                if ui.button("Создать").clicked() {
                    self.api.spawn_send(self.tx(), "POST".into(), format!("/api/projects/{}/tasks", self.project),
                        serde_json::json!({ "title": self.new_task.title, "body": self.new_task.body, "priority": self.new_task.priority, "complexity": self.new_task.complexity, "automerge": self.new_task.automerge }));
                    close = true;
                }
            });
            self.new_task.open = open_new_task;
            if close {
                self.new_task.open = false;
            }
        }
        if self.goal_modal.open {
            let mut close = false;
            let mut open_goal_modal = self.goal_modal.open;
            egui::Window::new("Цель").open(&mut open_goal_modal).show(ctx, |ui| {
                ui.label("Название"); ui.text_edit_singleline(&mut self.goal_modal.title);
                ui.label("Описание"); ui.text_edit_multiline(&mut self.goal_modal.body);
                ui.label("Статус");
                egui::ComboBox::from_id_salt("goal_status").selected_text(self.goal_modal.status.clone()).show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.goal_modal.status, "open".to_string(), "В работе");
                    ui.selectable_value(&mut self.goal_modal.status, "closed".to_string(), "Достигнута");
                });
                if ui.button("Сохранить").clicked() {
                    match self.goal_modal.id {
                        Some(id) => self.api.spawn_send(self.tx(), "PATCH".into(), format!("/api/projects/{}/goals/{id}", self.project),
                            serde_json::json!({ "title": self.goal_modal.title, "body": self.goal_modal.body, "status": self.goal_modal.status })),
                        None => self.api.spawn_send(self.tx(), "POST".into(), format!("/api/projects/{}/goals", self.project),
                            serde_json::json!({ "title": self.goal_modal.title, "body": self.goal_modal.body, "status": self.goal_modal.status })),
                    }
                    close = true;
                }
            });
            self.goal_modal.open = open_goal_modal;
            if close {
                self.goal_modal.open = false;
            }
        }
        if self.cron_modal.open {
            let mut close = false;
            let mut open_cron_modal = self.cron_modal.open;
            egui::Window::new("Расписание").open(&mut open_cron_modal).show(ctx, |ui| {
                if !self.cron_modal.editing {
                    ui.label("Имя"); ui.text_edit_singleline(&mut self.cron_modal.name);
                }
                ui.label("Название"); ui.text_edit_singleline(&mut self.cron_modal.title);
                ui.label("Расписание (cron-expr, интервал 30m, daily 09:00)"); ui.text_edit_singleline(&mut self.cron_modal.schedule);
                ui.label("Проект"); ui.text_edit_singleline(&mut self.cron_modal.project);
                ui.label("Агент"); ui.text_edit_singleline(&mut self.cron_modal.agent);
                ui.label("Инструкция"); ui.text_edit_multiline(&mut self.cron_modal.body);
                if ui.button("Сохранить").clicked() {
                    let body = serde_json::json!({ "name": self.cron_modal.name, "title": self.cron_modal.title, "schedule": self.cron_modal.schedule, "project": self.cron_modal.project, "agent": self.cron_modal.agent, "body": self.cron_modal.body });
                    if self.cron_modal.editing {
                        self.api.spawn_send(self.tx(), "PATCH".into(), format!("/api/crons/{}", self.cron_modal.name), body);
                    } else {
                        self.api.spawn_send(self.tx(), "POST".into(), "/api/crons".into(), body);
                    }
                    close = true;
                }
            });
            self.cron_modal.open = open_cron_modal;
            if close {
                self.cron_modal.open = false;
            }
        }
        if self.reason_modal.open {
            let mut close = false;
            let title = if self.reason_modal.action == "close" {
                "Причина закрытия"
            } else {
                "Причина возврата в работу"
            };
            let mut open_reason_modal = self.reason_modal.open;
            egui::Window::new(title)
                .open(&mut open_reason_modal)
                .show(ctx, |ui| {
                    ui.text_edit_multiline(&mut self.reason_modal.reason);
                    if ui.button("Подтвердить").clicked() {
                        let path = format!(
                            "/api/tasks/{}/{}",
                            self.reason_modal.number, self.reason_modal.action
                        );
                        self.api.spawn_send(
                            self.tx(),
                            "POST".into(),
                            path,
                            serde_json::json!({ "reason": self.reason_modal.reason }),
                        );
                        close = true;
                    }
                });
            self.reason_modal.open = open_reason_modal;
            if close {
                self.reason_modal.open = false;
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll();
        self.top_bar(ui);
        match self.tab {
            Tab::Board => self.board_view(ui),
            Tab::Goals => self.goals_view(ui),
            Tab::Schedule => self.schedule_view(ui),
        }
        self.modals(ui.ctx());
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(200));
    }
}

impl App {
    /// Тестовый сид доски для снапшотов (kittest).
    pub fn debug_seed_board(&mut self, rows: Vec<TaskRow>) {
        self.board = rows;
        self.projects = vec!["uwuwu".to_string()];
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
        assert_eq!(group_of("Review"), 5);
        assert_eq!(group_of("Needs attention"), 4);
    }

    #[test]
    fn itog_extracted_until_next_section() {
        let body = "## Итог\n\nГотово.\n\n## Постановка\n\nТекст.";
        assert_eq!(itog_section(body).unwrap().trim(), "Готово.");
        assert!(itog_section("## Постановка\n\nТекст.").is_none());
    }
}
