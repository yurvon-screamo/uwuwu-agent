//! Нативные вложения UI (#2374): состояние attach-полей, paste-
//! маршрутизация, сниппет markdown в текст поля, полоса вложений
//! карточки. Транспорт (wasm paste/пикер/fetch) — `web_transport`;
//! здесь — чистые функции и egui-виджет поверх нативных примитивов.

use super::app::App;
use crate::api::AttachReceipt;
use crate::theme;
use egui::RichText;

/// Поле-получатель вложения: paste уходит в сфокусированное из них.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AttachTarget {
    Comment,
    NewStatement,
    NewResult,
    GoalBody,
    CronBody,
    Reason,
    /// Тело открытой формы вики (#2414 ревью Common-2): цель несёт
    /// контекст источника — оба черновика могут жить одновременно.
    WikiDocsBody,
    WikiExpBody,
}

impl AttachTarget {
    pub(crate) fn field_key(&self) -> &'static str {
        match self {
            Self::Comment => "comment",
            Self::NewStatement => "new_statement",
            Self::NewResult => "new_result",
            Self::GoalBody => "goal_body",
            Self::CronBody => "cron_body",
            Self::Reason => "reason",
            Self::WikiDocsBody => "wiki_docs_body",
            Self::WikiExpBody => "wiki_exp_body",
        }
    }
    pub(crate) fn from_key(key: &str) -> Option<Self> {
        Some(match key {
            "comment" => Self::Comment,
            "new_statement" => Self::NewStatement,
            "new_result" => Self::NewResult,
            "goal_body" => Self::GoalBody,
            "cron_body" => Self::CronBody,
            "reason" => Self::Reason,
            "wiki_docs_body" => Self::WikiDocsBody,
            "wiki_exp_body" => Self::WikiExpBody,
            _ => return None,
        })
    }
}

/// Готовое вложение поля: id уходит в `attachment_ids` сабмита.
#[derive(Debug, Clone)]
pub(crate) struct ReadyAttach {
    pub id: String,
    pub filename: String,
    /// Сниппет, дописанный в текст поля: кнопка × снимает и его
    /// (ревью Low-2), иначе сабмит шлёт непривязанную ссылку.
    pub snippet: String,
}

/// Состояние одного attach-поля (#2374): очередь с байтами (повтор при
/// ошибке), готовые id, неудачи с текстом отказа.
#[derive(Default)]
pub(crate) struct AttachState {
    /// Очередь загрузок по токену (#2374 ревью Low-1): одинаковые имена
    /// файлов не путают исходы — запись снимается по токену, не по имени.
    pub uploading: Vec<(u64, String, Vec<u8>)>,
    pub ready: Vec<ReadyAttach>,
    pub failed: Vec<(u64, String, Vec<u8>, String)>,
}

impl AttachState {
    pub(crate) fn ids(&self) -> Vec<String> {
        self.ready.iter().map(|r| r.id.clone()).collect()
    }
    pub(crate) fn clear(&mut self) {
        self.uploading.clear();
        self.ready.clear();
        self.failed.clear();
    }
    pub(crate) fn is_busy(&self) -> bool {
        !self.uploading.is_empty()
    }
}

/// Картинка ли по имени: такие вставляются `![имя](url)` и рендерятся
/// inline загрузчиком egui_commonmark; прочее — обычной ссылкой.
pub fn is_image_filename(name: &str) -> bool {
    let ext = name
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp")
}

/// Markdown-сниппет вложения в текст поля: имя санитайзится от
/// ломающих разметку скобок и переносов строк.
pub fn markdown_snippet(filename: &str, url: &str) -> String {
    let safe: String = filename
        .chars()
        .map(|c| {
            if matches!(c, '[' | ']' | '\n' | '\r') {
                '_'
            } else {
                c
            }
        })
        .collect();
    if is_image_filename(filename) {
        format!("![{safe}]({url})")
    } else {
        format!("[{safe}]({url})")
    }
}

/// Человекочитаемый размер для полосы вложений: «12 КиБ», «3,4 МиБ».
pub fn format_size(bytes: i64) -> String {
    let n = bytes.max(0) as f64;
    if n < 1024.0 {
        format!("{bytes} Б")
    } else if n < 1024.0 * 1024.0 {
        format!("{:.1} КБ", n / 1024.0)
    } else {
        format!("{:.1} МБ", n / (1024.0 * 1024.0))
    }
}

/// Дописывание сниппета в конец текста поля с разделителем.
pub fn append_snippet(text: &mut String, snippet: &str) {
    if !text.is_empty() && !text.ends_with('\n') {
        text.push_str("\n\n");
    }
    text.push_str(snippet);
    text.push('\n');
}

impl App {
    /// Пары (текст, attach-состояние) полей по целям: единая точка
    /// маршрутизации paste и исходов загрузки.
    pub(crate) fn attach_pair(&mut self, target: AttachTarget) -> (&mut String, &mut AttachState) {
        match target {
            AttachTarget::Comment => (&mut self.comment_text, &mut self.comment_attach),
            AttachTarget::NewStatement => (
                &mut self.new_task.statement,
                &mut self.new_task.attach_statement,
            ),
            AttachTarget::NewResult => {
                (&mut self.new_task.result, &mut self.new_task.attach_result)
            }
            AttachTarget::GoalBody => (&mut self.goal_modal.body, &mut self.goal_modal.attach),
            AttachTarget::CronBody => (&mut self.cron_modal.body, &mut self.cron_modal.attach),
            AttachTarget::Reason => (&mut self.reason_modal.reason, &mut self.reason_modal.attach),
            // Контекст цели решает всё (#2414 ревью Common-2): пара —
            // только форма своего контекста. Без открытой формы сюда
            // доходят лишь служебные вызовы: on_attach_done такой исход
            // отбрасывает до пары (сниппет в комментарий не падает).
            AttachTarget::WikiDocsBody => {
                if let Some(edit) = &mut self.wiki_docs.editing {
                    edit.pair()
                } else {
                    (&mut self.comment_text, &mut self.comment_attach)
                }
            }
            AttachTarget::WikiExpBody => {
                if let Some(edit) = &mut self.wiki_exp.editing {
                    edit.pair()
                } else {
                    (&mut self.comment_text, &mut self.comment_attach)
                }
            }
        }
    }

    /// UI-upload всегда висячий (task=None): привязка к задаче и
    /// комментарию — полем attachment_ids в сабмите (#2374 план);
    /// upload с готовым номером заранее залинковал бы строку и
    /// линковка сабмита получила бы отказ перепривязки.
    fn attach_context(&self, target: AttachTarget) -> (Option<i64>, String) {
        match target {
            AttachTarget::Comment => match &self.card {
                Some(c) => (None, c.project.clone()),
                None => (None, self.project.clone()),
            },
            AttachTarget::Reason => (None, self.project.clone()),
            AttachTarget::CronBody => {
                let p = if self.cron_modal.project.trim().is_empty() {
                    self.project.clone()
                } else {
                    self.cron_modal.project.clone()
                };
                (None, p)
            }
            // Вики (#2414): сегмент контекста жёстко по цели.
            AttachTarget::WikiDocsBody => (None, self.project.clone()),
            AttachTarget::WikiExpBody => (None, "Experience".to_string()),
            _ => (None, self.project.clone()),
        }
    }

    /// Старт загрузки файла в поле: байты остаются в очереди поля
    /// (повтор при ошибке), ответ приходит AttachDone с ключом поля.
    pub(crate) fn start_attach_upload(
        &mut self,
        target: AttachTarget,
        name: String,
        bytes: Vec<u8>,
    ) {
        let (task, project) = self.attach_context(target);
        self.attach_seq += 1;
        let token = self.attach_seq;
        let (_, state) = self.attach_pair(target);
        state.uploading.push((token, name.clone(), bytes.clone()));
        self.api.spawn_upload(
            self.tx(),
            crate::api::UploadJob {
                token,
                field: target.field_key(),
                name,
                bytes,
                task,
                project,
            },
        );
    }

    /// Paste/пикер: маршрутизация в открытую модалку прежде всего
    /// (ревью Common-3): paste без клика в поле не должен уезжать в
    /// скрытую форму комментария за модалкой. Без модалки — в
    /// сфокусированное поле, иначе в форму комментария (главный UC-3).
    pub(crate) fn on_attach_file(&mut self, name: String, bytes: Vec<u8>) {
        // Видимый контекст решает (#2414 ревью Common-2): форма
        // другого контекста может быть открыта одновременно, но
        // paste уходит в форму на экране.
        let target =
            if self.screen == crate::app::Screen::Experience && self.wiki_exp.editing.is_some() {
                AttachTarget::WikiExpBody
            } else if self.screen == crate::app::Screen::Workspace
                && self.tab == crate::app::Tab::Docs
                && self.wiki_docs.editing.is_some()
            {
                AttachTarget::WikiDocsBody
            } else if self.reason_modal.open {
                AttachTarget::Reason
            } else if self.new_task.open {
                // Двухпольная модалка (ревью раунда 2 Common-1): сфокусированное
                // из её полей побеждает дефолт; фокус вне модалки — дефолт.
                match self.attach_focus {
                    Some(t @ (AttachTarget::NewStatement | AttachTarget::NewResult)) => t,
                    _ => AttachTarget::NewStatement,
                }
            } else if self.goal_modal.open {
                AttachTarget::GoalBody
            } else if self.cron_modal.open {
                AttachTarget::CronBody
            } else {
                // Фокус вики-цели валиден только при открытой видимой форме
                // своего контекста; иначе — прежний дефолт комментария.
                match self.attach_focus {
                    Some(t @ AttachTarget::WikiExpBody)
                        if self.screen == crate::app::Screen::Experience
                            && self.wiki_exp.editing.is_some() =>
                    {
                        t
                    }
                    Some(t @ AttachTarget::WikiDocsBody)
                        if self.screen == crate::app::Screen::Workspace
                            && self.tab == crate::app::Tab::Docs
                            && self.wiki_docs.editing.is_some() =>
                    {
                        t
                    }
                    other => other.unwrap_or(AttachTarget::Comment),
                }
            };
        self.start_attach_upload(target, name, bytes);
    }

    /// Исход загрузки: успех дописывает сниппет в текст поля и кладёт
    /// id в ready; ошибка — в failed с повтором.
    pub(crate) fn on_attach_done(
        &mut self,
        token: u64,
        field: &str,
        name: &str,
        result: Result<AttachReceipt, String>,
    ) {
        let Some(target) = AttachTarget::from_key(field) else {
            return;
        };
        // Форма контекста цели закрыта пока грузился файл — исходу
        // некуда деть сниппет; в чужой контекст он не падает (Common-2).
        match target {
            AttachTarget::WikiDocsBody if self.wiki_docs.editing.is_none() => return,
            AttachTarget::WikiExpBody if self.wiki_exp.editing.is_none() => return,
            _ => {}
        }
        let (text, state) = self.attach_pair(target);
        // По токену (Low-1); token 0 — ошибка чтения файла до загрузки:
        // записи в очереди нет, имя из самого AttachDone.
        let taken = state
            .uploading
            .iter()
            .position(|(t, n, _)| *t == token || (token == 0 && n == name))
            .map(|pos| state.uploading.remove(pos))
            .unwrap_or((token, name.to_string(), Vec::new()));
        match result {
            Ok(receipt) => {
                let url = absolute_url(&receipt.url);
                let snippet = markdown_snippet(&receipt.filename, &url);
                append_snippet(text, &snippet);
                state.ready.push(ReadyAttach {
                    id: receipt.id,
                    filename: receipt.filename,
                    snippet,
                });
            }
            Err(e) => state.failed.push((taken.0, taken.1, taken.2, e)),
        }
    }
}

/// Абсолютный URL для сниппета: относительный путь сервера дополняется
/// origin окна (натив в тестах даёт пустой origin — путь как есть).
pub(crate) fn absolute_url(url: &str) -> String {
    if url.starts_with("http://") || url.starts_with("https://") {
        return url.to_string();
    }
    #[cfg(target_arch = "wasm32")]
    let origin = crate::web_transport::origin();
    #[cfg(not(target_arch = "wasm32"))]
    let origin = String::new();
    if origin.is_empty() || !url.starts_with('/') {
        url.to_string()
    } else {
        format!("{origin}{url}")
    }
}

/// Контекст загрузки поля, предвычисленный вызывающим до отрисовки:
/// виджет — свободная функция, чтобы closure модалок не захватывали
/// весь App целиком (borrow-конфликт с `&mut open` окна).
pub(crate) struct AttachCtx {
    pub api: crate::api::Api,
    pub tx: std::sync::mpsc::Sender<crate::api::Msg>,
    pub task: Option<i64>,
    pub project: String,
}

impl App {
    pub(crate) fn attach_ctx(&self, target: AttachTarget) -> AttachCtx {
        let (task, project) = self.attach_context(target);
        AttachCtx {
            api: self.api.clone(),
            tx: self.tx(),
            task,
            project,
        }
    }
}

/// Multiline-поле с вложениями (#2374): текст + attach-виджет.
/// Фокус поля запоминается целью paste-маршрутизации.
/// Настройки поля виджета: подсказка, ряды и явная высота (модалки).
pub(crate) struct AttachFieldCfg {
    pub hint: &'static str,
    pub rows: usize,
    pub height: Option<f32>,
    /// Моноширинный кегль (инструкция крона у master-эталона, #2425).
    pub mono: bool,
    /// Кнопка «Прикрепить файл» (#2443): только в полях, где вложения
    /// уместны по основному сценарию (постановка/итог задачи,
    /// комментарий); в модалках цели/крона/причины кнопка — лишний
    /// шум, а paste в открытую модалку работает и без неё.
    pub attach_button: bool,
    /// Заголовок блока вложений между полем и чипами (#2531 S6):
    /// «ВЛОЖЕНИЯ К ПОСТАНОВКЕ» эталона новой задачи; None — без него.
    pub header: Option<&'static str>,
}

/// Шапка блока вложений (подпись + кнопка со скрепкой справа).
fn attach_header_row(
    ui: &mut egui::Ui,
    head: &str,
    attach_button: bool,
    focus: &mut Option<AttachTarget>,
    target: AttachTarget,
    _ctx: &AttachCtx,
) {
    // Заголовок блока вложений эталона (#2531 S6): подпись слева,
    // кнопка прикрепления со скрепкой справа — между полем и чипами.
    ui.add_space(theme::SPACE_8);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(head)
                .monospace()
                .size(theme::TEXT_11)
                .color(theme::TEXT_DIM),
        );
        if attach_button {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let btn = egui::Button::new(
                    egui::RichText::new("    Прикрепить файл или картинку").color(theme::TEXT_DIM),
                )
                .fill(egui::Color32::TRANSPARENT)
                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
                .min_size(egui::vec2(0.0, 30.0));
                let resp = ui.add(btn);
                crate::icons::clip_icon_at(
                    ui.painter(),
                    egui::Rect::from_min_size(resp.rect.min, egui::vec2(16.0, 16.0))
                        .translate(egui::vec2(6.0, 7.0)),
                    16.0,
                    theme::TEXT_DIM,
                );
                if resp.clicked() {
                    *focus = Some(target);
                    #[cfg(target_arch = "wasm32")]
                    crate::web_transport::open_file_picker(_ctx.tx.clone());
                }
            });
        }
    });
}

pub(crate) fn attach_field_widget(
    ui: &mut egui::Ui,
    text: &mut String,
    state: &mut AttachState,
    focus: &mut Option<AttachTarget>,
    target: AttachTarget,
    ctx: &AttachCtx,
    cfg: AttachFieldCfg,
) {
    let AttachFieldCfg {
        hint,
        rows,
        height,
        mono,
        attach_button,
        header,
    } = cfg;
    let mut edit = egui::TextEdit::multiline(text)
        // Приглушённая подсказка (#2443): строковый hint совпадал по
        // цвету с введённым текстом из-за override_text_color темы.
        .hint_text(egui::RichText::new(hint.to_string()).color(theme::TEXT_DIM))
        .desired_rows(rows)
        .desired_width(f32::INFINITY);
    if mono {
        edit = edit.font(egui::FontId::monospace(theme::TEXT_13));
    }
    let resp = match height {
        Some(h) => ui.add_sized([ui.available_width(), h], edit),
        None => ui.add(edit),
    };
    // Доступное имя контрола — по цели (прежние labelled_by полей
    // модалок и формы комментария, a11y-дерево #2371).
    let resp = resp.accessible_name(match target {
        AttachTarget::Comment => "Новый комментарий",
        AttachTarget::NewStatement => "Постановка",
        AttachTarget::NewResult => "Итог",
        AttachTarget::GoalBody => "Описание",
        AttachTarget::CronBody => "Инструкция",
        AttachTarget::Reason => "Причина",
        AttachTarget::WikiDocsBody | AttachTarget::WikiExpBody => "Содержимое",
    });
    if resp.has_focus() {
        *focus = Some(target);
    }
    // Заголовок блока вложений эталона — отдельным хелпером (Low 3 ревью).
    if let Some(head) = header {
        attach_header_row(ui, head, attach_button, focus, target, ctx);
    }
    let mut retry: Option<usize> = None;
    let mut remove_ready: Option<usize> = None;
    // Ряд чипов вложений — только когда есть что показать или
    // кнопка без шапки (#2551 S5): пустой ряд давал фантомную
    // пустоту под полями модалок (цель/крона/причины).
    let chips_row = (attach_button && header.is_none())
        || !state.uploading.is_empty()
        || !state.ready.is_empty()
        || !state.failed.is_empty();
    if chips_row {
        ui.add_space(theme::SPACE_4);
        ui.horizontal_wrapped(|ui| {
            if attach_button
                && header.is_none()
                && crate::widgets::ghost_button(ui, "Прикрепить файл или картинку")
            {
                // Кнопка заявляет своё поле целью paste-маршрутизации:
                // файл из пикера прилетит именно сюда, а не в дефолт (Common-1).
                *focus = Some(target);
                #[cfg(target_arch = "wasm32")]
                crate::web_transport::open_file_picker(ctx.tx.clone());
            }
            for (_, name, _) in &state.uploading {
                ui.label(RichText::new(format!("загрузка: {name}")).color(theme::TEXT_DIM));
            }
            for (i, ready) in state.ready.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&ready.filename).color(theme::MINT));
                    if crate::widgets::text_button(ui, RichText::new("×").color(theme::TEXT_DIM)) {
                        remove_ready = Some(i);
                    }
                });
            }
            for (i, (_, name, _, err)) in state.failed.iter().enumerate() {
                ui.label(RichText::new(format!("{name}: {err}")).color(theme::ERROR));
                if crate::widgets::text_button(ui, RichText::new("Повторить").color(theme::MINT))
                {
                    retry = Some(i);
                }
            }
        });
    }
    if let Some(i) = remove_ready {
        if i < state.ready.len() {
            // Снимаем и сниппет из текста поля (ревью Low-2): иначе
            // сабмит ушлёт ссылку на непривязанное вложение.
            let removed = state.ready.remove(i);
            let with_newline = format!("{}\n", removed.snippet);
            if let Some(pos) = text.find(&with_newline) {
                text.replace_range(pos..pos + with_newline.len(), "");
            } else if let Some(pos) = text.find(&removed.snippet) {
                text.replace_range(pos..pos + removed.snippet.len(), "");
            }
        }
    }
    if let Some(i) = retry {
        if i < state.failed.len() {
            let (token, name, bytes, _) = state.failed.remove(i);
            state.uploading.push((token, name.clone(), bytes.clone()));
            ctx.api.spawn_upload(
                ctx.tx.clone(),
                crate::api::UploadJob {
                    token,
                    field: target.field_key(),
                    name,
                    bytes,
                    task: ctx.task,
                    project: ctx.project.clone(),
                },
            );
        }
    }
}

/// Вложения, привязанные к markdown-тексту блока (C4 #2508):
/// сниппет вложения живёт в тексте постановки/итога/комментария
/// ссылкой `/attachments/<id>` — матчим саму ссылку, не голый id
/// (Low раунда 2: код и комментарий выровнены на ссылку).
pub(crate) fn attachments_linked_to<'a>(
    attachments: &'a [crate::api::AttachmentRow],
    md: &str,
) -> Vec<&'a crate::api::AttachmentRow> {
    attachments
        .iter()
        .filter(|a| md.contains(&format!("/attachments/{}", a.id)))
        .collect()
}

/// Карточка вложения эталона (#2551 S4): одна строка — синяя
/// иконка документа, имя и размер, «Скачать» в рамке-кнопке справа.
/// Крестика нет: DELETE-вложения на сервере нет, мёртвый контрол
/// не вводим.
pub(crate) fn attachment_card(ui: &mut egui::Ui, att: &crate::api::AttachmentRow) {
    egui::Frame::new()
        .fill(theme::SURFACE)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
        .inner_margin(theme::inset(theme::SPACE_10, theme::SPACE_8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                crate::icons::file_icon_colored(ui, 18.0, theme::SKY);
                ui.add_space(theme::SPACE_4);
                let name = crate::widgets::soft_breaks(&att.filename);
                ui.label(RichText::new(name).color(theme::TEXT));
                let mut meta = String::new();
                if let Some(size) = att.size {
                    meta.push_str(&format_size(size));
                }
                if let Some(cid) = att.comment_id {
                    if !meta.is_empty() {
                        meta.push_str(" · ");
                    }
                    meta.push_str(&format!("к комментарию #{cid}"));
                }
                if !meta.is_empty() {
                    ui.label(
                        RichText::new(meta)
                            .monospace()
                            .size(theme::TEXT_12)
                            .color(theme::TEXT_DIM),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let url = absolute_url(&format!("/attachments/{}", att.id));
                    let btn = egui::Button::new(
                        RichText::new("↓ Скачать")
                            .size(theme::TEXT_12)
                            .color(theme::TEXT_DIM),
                    )
                    .fill(egui::Color32::TRANSPARENT)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(egui::CornerRadius::same(theme::RADIUS_TAG));
                    if ui.add(btn).clicked() {
                        ui.ctx().open_url(egui::OpenUrl { url, new_tab: true });
                    }
                });
            });
        });
    ui.add_space(theme::SPACE_8);
}

impl App {
    /// Полоса непривязанных вложений карточки (C4 #2508): привязанные
    /// к блокам «Итог»/«Постановка» и комментариям рендерятся в своих
    /// блоках; здесь остаются только не имеющие привязки. Пусто — ничего.
    pub(crate) fn attachments_strip(&mut self, ui: &mut egui::Ui, card: &crate::api::TaskCard) {
        let linked_ids: std::collections::HashSet<&str> =
            attachments_linked_to(&card.attachments, &card.statement)
                .iter()
                .chain(attachments_linked_to(&card.attachments, &card.result).iter())
                .map(|a| a.id.as_str())
                .collect();
        let rest: Vec<&crate::api::AttachmentRow> = card
            .attachments
            .iter()
            .filter(|a| a.comment_id.is_none() && !linked_ids.contains(a.id.as_str()))
            .collect();
        if rest.is_empty() {
            return;
        }
        ui.add_space(theme::SPACE_4);
        egui::Frame::new()
            .fill(theme::SURFACE_LOW)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(egui::CornerRadius::same(theme::RADIUS_CONTAINER))
            .inner_margin(theme::inset_all(theme::SPACE_16))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("ВЛОЖЕНИЯ")
                            .monospace()
                            .size(theme::TEXT_12)
                            .color(theme::TEXT_DIM),
                    );
                    crate::widgets::count_chip(ui, &rest.len().to_string(), theme::TEXT);
                });
                ui.separator();
                for att in &rest {
                    attachment_card(ui, att);
                }
            });
        ui.add_space(theme::SPACE_12);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippet_image_vs_file_and_sanitized_name() {
        assert_eq!(
            markdown_snippet("скриншот.png", "https://x.test/a"),
            "![скриншот.png](https://x.test/a)"
        );
        assert_eq!(
            markdown_snippet("отчёт [v2].pdf", "https://x.test/b"),
            "[отчёт _v2_.pdf](https://x.test/b)"
        );
        assert!(is_image_filename("a.JPEG"));
        assert!(!is_image_filename("a.svg"));
        assert!(!is_image_filename("archive.zip"));
    }

    #[test]
    fn append_snippet_separates_from_text() {
        let mut text = String::new();
        append_snippet(&mut text, "![a.png](u)");
        assert_eq!(text, "![a.png](u)\n");
        append_snippet(&mut text, "[b.pdf](v)");
        assert!(text.contains("![a.png](u)\n[b.pdf](v)"), "{text}");
        let mut other = "привет".to_string();
        append_snippet(&mut other, "[b.pdf](v)");
        assert_eq!(other, "привет\n\n[b.pdf](v)\n");
    }

    /// Привязка к блоку — по ссылке `/attachments/<id>` (C2 раунда 2):
    /// голый id текстом не привязывает, ссылка привязывает.
    #[test]
    fn attachments_linked_to_matches_link_not_bare_id() {
        let atts = vec![
            crate::api::AttachmentRow {
                id: "aaa-111".into(),
                filename: "a.png".into(),
                content_type: "image/png".into(),
                size: Some(1),
                comment_id: None,
                created_ms: 0,
            },
            crate::api::AttachmentRow {
                id: "bbb-222".into(),
                filename: "b.log".into(),
                content_type: "text/plain".into(),
                size: Some(2),
                comment_id: Some(1),
                created_ms: 0,
            },
        ];
        let md = "текст ![a.png](/attachments/aaa-111) и просто упоминание bbb-222";
        let linked = attachments_linked_to(&atts, md);
        assert_eq!(linked.len(), 1, "привязан только по ссылке: {linked:?}");
        assert_eq!(linked[0].id, "aaa-111");
        assert!(attachments_linked_to(&atts, "пустой текст").is_empty());
    }

    #[test]
    fn format_size_scales() {
        assert_eq!(format_size(512), "512 Б");
        assert_eq!(format_size(2048), "2.0 КБ");
        assert_eq!(format_size(3 * 1024 * 1024 / 2), "1.5 МБ");
    }

    #[test]
    fn target_keys_roundtrip() {
        for t in [
            AttachTarget::Comment,
            AttachTarget::NewStatement,
            AttachTarget::NewResult,
            AttachTarget::GoalBody,
            AttachTarget::CronBody,
            AttachTarget::Reason,
        ] {
            assert_eq!(AttachTarget::from_key(t.field_key()), Some(t));
        }
        assert_eq!(AttachTarget::from_key("nope"), None);
    }
}
