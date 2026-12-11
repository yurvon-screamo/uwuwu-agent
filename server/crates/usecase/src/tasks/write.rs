//! Write-юзкейсы задач: create/edit/claim/comment/close/body.
//! Канон cli: тайтл уникален на доске, create идемпотентен по тайтлу,
//! fm ≡ поля (двойная запись держится портом), комменты — issue comments.

use crate::error::{UsecaseError, UsecaseResult};
use crate::naming;
use crate::ports::{
    Clock, CommentRef, IssueFieldStore, PostedComment, StatusDelivery, TaskBoardRepo,
    TickStateStore,
};
use crate::tasks::embedded_card;
use crate::tasks::md_section;
use async_trait::async_trait;
use std::sync::Arc;
use uwuwu_domain::{Depth, ReviewVerdict, Slot, Status, Task, TaskType};

/// Параметры создания задачи (канон create: Analys + дефолты, #1135).
#[derive(Debug, Clone, Default)]
pub struct NewTask {
    pub title: String,
    pub body_md: String,
    /// Тип задачи; None — дефолт feature (канон).
    pub kind: Option<TaskType>,
    pub priority: String,
    /// Сложность задачи (#1689): пустая строка означает дефолт regular,
    /// который пишется на носитель явно (как automerge).
    pub complexity: String,
    /// Автомерж: мерж PR при входе в Review, строка остаётся в Review (#1232).
    /// Дефолт true — пишется на носитель явно (create-письмо, не умолчание чтения).
    pub automerge: bool,
    /// direct-класс (#1357): прямое поручение владельца — строка рождается
    /// сразу в In Progress (поля разбора create пишет явно), финализируется
    /// агентом в Review. Create-only: task_edit флаг не принимает.
    pub direct: bool,
    /// Глубина пайпа (#2163): Full / Lite / Fast. None — аргумент не
    /// передан, ячейка Depth не пишется (пустая = Полный по правилу
    /// чтения). На create не-Full глубина несовместима с direct и
    /// draft. На существующей строке глубина правится task_edit
    /// (depth в TaskPatch) — пересоздание строки не нужно.
    pub depth: Option<Depth>,
    /// draft-класс (#1922): черновик агента; строка рождается в Draft —
    /// вне пайплайна, подъём в Analys/Todo/In Progress только со словом
    /// владельца (owner_answer на task_edit). Create-only, immutable.
    /// Взаимоисключающ с direct и не-Полной глубиной.
    pub draft: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionAction {
    /// Секция заменена на месте.
    Replaced,
    /// Секции не было (пин h2) — добавлена в конец.
    Appended,
}

/// Квитанция записи тела: хэш и размер тела как записано (fm-граница
/// применена). body_hash — токен свежести последующих секционных правок.
/// Честная квитанция (#1331): verified=true — тело перечитано с носителя,
/// hash/size от прочитанного; verified=false — носитель не прочитан
/// (деградация контрольного чтения), hash/size от отправленного тела.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyWriteReceipt {
    pub body_hash: String,
    pub body_size: usize,
    pub verified: bool,
}

/// Квитанция edit (#1437): статусная запись несёт исход подтверждения
/// носителем — текст ответа MCP task_edit строится из неё, не из факта
/// отсутствия ошибки (echo мутации и серверные кеши доказательством
/// не служат, инстансы 19–20.11).
#[derive(Debug, Clone)]
pub struct EditReceipt {
    /// Some — патч нёс статус, исход подтверждения носителем.
    pub status: Option<StatusDelivery>,
    /// #1619: ответ был передан, но строка уже не была в Needs attention —
    /// ключ проигнорирован, квитанция обязана сказать это явно.
    pub owner_answer_ignored: bool,
    /// #1967: вердикт передан на статус, на котором строка уже была —
    /// перехода не было, квитанция обязана назвать это, а не «updated».
    pub verdict_without_transition: bool,
}

/// Квитанция секционной правки (#1152): исход + тело после записи.
/// Полное тело не возвращается — сознательное сужение: возврат больших
/// тел убивал бы экономию секционного пути; порча ловится точечным
/// перечитыванием task_get по подозрению. Длины было/стало по телу и по
/// секции — контракт #1409: сверка без второго GET.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionEditReport {
    pub action: SectionAction,
    /// снятые одноимённые дубли на уровне пина (хилинг) — из старого тела.
    pub duplicates_removed: usize,
    /// ведущие копии заголовка, снятые из переданного `content` до записи,
    /// — другая величина, в квитанции называется отдельно.
    pub leading_headings_stripped: usize,
    /// контент секции был пуст — секция очищена (заголовок жив).
    pub cleared: bool,
    /// размер тела до записи, байт.
    pub body_was: usize,
    /// размер тела после записи, байт.
    pub body_size: usize,
    /// размер контента секции до записи, байт (0 — append).
    pub section_was: usize,
    /// размер контента секции после записи, байт (0 — очистка).
    pub section_now: usize,
    /// запись прошла через confirm гарда сжатия (осознанное сокращение).
    pub confirmed: bool,
    /// FNV-1a 64 тела после записи (как записано в GitHub).
    pub body_hash: String,
    /// тело перечитано с носителя после записи (честная квитанция #1331).
    pub verified: bool,
}

/// Квитанция создания (#2270): номер, итоговая стадия и URL issue —
/// машинный объект тула, агент не достаёт номер регексом по тексту.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateReceipt {
    pub number: u64,
    pub status: Status,
    /// html_url issue хаба; None — адаптер URL не сообщает.
    pub url: Option<String>,
}

#[async_trait]
pub trait TaskWriter: Send + Sync {
    /// Создание: Analys (create-дефолт #1135), лейбл proj:<project>,
    /// fm-скелет; дубль тайтла — ошибка.
    async fn create(&self, project: &str, spec: NewTask) -> UsecaseResult<CreateReceipt>;
    /// Правка: статус/ветка/PR/приоритет/тайтл/тип (статус — поле доски,
    /// ветка/PR/приоритет — нативные поля issue, тип — нативный issue
    /// Type #1271, тайтл — rename). Статусная запись возвращает честную
    /// квитанцию подтверждения носителем (#1437).
    async fn edit(
        &self,
        project: &str,
        number: u64,
        patch: TaskPatch,
    ) -> UsecaseResult<EditReceipt>;
    /// Заявка сессии в слот (dev — по умолчанию).
    async fn claim(&self, number: u64, session: &str, slot: Option<Slot>) -> UsecaseResult<()>;
    /// Коммент (reply — цитатный якорь); квитанция несёт три
    /// идентичности поста (#2270).
    async fn comment(
        &self,
        number: u64,
        text: &str,
        reply_to: Option<&str>,
    ) -> UsecaseResult<PostedComment>;
    /// Закрытие: Status=Done + issue closed (reason: completed|not_planned).
    /// Доска строки резолвится по всему конфигу (мультиборд, #1135).
    async fn close(&self, number: u64, not_planned: bool) -> UsecaseResult<()>;
    /// Полная замена тела (fm и дисплей-шапка task_get на границе
    /// срезаются — тела без fm, поля нативные и от тела не зависят);
    /// возвращает честную квитанцию: контрольное чтение носителя после
    /// записи (#1331) — hash/size от прочитанного, либо verified=false.
    /// None — параметр body отсутствует: громкий отказ с длиной текущего
    /// тела и рецептом хода (гард пустой записи #1572); явная пустая
    /// строка — осознанная очистка носителя.
    async fn set_body(
        &self,
        project: &str,
        number: u64,
        body_md: Option<&str>,
    ) -> UsecaseResult<BodyWriteReceipt>;
    /// Секционная правка тела (#1152): агент передаёт дельту секции, сервер
    /// собирает тело сам — большое тело не гоняется через контекст агента.
    /// Свежесть: base_hash (body_hash из fm task_get/квитанции) против
    /// текущего тела; мимо — громкий отказ с актуальным хэшем, записи нет
    /// (lost-update вместо молчаливого затирания; TOCTOU-окно сверка→PATCH
    /// неустранимо на GitHub Issues API — гран владельца). content None —
    /// громкий отказ с мерой секции (гард пустой записи #1572); явная
    /// пустая строка — осознанная очистка секции. Радикальное сжатие —
    /// отказ, осознанное сокращение — confirm (#1409).
    async fn set_body_section(
        &self,
        project: &str,
        number: u64,
        write: SectionWrite<'_>,
    ) -> UsecaseResult<SectionEditReport>;
}

/// Payload секционной записи: дельта + свежесть + осознанное преодоление
/// гарда сжатия (#1572). Один семантический юнит — сигнатура юзкейса
/// остаётся плоской (identity → payload → квитанция).
#[derive(Debug, Clone, Copy)]
pub struct SectionWrite<'a> {
    /// заголовок секции; ATX-префикс пинит уровень.
    pub section: &'a str,
    /// новый контент секции; None — запись без контента (гард #1572),
    /// Some("") — осознанная очистка.
    pub content: Option<&'a str>,
    /// body_hash тела на момент чтения (fm task_get / квитанция).
    pub base_hash: &'a str,
    /// осознанное проведение радикального сжатия (#1409).
    pub confirm: bool,
}

/// Чтение current для канон-гарда edit(): кеш-вид (wt/items — fast
/// path, fresh-рид не оплачен) или свежий носитель (рид уже
/// выполнен: идемпотентная ветка #1437, нечитаемый кеш-вид —
/// Low дельта-раунда #1615). Различие несёт квоту гарда: Fresh не
/// доплачивает повторный GraphQL-рид на отказной ветке.
enum GuardView {
    /// кеш-вид носителя; может отстать от носителя (REST items-индекс
    /// пере-фетчится в wt-окне и при лаге листа несёт до-записный
    /// статус минуты — инстанс #1612)
    Cached(Status),
    /// свежий носитель; повторная fresh-сверка не нужна
    Fresh(Status),
}

/// Option<Status> с носителя → верифицируемый current гарда: строки
/// нет и значение непарсящееся — громкие отказы (контракт #1235/#1236),
/// запись без верифицированного current запрещена. Оба чтения гарда —
/// wt и свежее (#1437) — отвечают одной семантикой.
fn verifiable_current(board: &str, number: u64, status: Option<Status>) -> UsecaseResult<Status> {
    match status {
        None => Err(UsecaseError::Board(format!(
            "row #{number} is not on board «{board}» (no status on the carrier)"
        ))),
        Some(Status::Empty) => Err(UsecaseError::Board(format!(
            "the carrier status of #{number} is unreadable — writing without a verified \
             current is forbidden (the class of the triaged bug #1235), owner's triage"
        ))),
        Some(current) => Ok(current),
    }
}

/// Триггер свежего чтения носителя в ветке Cached канон-гарда (#2325,
/// вариант А): ответ владельца передан (непуст после trim) ИЛИ цель
/// owner-word-способна — возврат из Needs attention в стадию-источник
/// (`can_resume_after_answer`) или подъём драфта в Todo. Чистый предикат
/// вынесен из `guard_canon`, чтобы не наращивать ветвления в самой
/// нагруженной функции файла (qlty function-complexity, ревью #2325).
fn owner_word_fresh_trigger(to: Status, owner_answer: Option<&str>) -> bool {
    let answered = owner_answer.is_some_and(|answer| !answer.trim().is_empty());
    answered || uwuwu_domain::Status::can_resume_after_answer(to) || to == Status::Todo
}

/// Событие отставания кеш-вида гарда (#1615/#2325): только при реальном
/// расхождении свежего носителя и кеша — совпавший owner-word переход
/// платит рид молча, иначе сигнал класса #1612 утонет в шуме.
fn warn_guard_stale_cache(number: u64, cached: Status, fresh: Status) {
    if fresh != cached {
        tracing::warn!(
            event = "board.guard_stale_cache",
            number,
            cached = %naming::status_name(cached),
            fresh = %naming::status_name(fresh),
            "Кеш-вид гарда отстал от носителя — переход проведён по свежему чтению (#1615/#2325)"
        );
    }
}

/// Точечная правка ячеек: None — не трогаем.
#[derive(Debug, Clone, Default)]
pub struct TaskPatch {
    pub status: Option<Status>,
    pub branch: Option<String>,
    pub pr: Option<String>,
    pub priority: Option<String>,
    /// Сложность задачи (#1689): None — не трогать.
    pub complexity: Option<String>,
    pub title: Option<String>,
    /// Автомерж on/off (#1232): до-пометка старых строк, выключение.
    pub automerge: Option<bool>,
    /// Глубина пайпа на существующей строке (#2163, было fact_track
    /// #1989): Full/Lite/Fast без пересоздания. None — не трогать.
    pub depth: Option<Depth>,
    /// direct on/off на существующей строке: перевод в прямой пайп или
    /// обратно без пересоздания; None — не трогать. Классы взаимоисключающи.
    pub direct: Option<bool>,
    /// Тип задачи (#1271): нативный issue Type, PATCH {"type": имя}.
    /// None — не трогать (снос значения патчем не предусмотрен).
    pub kind: Option<TaskType>,
    /// Дословный ответ владельца (#1619): разрешает возврат из Needs
    /// attention в стадию-источник. Сам по себе не мутация.
    pub owner_answer: Option<String>,
    /// Структурированный вердикт ревьювера на статусном переходе (#1837):
    /// легален только парой со status (presentation отказывает громко);
    /// write-path применяет инвариант отложенного вердикта.
    pub verdict: Option<ReviewVerdict>,
}

impl TaskPatch {
    /// Патч без полей менять нечего — presentation отказывает громко.
    pub fn is_empty(&self) -> bool {
        matches!(
            self,
            Self {
                status: None,
                branch: None,
                pr: None,
                priority: None,
                complexity: None,
                title: None,
                automerge: None,
                depth: None,
                direct: None,
                kind: None,
                owner_answer: None,
                verdict: None,
            }
        )
    }
}

pub struct TaskWriteUseCase {
    pub board: Arc<dyn TaskBoardRepo>,
    /// Нативные поля issue (ветка/PR/приоритет/сессии).
    pub fields: Arc<dyn IssueFieldStore>,
    /// карта проект → доска (мультипроектный конфиг).
    pub boards: Vec<(String, String)>,
    /// Штамп времени для реестра серверных постов (GC по возрасту).
    pub clock: Arc<dyn Clock>,
    /// Реестр «своих» комментов (self-эхо-фильтр #1204): MCP-посты маркируются.
    pub state: Arc<dyn TickStateStore>,
}

/// Вход отказа канона (#1933, #2163): свежий носитель, кеш-вид, целевой
/// статус и глубина строки. Value-объект вместо шести параметров — qlty-порог.
struct CanonReject<'a> {
    number: u64,
    fresh: Status,
    cached: Option<Status>,
    to: Status,
    owner_answer: Option<&'a str>,
    /// Глубина строки: укороченная закрывает тест-контур, отказ называет
    /// рецепт ребра.
    depth: Depth,
}

impl TaskWriteUseCase {
    fn board_of(&self, project: &str) -> String {
        self.boards
            .iter()
            .find(|(p, _)| p == project)
            .map(|(_, b)| b.clone())
            .unwrap_or_default()
    }
}

impl TaskWriteUseCase {
    /// Коммент с квитанцией id: тот же write-путь, что `comment`, но
    /// идентификатор возвращается — адресованным комментам (#2007)
    /// нужен якорь записи вопроса/ответа. Пустой id носителя — fail-open
    /// как у `comment` (маркировка невозможна, пост принят).
    pub async fn comment_verified(
        &self,
        number: u64,
        text: &str,
        reply_to: Option<&str>,
    ) -> UsecaseResult<PostedComment> {
        let (posted, stale) = self
            .comment_verified_stateful(number, text, reply_to)
            .await?;
        if stale {
            return Err(stale_comment_error(number));
        }
        Ok(posted)
    }

    /// Как `comment_verified`, но исход `Stale` не отказ: id поста известен,
    /// и вызывающий (вопросы #2007) обязан его сохранить — иначе коммент
    /// лежит в карточке неадресованным и будит держателя, а запись теряется.
    /// Возвращает (PostedComment, stale): stale = носитель пост не подтвердил.
    /// Сверка доставки — прежняя, по node_id (верификация не меняется #2270).
    pub async fn comment_verified_stateful(
        &self,
        number: u64,
        text: &str,
        reply_to: Option<&str>,
    ) -> UsecaseResult<(PostedComment, bool)> {
        if text.trim().is_empty() {
            return Err(UsecaseError::Board("the comment is empty".into()));
        }
        // #2114: комментарий — штатный носитель вложений (скрины отчётов
        // через blob_put). Гард стоит в общей точке comment-путей: comment,
        // comment_verified и comment_verified_stateful (#2007) — до поста.
        crate::attachment_guard::guard(text)?;
        // reply_to по database_id (#2270): числовой якорь резолвится в
        // цитату комментария ленты; незнакомый номер — громкий отказ,
        // а не цитата самого номера. Нечисловой якорь — литеральная
        // цитата как прежде (внутренние якоря вопросов нечисловы).
        let resolved_anchor = match reply_to {
            Some(raw) if raw.trim().parse::<u64>().is_ok() => {
                let wanted: u64 = raw.trim().parse().expect("parsed above");
                let feed = self.board.latest_comments(number).await?;
                let found = feed
                    .iter()
                    .find(|c| c.database_id == Some(wanted))
                    .ok_or_else(|| {
                        UsecaseError::Board(format!(
                            "comment #{number}: reply_to {wanted} — no comment with that \
                             database_id in the visible feed; re-read task_get and pass a \
                             shown comment_id (or a literal quote anchor)"
                        ))
                    })?;
                let first_line = found
                    .body
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .unwrap_or_default()
                    .chars()
                    .take(200)
                    .collect::<String>();
                Some(first_line)
            }
            other => other.map(str::to_string),
        };
        let body = match &resolved_anchor {
            Some(anchor) => format!("> {anchor}\n\n{text}"),
            None => text.to_string(),
        };
        let posted = self.board.post_comment(number, &body).await?;
        let id = posted.node_id.clone();
        // Пустой id — нестандартный ответ носителя: маркировка и
        // контрольное чтение невозможны, fail-open (возможна разовая
        // эхо-будка) — поведение маркировки сохранено (#1204).
        if id.is_empty() {
            tracing::warn!(
                event = "write.delivery_unverified",
                kind = "comment",
                number,
                "node_id пуст — верификация доставки невозможна (fail-open)"
            );
            return Ok((posted, false));
        }
        // Контрольное чтение ленты: коммент присутствует = факт доставки.
        let repo = self.board.clone();
        let needle = id.clone();
        match verify_carrier(
            self.clock.as_ref(),
            move || {
                let repo = repo.clone();
                async move { repo.latest_comments(number).await }
            },
            move |cs: &Vec<CommentRef>| cs.iter().any(|c| c.id == needle),
        )
        .await
        {
            Delivery::Verified(_) => {
                self.state.mark_own_comment(&id, self.clock.now_ms());
                Ok((posted, false))
            }
            Delivery::Stale => {
                tracing::error!(
                    event = "write.delivery_mismatch",
                    kind = "comment",
                    number,
                    "Пост коммента не подтвердился чтением ленты носителя"
                );
                Ok((posted, true))
            }
            Delivery::Blind => {
                tracing::warn!(
                    event = "write.delivery_unverified",
                    kind = "comment",
                    number,
                    "Чтение ленты носителя не удалось — мутация принята, маркировка сохранена"
                );
                self.state.mark_own_comment(&id, self.clock.now_ms());
                Ok((posted, false))
            }
        }
    }
}

fn stale_comment_error(number: u64) -> UsecaseError {
    UsecaseError::Board(format!(
        "comment #{number}: the post was not confirmed by reading the carrier feed — \
         do not retry blindly (duplicate risk), verify via task_get"
    ))
}

impl TaskWriteUseCase {
    fn dup_check(&self, rows: &[Task], title: &str) -> UsecaseResult<()> {
        if rows.iter().any(|t| t.title() == title) {
            return Err(UsecaseError::Board(format!(
                "title «{title}» already exists on the board — duplicates forbidden"
            )));
        }
        Ok(())
    }

    /// Гейт полноты обязательных полей на выходе из Analys (#1280).
    /// Эффективное значение = патч, иначе носитель (одно-вызовное
    /// «заполни и перейди» легально); мусорный приоритет (не
    /// high/medium/low) = пустота — не явное решение. Отказ с перечнем
    /// возвращает строку на дозаполнение: не стоп-кран, владельца
    /// не спрашивает (ADR-074).
    async fn ensure_analys_exit_complete(
        &self,
        number: u64,
        patch: &TaskPatch,
    ) -> UsecaseResult<()> {
        // патч несёт оба значения и приоритет распознан — носитель не
        // читается: результат гейта известен, GitHub round-trip не нужен
        // (Low ревью #1280). Мусорный патч-приоритет ранний выход не
        // получает — идёт через общую ветку и отклоняется как пустота
        // (Common ревью-раунда 2: семантика гейта не зависит от формы
        // вызова; иначе «urgent» с automerge просачивался бы на носитель,
        // CUP ранжировал бы его ниже low)
        if let (Some(raw), Some(_)) = (patch.priority.as_deref(), patch.automerge) {
            if naming::parse_priority(raw) != uwuwu_domain::Priority::Empty {
                return Ok(());
            }
        }
        let carrier = self.fields.load(number).await?;
        let priority = match patch.priority.as_deref() {
            Some(raw) => naming::parse_priority(raw),
            None => carrier
                .get(naming::F_PRIORITY)
                .map(|raw| naming::parse_priority(raw))
                .unwrap_or(uwuwu_domain::Priority::Empty),
        };
        let mut empty: Vec<&str> = Vec::new();
        if priority == uwuwu_domain::Priority::Empty {
            empty.push(naming::F_PRIORITY);
        }
        let automerge_explicit =
            patch.automerge.is_some() || carrier.contains_key(naming::F_AUTOMERGE);
        if !automerge_explicit {
            empty.push(naming::F_AUTOMERGE);
        }
        if empty.is_empty() {
            return Ok(());
        }
        Err(UsecaseError::Board(format!(
            "Analys exit #{number}: required fields not set — {}; \
             fill them in (task_edit priority / automerge) and retry the transition",
            empty.join(", ")
        )))
    }
}

#[async_trait]
impl TaskWriter for TaskWriteUseCase {
    async fn create(&self, project: &str, spec: NewTask) -> UsecaseResult<CreateReceipt> {
        if spec.title.trim().is_empty() {
            return Err(UsecaseError::Board("title is empty".into()));
        }
        // #2114: заявленное вложение без URL — отказ до чтения доски и
        // create_issue (строки нет, рецепт в тексте отказа).
        crate::attachment_guard::guard(&spec.body_md)?;
        // #2270 (п. 6): рендер тела — до любой сети; карточка в середине
        // тела отказывает здесь, а не уходит в create_issue.
        let rendered_body = render_create_body(&spec)?;
        let board = self.board_of(project);
        if board.is_empty() {
            return Err(UsecaseError::Board(format!(
                "project «{project}» is not in the config"
            )));
        }
        let rows = self.board.read_board(&board).await?;
        self.dup_check(&rows, spec.title.trim())?;
        // холодный ящик (#1293): закрытые строки покидают снапшот, и
        // снапшот-гард слепнет к старым тайтлам — точное равенство
        // добивается поиском issues (REST, вне GraphQL-бюджета):
        // инвариант «тайтл уникален» не сужается вместе с доской.
        // Транзиентный сбой поиска (Low-2 ревью) — fail-open с warn:
        // снапшот-гард остаётся первичным рубежом, create не валим
        let cold = match self.board.issues_with_title(spec.title.trim()).await {
            Ok(found) => found,
            Err(e) => {
                tracing::warn!(
                    event = "dup_check.search_failed",
                    title = %spec.title.trim(),
                    error = %e,
                    "the REST title search is unavailable — the cold guard is skipped (the primary snapshot guard already ran)"
                );
                Vec::new()
            }
        };
        if !cold.is_empty() {
            return Err(UsecaseError::Board(format!(
                "title «{}» is already taken by issue #{} — duplicates forbidden (the row is outside the snapshot: cold box)",
                spec.title.trim(),
                cold[0]
            )));
        }
        // Глубина (#2163) и классы строки — взаимоисключающие оси:
        // direct-строка идёт мимо всех стадий, укороченная глубина
        // закрывает тест-контур, draft вне пайплайна. Пары «draft × direct»
        // и «draft/direct × не-Полная глубина» — отказ громкий, носитель чист.
        let create_depth = spec.depth.unwrap_or_default();
        if spec.draft && spec.direct {
            return Err(UsecaseError::Board(
                "draft and direct are mutually exclusive — a row cannot be outside the pipeline and run the direct pipe at once".into(),
            ));
        }
        if spec.direct && create_depth.is_short() {
            return Err(UsecaseError::Board(
                "direct and a non-full depth are mutually exclusive — a direct row bypasses every stage, so its depth stays full".into(),
            ));
        }
        if spec.draft && create_depth.is_short() {
            return Err(UsecaseError::Board(
                "draft and a non-full depth are mutually exclusive — a draft is outside the pipeline and has no depth shorter than full".into(),
            ));
        }
        let number = self
            .board
            .create_issue(
                &board,
                project,
                spec.title.trim(),
                &rendered_body,
                Some(naming::task_type_native_name(
                    spec.kind.unwrap_or(uwuwu_domain::TaskType::Feature),
                )),
            )
            .await?;
        // тип уехал в теле POST create (нативный issue Type, #1271):
        // атомарно, дрейф между issue и полем невозможен; тихий дроп
        // без push-доступа ловит сверка эха на границе носителя
        // Приоритет/Complexity/Automerge/Direct/Depth — ячейки снапшота доски:
        // единая точка записи board-адаптера с кеш-гигиеной (#1258; add_to_board
        // инвалидирует ДО записи полей — окно кеша без полей закрывается
        // адаптером). Автомерж пишется всегда — состояние на носителе явно
        // (канон #1232); direct всегда (#1357: on/off, не умолчание
        // чтения), глубина — когда аргумент передан (пустая = Полный).
        let priority = if spec.priority.is_empty() {
            // direct-строке поля разбора пишет create (развилка 2 плана):
            // пустой priority → medium (дефолт владельца 13.11); обычная
            // create-строка — None (гейт выхода из Analys требует явности).
            // draft (#1922) тоже пишет medium: владелец может поднять его
            // сразу в In Progress мимо выхода из Analys — пустой priority
            // поставил бы строку последней в очереди CUP (review #585).
            if spec.direct || spec.draft {
                Some("medium")
            } else {
                None
            }
        } else {
            Some(spec.priority.as_str())
        };
        let complexity = if spec.complexity.is_empty() {
            Some(naming::complexity_name(uwuwu_domain::Complexity::Regular))
        } else {
            Some(spec.complexity.as_str())
        };
        self.board
            .set_board_cells(
                &board,
                number,
                priority,
                Some(spec.automerge),
                Some(spec.direct),
                spec.depth.map(naming::depth_name),
                complexity,
            )
            .await?;
        // direct (#1357): строка рождается в In Progress — фабрика по ней
        // не спавнит (decide гасит спавн-ветку), работу ведёт сессия
        // поручения. draft (#1922): строка уходит в Draft — вне пайплайна;
        // оба статуса ставятся после add_to_board-дефолта Analys, как и
        // в оригинальном direct-пути. Аналитик-гейт не ветвится: это не
        // edit-переход из Analys; окно Analys — запросы одного usecase-вызова.
        let status = if spec.draft {
            self.board.set_status(&board, number, Status::Draft).await?;
            Status::Draft
        } else if spec.direct {
            self.board
                .set_status(&board, number, Status::InProgress)
                .await?;
            Status::InProgress
        } else {
            Status::Analys
        };
        Ok(CreateReceipt {
            number,
            status,
            url: self.board.issue_html_url(number).await,
        })
    }

    async fn edit(
        &self,
        project: &str,
        number: u64,
        patch: TaskPatch,
    ) -> UsecaseResult<EditReceipt> {
        let board = self.board_of(project);
        if board.is_empty() {
            return Err(UsecaseError::Board(format!(
                "project «{project}» is not in the config"
            )));
        }
        let need_rows = patch.title.is_some();
        self.guard_patch_preconditions(&board, number, &patch)
            .await?;
        let rows = if need_rows {
            self.board.read_board(&board).await?
        } else {
            Vec::new()
        };
        // Ожидания контрольного чтения носителя (честная квитанция #1331):
        // после всех записей один read_issue сверяет всё изменённое.
        let mut want_title: Option<String> = None;
        let mut want_branch: Option<String> = None;
        let mut want_pr: Option<String> = None;
        let mut want_priority: Option<String> = None;
        let mut want_automerge: Option<bool> = None;
        let mut want_complexity: Option<String> = None;
        let mut status_delivery: Option<StatusDelivery> = None;
        let mut owner_answer_ignored = false;
        let mut verdict_without_transition = false;
        if let Some(status) = patch.status {
            let answer = patch.owner_answer.as_deref();
            let (current, answer_used) = self
                .guard_canon(&board, number, status, answer, &patch)
                .await?;
            owner_answer_ignored = answer.is_some() && !answer_used;
            verdict_without_transition = patch.verdict.is_some() && current == status;
            // Гейт полноты полей на выходе из Analys (#1280): волна
            // аналитики обязана выпускать строки с явными Приоритетом
            // и Automerge — решение разбора, не пустота носителя.
            // Идемпотентная переустановка (current == status) — тоже выход
            // из Analys под гейтом; снос (Deleted) мимо — task_close
            // дубликатов полей не требует.
            if current == Status::Analys && status != Status::Deleted {
                self.ensure_analys_exit_complete(number, &patch).await?;
            }
            tracing::info!(
                event = "board.status_transition",
                number,
                from = %naming::status_name(current),
                to = %naming::status_name(status),
                "Гард канона пропустил переход"
            );
            status_delivery = Some(self.board.set_status(&board, number, status).await?);
            // Инвариант отложенного вердикта (#1837): статусная запись
            // с вердиктом записывает/перезаписывает его, без вердикта —
            // стирает; отложенный вердикт всегда описывает последнюю
            // статусную запись строки.
            self.state.set_review_verdict(&board, number, patch.verdict);
        }
        if let Some(title) = &patch.title {
            if rows
                .iter()
                .any(|t| t.number() != number && t.title() == title)
            {
                return Err(UsecaseError::Board(format!(
                    "title «{title}» is already taken by another row"
                )));
            }
            // холодный ящик (#1293, Low дельта-раунда 2): rename-гард
            // сверяется и с закрытыми вне снапшота строками — инвариант
            // «тайтл уникален» единый с create (issues_with_title, REST);
            // сбой поиска — fail-open (первичный снапшот-гард отработал)
            let cold = match self.board.issues_with_title(title).await {
                Ok(found) => found,
                Err(e) => {
                    tracing::warn!(
                        event = "dup_check.search_failed",
                        title = %title,
                        error = %e,
                        "the REST title search is unavailable during rename — the cold guard is skipped"
                    );
                    Vec::new()
                }
            };
            if let Some(other) = cold.iter().find(|n| **n != number) {
                return Err(UsecaseError::Board(format!(
                    "title «{title}» is already taken by issue #{other} — duplicates forbidden (the row is outside the snapshot: cold box)"
                )));
            }
            self.board.rename_issue(number, title).await?;
            want_title = Some(title.clone());
        }
        // ветка/PR — нативные поля issue (в снапшоте не живут)
        let mut field_patch: Vec<(&str, Option<String>)> = Vec::new();
        if let Some(b) = &patch.branch {
            let name = uwuwu_domain::BranchName::parse(b).ok_or_else(|| {
                UsecaseError::Board(format!("branch «{b}» is invalid (spaces/glob characters)"))
            })?;
            field_patch.push(("Branch", Some(name.as_str().to_string())));
            want_branch = Some(name.as_str().to_string());
        }
        if let Some(p) = &patch.pr {
            let url = uwuwu_domain::PrUrl::parse(p)
                .ok_or_else(|| UsecaseError::Board(format!("PR «{p}» is not an http(s) URL")))?;
            field_patch.push(("PR", Some(url.as_str().to_string())));
            want_pr = Some(url.as_str().to_string());
        }
        if !field_patch.is_empty() {
            self.fields.store(number, &field_patch).await?;
        }
        // Приоритет/Automerge/Depth/Direct/Complexity — ячейки снапшота
        // доски: единая точка записи board-адаптера с кеш-гигиеной
        // (read-your-writes #1258); мимо неё значения протухали в снапшоте
        // до TTL (проба на проде 18.11). Глубина на edit (#2163) пишется
        // тем же портом, что и на create — ячейка Depth и кеш снапшота не
        // расходятся.
        if patch.priority.is_some()
            || patch.automerge.is_some()
            || patch.depth.is_some()
            || patch.direct.is_some()
            || patch.complexity.is_some()
        {
            self.board
                .set_board_cells(
                    &board,
                    number,
                    patch.priority.as_deref(),
                    patch.automerge,
                    patch.direct,
                    patch.depth.map(naming::depth_name),
                    patch.complexity.as_deref(),
                )
                .await?;
            want_priority = patch.priority.clone();
            want_automerge = patch.automerge;
            want_complexity = patch.complexity.clone();
        }
        // тип — нативный issue Type (#1271): PATCH {"type": имя}, мимо
        // снапшота доски; контрольное чтение ниже сверяет парс носителя
        let mut want_kind: Option<uwuwu_domain::TaskType> = None;
        if let Some(kind) = patch.kind {
            self.board
                .set_issue_type(number, naming::task_type_native_name(kind))
                .await?;
            want_kind = Some(kind);
        }
        self.verify_edit_delivery(
            &board,
            number,
            EditExpectations {
                title: want_title,
                branch: want_branch,
                pr: want_pr,
                priority: want_priority,
                automerge: want_automerge,
                depth: patch.depth,
                direct: patch.direct,
                complexity: want_complexity,
                kind: want_kind,
            },
        )
        .await?;
        Ok(EditReceipt {
            status: status_delivery,
            owner_answer_ignored,
            verdict_without_transition,
        })
    }

    async fn claim(&self, number: u64, session: &str, slot: Option<Slot>) -> UsecaseResult<()> {
        let resolved = slot.unwrap_or(uwuwu_domain::Slot::Dev);
        self.board.set_session("", number, resolved, session).await
    }

    async fn comment(
        &self,
        number: u64,
        text: &str,
        reply_to: Option<&str>,
    ) -> UsecaseResult<PostedComment> {
        self.comment_verified(number, text, reply_to).await
    }

    async fn close(&self, number: u64, not_planned: bool) -> UsecaseResult<()> {
        // доска строки резолвится по всему конфигу (мультиборд, #1135):
        // вердикт аналитика «дубль/мусор → close» обязан работать на любой
        // доске волны, не только на первой (пин живого прогона).
        // Поиск — row_exists (носитель), не read_board (#1236): close
        // не тянет GraphQL-снапшот при исчерпанном GraphQL-бакете.
        // Предикат присутствия строки, не читаемости статуса (ревью 1
        // Common-2): строка без Status-поля/в лаге закрывается как прежде.
        for (_, board) in &self.boards {
            if self.board.row_exists(board, number).await? {
                self.board.set_status(board, number, Status::Done).await?;
                return self.board.close_issue_ext(number, not_planned).await;
            }
        }
        Err(UsecaseError::Board(format!(
            "row #{number} is not on the configured boards"
        )))
    }

    async fn set_body(
        &self,
        project: &str,
        number: u64,
        body_md: Option<&str>,
    ) -> UsecaseResult<BodyWriteReceipt> {
        let board = self.board_of(project);
        // project вне конфига — громкий отказ (паритет task_body_section):
        // мусорный project не пишет «мимо доски» молча (ревью #1331 Low)
        if board.is_empty() {
            return Err(UsecaseError::Board(format!(
                "project «{project}» is not in the config"
            )));
        }
        // Гард пустой записи (#1572, сценарий 1): «параметр отсутствует» ≠
        // «явно пустая строка» (Option vs Some("")) — мутация без контента
        // молча стирала носитель (инстансы tool-project #31, 22–23.11: босый
        // «empty body» дважды прочитан знающим агентом как успех). Отказ
        // несёт длину текущего тела и рецепт хода (ADR-065: отказ с
        // рецептом вместо тихой деградации); явная пустая строка —
        // осознанная очистка (транспорт доносит её присутствующим
        // значением — живая проба 24.11, task_clean ack:"").
        let Some(input) = body_md else {
            let current = self.board.read_issue(&board, number).await?;
            return Err(UsecaseError::Board(format!(
                "body of #{number}: write refused — the `body` parameter is absent or not a \
                 string; task_body REPLACES the whole carrier body (write, not read; current \
                 body: {} bytes). Read the body via task_get; to clear deliberately pass \
                 body: \"\"",
                current.body.len()
            )));
        };
        // явная пустая/whitespace строка — осознанная очистка (до стрипа:
        // whitespace не даёт эффективного контента и не маскирует мусор);
        // пишется пустое тело, whitespace-мусор носителем не становится
        let explicit_clear = input.trim().is_empty();
        // инвариант на границе: тело без fm и без дисплей-шапки task_get
        // (агенты могут копировать старый канон — сервер держит «fm снесён»
        // сам, #1151; fm-стек инцидента #1331)
        // Срез обёрток и гард композитной карточки собраны в `embedded_card`:
        // здесь один вызов. Для `task_body_section` вводом служит собранное
        // тело, поэтому номер строки в отказе указывает на строку собранного
        // тела, а не на строку переданной дельты (замечание Low ревью).
        let clean: String = if explicit_clear {
            String::new()
        } else {
            embedded_card::clean(input, number)?
        };
        // Гард пустой записи судит по ЭФФЕКТИВНОМУ контенту — тому, что
        // уйдёт в replace_body (ревью #1572 Common-1): fm-блок или шапка
        // task_get непусты как строка, но strip срезает их в пустоту —
        // иначе стирание носителя под квитанцию «replaced; 0 bytes». Такой
        // вход — не осознанная очистка, а ошибка копирования: отказ с
        // рецептом (ADR-065), очистка — только явной пустой строкой
        // (задокументирована в дескрипторе, whitespace ей равна).
        if !explicit_clear && clean.trim().is_empty() {
            let current = self.board.read_issue(&board, number).await?;
            return Err(UsecaseError::Board(format!(
                "body of #{number}: write refused — the `body` parameter carries no effective \
                 content (only fm/task_get-header wrapping or a comments tail from a copied \
                 card, stripped on the boundary); \
                 task_body REPLACES the whole carrier body (write, not read; current body: \
                 {} bytes). Read the body via task_get; for a large body pass `body_blob` \
                 with a blob key; to clear deliberately pass body: \"\"",
                current.body.len()
            )));
        }
        // #2114: тот же гард на второй точке записи (и на секционной —
        // set_body_section собирает тело и зовёт set_body). Пустое тело
        // заявления вложения не несёт — явная очистка проходит.
        crate::attachment_guard::guard(&clean)?;
        self.board.replace_body(number, &clean).await?;
        // контрольное чтение носителя: квитанция = факт доставки (#1331)
        let repo = self.board.clone();
        let bd = board.clone();
        let expected = clean.to_string();
        // future владеет копиями захваченного — ссылки из тела FnMut-
        // замыкания не ускользают (lifetime-гард компилятора)
        match verify_carrier(
            self.clock.as_ref(),
            move || {
                let repo = repo.clone();
                let bd = bd.clone();
                async move { repo.read_issue(&bd, number).await }
            },
            move |v: &crate::ports::IssueView| v.body == expected,
        )
        .await
        {
            Delivery::Verified(view) => Ok(BodyWriteReceipt {
                body_hash: md_section::body_hash(&view.body),
                body_size: view.body.len(),
                verified: true,
            }),
            Delivery::Stale => {
                tracing::error!(
                    event = "write.delivery_mismatch",
                    kind = "body",
                    number,
                    "Запись тела не подтвердилась контрольным чтением носителя"
                );
                Err(UsecaseError::Board(format!(
                    "body #{number}: the write was not confirmed by reading the carrier — \
                     GitHub returns something other than what was written; do not retry blindly, verify via task_get"
                )))
            }
            Delivery::Blind => {
                tracing::warn!(
                    event = "write.delivery_unverified",
                    kind = "body",
                    number,
                    "Контрольное чтение носителя не удалось — квитанция от отправленного тела"
                );
                Ok(BodyWriteReceipt {
                    body_hash: md_section::body_hash(&clean),
                    body_size: clean.len(),
                    verified: false,
                })
            }
        }
    }

    async fn set_body_section(
        &self,
        project: &str,
        number: u64,
        write: SectionWrite<'_>,
    ) -> UsecaseResult<SectionEditReport> {
        let SectionWrite {
            section,
            content,
            base_hash,
            confirm,
        } = write;
        if section.trim().is_empty() {
            return Err(UsecaseError::Board(
                "the section is empty — provide the heading".into(),
            ));
        }
        if base_hash.trim().is_empty() {
            return Err(UsecaseError::Board(
                "base_hash is required (body_hash from the fm of task_get)".into(),
            ));
        }
        let board = self.board_of(project);
        if board.is_empty() {
            return Err(UsecaseError::Board(format!(
                "project «{project}» is not in the config"
            )));
        }
        let current = self.board.read_issue(&board, number).await?;
        let actual = md_section::body_hash(&current.body);
        if actual != base_hash {
            return Err(UsecaseError::Board(format!(
                "body of #{number} changed since the read (stale base_hash); \
                 current body_hash: {actual} — re-read task_get and retry"
            )));
        }
        // Гард пустой записи (#1572, сценарий 3): content отсутствует —
        // громкий отказ с мерой текущей секции и рецептом; тихая деградация
        // до очистки стирала секции под квитанции «cleared» (кластеры
        // 23–24.11: find/replace молча strip'нулись).
        let Some(content) = content else {
            let now = match md_section::section_content_len(&current.body, section) {
                Some(was) => format!(
                    "section «{section}» carries {was} bytes now (namesake duplicates \
                     included in the measure)"
                ),
                None => format!("section «{section}» is not in the body"),
            };
            return Err(UsecaseError::Board(format!(
                "section «{section}» of #{number}: write refused — the `content` parameter is \
                 absent or not a string; task_body_section REPLACES the section content \
                 (write, not read; {now}). Read via task_get; to clear deliberately pass \
                 content: \"\""
            )));
        };
        // Ведущая копия заголовка в content — штатный срез из task_get:
        // снимается до записи, счётчик идёт в квитанцию отдельно от дублей
        // старого тела (фасттрек #2157). Чужой ведущий заголовок — отказ
        // ещё до записи; эффективный контент — мера «стало» в квитанции.
        let (content, leading_headings_stripped) =
            md_section::strip_leading_section_heading(content, section)
                .map_err(UsecaseError::Board)?;
        // Ведущие копии уже сняты выше, счётчик живёт в квитанции; подготовленный
        // путь не снимает их второй раз — правило снятия работает в одной точке.
        let (next, edit) = md_section::replace_md_section_prepared(&current.body, section, content)
            .map_err(UsecaseError::Board)?;
        // Гард радикального сжатия (#1409-класс, #1572 срез 3): секционная
        // дельта не срезает треть носителя / большую секцию; ошибочный
        // короткий контент стирал отчёты (инстанс #1277, 19.11: 19К → 1).
        // Явная очистка (пустой/whitespace content) — осознанный акт, гард
        // не трогает (рецепт отказа полного task_body на неё опирается);
        // append растит тело — мера секции 0, оба плеча молчат.
        let body_was = current.body.len();
        let explicit_clear = content.trim().is_empty();
        let section_was = match edit {
            md_section::SectionEdit::Replaced {
                old_content_len, ..
            } => old_content_len,
            md_section::SectionEdit::Appended => 0,
        };
        // «стало» — той же мерой, что «было» (байты строк без переводов,
        // ревью #1572 Low): числа квитанции сопоставимы
        let section_now = md_section::section_content_metric(content);
        let confirmed = if explicit_clear {
            false
        } else {
            shrink_guard(
                section,
                number,
                ShrinkMeasures {
                    body_was,
                    body_now: next.len(),
                    section_was,
                    section_now,
                    confirm,
                },
            )?
        };
        let receipt = self.set_body(project, number, Some(&next)).await?;
        let (action, duplicates_removed) = match edit {
            md_section::SectionEdit::Replaced {
                duplicates_removed, ..
            } => (SectionAction::Replaced, duplicates_removed),
            md_section::SectionEdit::Appended => (SectionAction::Appended, 0),
        };
        Ok(SectionEditReport {
            cleared: action == SectionAction::Replaced && explicit_clear,
            action,
            duplicates_removed,
            leading_headings_stripped,
            body_was,
            body_size: receipt.body_size,
            section_was,
            section_now,
            confirmed,
            body_hash: receipt.body_hash,
            verified: receipt.verified,
        })
    }
}

/// Меры гарда сжатия: объёмы было/стало по телу и по секции + флаг
/// осознанного преодоления (#1409/#1572).
struct ShrinkMeasures {
    body_was: usize,
    body_now: usize,
    section_was: usize,
    section_now: usize,
    confirm: bool,
}

/// Гард радикального сжатия (#1409-класс, #1572 срез 3): Err — громкий
/// отказ с длинами было→стало и рецептом; Ok(true) — осознанное
/// сокращение проведено (confirm); Ok(false) — гард молчит (дельта в
/// норме, либо плечи не сработали: секция ниже пола, append). Причина
/// отказа называет фактическое плечо (ревью #1572 Low): правило тела и
/// правило 1 KiB-секции — разные правила, текст не путает.
fn shrink_guard(section: &str, number: u64, m: ShrinkMeasures) -> UsecaseResult<bool> {
    let body_shrunk = radical_shrink(m.body_was, m.body_now);
    let section_shrunk =
        m.section_was >= section_guard_floor() && radical_shrink(m.section_was, m.section_now);
    if !body_shrunk && !section_shrunk {
        return Ok(false);
    }
    if m.confirm {
        return Ok(true);
    }
    let reason = match (body_shrunk, section_shrunk) {
        (true, true) => {
            "the body lost a third of its size and a 1 KiB+ section was cut by \
                         70%+"
        }
        (true, false) => "the body lost a third of its size",
        (false, true) => "a 1 KiB+ section was cut by 70%+",
        (false, false) => unreachable!("заход в отказ без сработавшего плеча"),
    };
    Err(UsecaseError::Board(format!(
        "section edit «{section}» of #{number} refused: radical shrink ({reason}) — \
         body {} → {} bytes, section {} → {} bytes; check the content, deliberate shrink — \
         repeat with confirm: true",
        m.body_was, m.body_now, m.section_was, m.section_now
    )))
}

/// Порог радикального сжатия (#1409, развилка А): новое < 70% старого —
/// разовая секционная дельта не должна срезать треть носителя (инстанс
/// #1277: −40%); целочисленная арифметика вместо плавающей.
fn radical_shrink(old: usize, new: usize) -> bool {
    new * 10 < old * 7
}

/// Пол секции для секционного плеча гарда сжатия (#1572 срез 3): секции
/// меньше пола полностью редактируемы без confirm — короткая секция не
/// несёт потерь data-loss-класса, чистое соотношение стреляло бы по
/// каждой правке однострочника. Тело-плечо без пола: срез трети носителя
/// подозрителен при любом размере (одна константа #1409).
/// Значение — `[api] section_guard_floor` (uwuwu#1726).
fn section_guard_floor() -> usize {
    crate::runtime_values::section_guard_floor()
}

/// Контрольное чтение носителя после успешной мутации (честная квитанция
/// #1331, ADR-093): мутация отвечает успехом только как факт доставки.
/// В аномальных окнах носителя (18.44–18.52Z 18.11) эхо-PATCH проходило
/// при неприменившейся записи — контрольное чтение ловит то, что эхо
/// пропускает; сильнее на Issues API ничего нет (If-Match не поддерживается).
enum Delivery<T> {
    /// Носитель прочитан и содержит ожидаемое — факт доставки.
    Verified(T),
    /// Носитель читается, но ожидаемого нет ни в одной из попыток —
    /// фантом либо экстремальный лаг; квитанция громко отказывает
    /// (агенту: не ретраить слепо — сверить task_get).
    Stale,
    /// Носитель не прочитан ни разу (сеть, GraphQL-бэкофф) — верификация
    /// невозможна; квитанция строится от отправленного + warning
    /// (канон ADR-093: применённую мутацию не ретраят).
    Blind,
}

/// До `[api] verify_attempts` попыток чтения носителя с паузой
/// `[api] verify_pause_ms` между ними (прецедент verify_status): пауза
/// смягчает ложные Stale-отказы на секундном лаге видимости носителя —
/// минутные аномальные окна инцидента #1331 не покрываются ни паузой,
/// ни ретраями, но и не осложняются ими. Последняя попытка решает исход:
/// Ok-мимо — Stale, Err — Blind.
async fn verify_carrier<T, Fut, F, M>(clock: &dyn Clock, mut read: F, matches: M) -> Delivery<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, UsecaseError>>,
    M: Fn(&T) -> bool,
{
    let mut stale = false;
    let attempts = crate::runtime_values::verify_attempts();
    let pause_ms = crate::runtime_values::verify_pause_ms();
    for attempt in 0..attempts {
        if attempt > 0 {
            clock.sleep_ms(pause_ms);
        }
        match read().await {
            Ok(v) if matches(&v) => return Delivery::Verified(v),
            Ok(_) => stale = true,
            Err(_) => stale = false,
        }
    }
    if stale {
        Delivery::Stale
    } else {
        Delivery::Blind
    }
}

/// Хвост ленты комментов из полной копии карточки `task_get`.
///
/// Граница записи держит инвариант ADR-105: тело не несёт композит чтения.
/// Срез ограничен записями рендера, поэтому секции, дописанные после дампа,
/// остаются на месте. Возвращает владельца: префикс и сохранённый хвост
/// не образуют одного заимствованного среза.
pub(crate) fn strip_comments_tail(input: &str) -> String {
    let mut current = input.to_string();
    while let Some((from, to)) = comments_tail_cut(&current) {
        current = format!("{}{}", &current[..from], &current[to..]);
    }
    current
}

/// Строка открывает распознанную ленту task_get: маркер рендера карточки
/// с хотя бы одной записью ниже. Общий предикат среза (`comments_tail_cut`)
/// и гарда парности контента (`md_section::unclosed_fence_line`) — маркер
/// без записей остаётся в теле, и его фенсы — настоящий контент, а не хвост
/// (ревью #2156 Low); формат рендера задан в `api/tools.rs`.
pub(crate) fn comments_tail_starts_at(lines: &[&str], index: usize, fence: bool) -> bool {
    if fence {
        return false;
    }
    let Some(&line) = lines.get(index) else {
        return false;
    };
    if !line.starts_with("--- comments (latest") || !line.ends_with(") ---") {
        return false;
    }
    // та же проверка записи, что и `entry_starts_at` в срезе: разделитель
    // и штамп даты; без неё `comments_tail_end` возвращает None
    (index + 1..lines.len().saturating_sub(1))
        .any(|i| lines[i] == "---" && is_comment_stamp(lines[i + 1]))
}

/// Диапазон байт одной распознанной ленты: от пары переводов перед маркером
/// до конца последней записи (или до пустой строки перед H2).
fn comments_tail_cut(input: &str) -> Option<(usize, usize)> {
    let mut lines = Vec::new();
    let mut at = 0;
    for piece in input.split_inclusive('\n') {
        let body = piece.strip_suffix('\n').unwrap_or(piece);
        let body = body.strip_suffix('\r').unwrap_or(body);
        lines.push((at, body));
        at += piece.len();
    }
    let plain: Vec<&str> = lines.iter().map(|&(_, line)| line).collect();

    let mut fence = false;
    for index in 0..lines.len() {
        let (start, line) = lines[index];
        if comments_tail_starts_at(&plain, index, fence) {
            if let Some(end) = comments_tail_end(input.len(), &lines, index + 1) {
                let from = if input[..start].ends_with("\r\n\r\n") {
                    start - 4
                } else if input[..start].ends_with("\n\n") {
                    start - 2
                } else {
                    start
                };
                return Some((from, end));
            }
        }
        if md_section::toggles_fence(line) {
            fence = !fence;
        }
    }
    None
}

/// Конец ленты: последняя запись идёт до конца входа или до пустой строки
/// перед H2. Состояние блока кода не наследуется от предыдущего коммента.
fn comments_tail_end(len: usize, lines: &[(usize, &str)], from: usize) -> Option<usize> {
    let mut index = from;
    let mut found = false;
    while entry_starts_at(lines, index) {
        found = true;
        if let Some(end) = scan_entry(lines, index + 2) {
            return Some(end);
        }
        index += 2;
        while index < lines.len() && !entry_starts_at(lines, index) {
            index += 1;
        }
    }
    if found {
        Some(len)
    } else {
        None
    }
}

/// Тело записи заканчивается на пустой строке перед H2 вне блока кода.
fn scan_entry(lines: &[(usize, &str)], from: usize) -> Option<usize> {
    let mut fence = false;
    for index in from..lines.len() {
        let line = lines[index].1;
        if section_starts_at(lines, index, fence) {
            return Some(lines[index].0);
        }
        if entry_starts_at(lines, index) {
            return None;
        }
        if md_section::toggles_fence(line) {
            fence = !fence;
        }
    }
    None
}

fn entry_starts_at(lines: &[(usize, &str)], index: usize) -> bool {
    index + 1 < lines.len() && lines[index].1 == "---" && is_comment_stamp(lines[index + 1].1)
}

fn section_starts_at(lines: &[(usize, &str)], index: usize, fence: bool) -> bool {
    index + 1 < lines.len()
        && !fence
        && lines[index].1.is_empty()
        && lines[index + 1].1.starts_with("## ")
}

/// Штамп коммента рендера: `YYYY-MM-DDTHH:MM:SSZ` (UTC).
fn is_comment_stamp(line: &str) -> bool {
    // Рендер карточки (#2270) дописывает «  comment_id: <N>» после метки —
    // штамп остаётся префиксом строки, суффикс детектору ленты не мешает.
    let line = line
        .split_once("  comment_id: ")
        .map_or(line, |(stamp, id)| {
            if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
                stamp
            } else {
                line
            }
        });
    let bytes = line.as_bytes();
    if bytes.len() != 20 {
        return false;
    }
    let separators = matches!(
        (bytes[4], bytes[7], bytes[10], bytes[13], bytes[16], bytes[19]),
        (b'-', b'-', b'T', b':', b':', b'Z')
    );
    if !separators {
        return false;
    }
    [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18]
        .iter()
        .all(|&i| bytes[i].is_ascii_digit())
}

/// Дисплей-шапка task_get — рендер MCP-карточки, не носитель: агенты
/// копируют вывод task_get назад в task_body, и шапка наслаивалась в
/// теле (fm-стек инцидента #1331, инстансы #1526). Состав рендера
/// (api/tools.rs task_get): тайтл-строка «#N title — status», пустая
/// строка, fm-блок с ключами одного из рендеров ниже. Срезается на
/// границе записи: инвариант ADR-105 «тело — чистый markdown» держит
/// сервер, не дисциплина агента (прецедент #1151). Консервативно:
/// строго набор/порядок ключей и форма карточки; срезаются все
/// подряд идущие слои (стек, #1632); переносы шапки — LF или CRLF
/// (#1637), тело не нормализуется. Любой посторонний контент
/// («--- fm ---» внутри текста) не трогается. Зеркало рендера: рендер
/// меняется — менять формы здесь; пин в tools_tests собран из
/// реального рендера и краснеет при расхождении (#1604 — body_bytes;
/// #1631 — fact_track; #2163 — depth).
pub(crate) fn strip_task_get_header(md: &str) -> &str {
    // Актуальный рендер (#2163): depth вместо fact_track, complexity
    // между depth и type
    const KEYS: [&str; 9] = [
        "branch: ",
        "pr: ",
        "automerge: ",
        "direct: ",
        "depth: ",
        "complexity: ",
        "type: ",
        "body_hash: ",
        "body_bytes: ",
    ];
    // Легаси-рендер #1689..#2163: девять ключей с fact_track и complexity.
    // Поколение, жившее до #2163, — карточки в контексте агентов ещё
    // цитируются; без набора такой вход не срезается (Common код-ревью
    // раунда 1 #2163), а embedded_card отвечает отказом на вставку.
    const LEGACY_KEYS_FACT_TRACK_9: [&str; 9] = [
        "branch: ",
        "pr: ",
        "automerge: ",
        "direct: ",
        "fact_track: ",
        "complexity: ",
        "type: ",
        "body_hash: ",
        "body_bytes: ",
    ];
    // Легаси-рендер #1604+#1631: без complexity, с body_bytes
    const LEGACY_KEYS_8: [&str; 8] = [
        "branch: ",
        "pr: ",
        "automerge: ",
        "direct: ",
        "fact_track: ",
        "type: ",
        "body_hash: ",
        "body_bytes: ",
    ];
    // Легаси-рендер #1631..#1604: fact_track без body_bytes
    const LEGACY_KEYS: [&str; 7] = [
        "branch: ",
        "pr: ",
        "automerge: ",
        "direct: ",
        "fact_track: ",
        "type: ",
        "body_hash: ",
    ];
    // Легаси-рендер #1271..#1631: type без fact_track/body_bytes
    const LEGACY_KEYS_6: [&str; 6] = [
        "branch: ",
        "pr: ",
        "automerge: ",
        "direct: ",
        "type: ",
        "body_hash: ",
    ];
    // Легаси-рендер до #1271: без type (старые выводы копируются
    // агентами из старых сессий и статей опыта — срезаются тоже)
    const LEGACY_KEYS_NO_TYPE: [&str; 5] =
        ["branch: ", "pr: ", "automerge: ", "direct: ", "body_hash: "];
    let mut pos = md;
    while let Some(rest) = strip_header_layer(
        pos,
        &[
            &KEYS[..],
            &LEGACY_KEYS_FACT_TRACK_9[..],
            &LEGACY_KEYS_8[..],
            &LEGACY_KEYS[..],
            &LEGACY_KEYS_6[..],
            &LEGACY_KEYS_NO_TYPE[..],
        ],
    ) {
        pos = rest;
    }
    pos
}

/// Один слой шапки в начале входа: fm-блок (форма A) либо полная
/// карточка рендера — тайтл-строка + пустая строка + fm-блок (форма B,
/// #1632). Ключи сверяются со всеми наборами рендеров (актуальный +
/// легаси). Переносы тайтла и пустой строки — LF или CRLF (#1637).
/// None — не слой шапки, вход не трогается.
fn strip_header_layer<'a>(md: &'a str, key_sets: &[&[&str]]) -> Option<&'a str> {
    if let Some(rest) = strip_fm_block(md, key_sets) {
        return Some(rest);
    }
    let (title_line, break_len) = header_line(md)?;
    if !is_render_title_line(title_line) {
        return None;
    }
    let after_title = &md[break_len..];
    let after_blank = after_title
        .strip_prefix("\r\n")
        .or_else(|| after_title.strip_prefix('\n'))?;
    strip_fm_block(after_blank, key_sets)
}

/// fm-блок рендера: маркер + ключи одного из наборов строго по
/// порядку; возврат — вход после шапки без ведущих пустых строк.
/// Маркер принимает оба переноса (#1637).
fn strip_fm_block<'a>(md: &'a str, key_sets: &[&[&str]]) -> Option<&'a str> {
    let rest = md
        .strip_prefix("--- fm ---\r\n")
        .or_else(|| md.strip_prefix("--- fm ---\n"))?;
    key_sets
        .iter()
        .find_map(|keys| strip_header_keys(rest, keys))
}

/// Строгое совпадение набора/порядка ключей одного рендера; частичные
/// шапки и посторонний контент — None. У последнего ключа хвостовой
/// перенос не обязателен: копия шапки проходит через .trim() скрипта
/// потребителя — без этого KEYS (актуальная форма) не матчится, а
/// короткая легаси-форма матчится на префиксе, и остаток последней
/// строки («body_bytes: N») уезжает эффективным контентом (#1604,
/// ревью раунд 2). Перенос строки — LF или CRLF, для всех ключей
/// независимо (#1637).
fn strip_header_keys<'a>(rest: &'a str, keys: &[&str]) -> Option<&'a str> {
    let mut pos = rest;
    for (index, key) in keys.iter().enumerate() {
        let (line, break_len) = match header_line(pos) {
            Some(parts) => parts,
            None if index + 1 == keys.len() => {
                return pos.starts_with(key).then_some("");
            }
            None => return None,
        };
        if !line.starts_with(key) {
            return None;
        }
        pos = &pos[break_len..];
    }
    Some(crate::fm_lite::trim_blank_lines(pos))
}

/// Строка с переносом: содержимое до CR/LF и длина переноса.
fn header_line(line: &str) -> Option<(&str, usize)> {
    let lf = line.find('\n')?;
    let end = if lf > 0 && line.as_bytes()[lf - 1] == b'\r' {
        lf - 1
    } else {
        lf
    };
    Some((&line[..end], lf + 1))
}

/// Тайтл-строка рендера карточки: «#<номер> <тайтл> — <статус>» —
/// решётка, цифры, пробел; разделитель « — » из рендера (статусы не
/// захардкожены — дрейф доски гард не ломает).
fn is_render_title_line(line: &str) -> bool {
    let Some(rest) = line.strip_prefix('#') else {
        return false;
    };
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    digits > 0 && rest[digits..].starts_with(' ') && line.contains(" — ")
}

/// Ожидания контрольного чтения edit: Some — значение менялось и должно
/// присутствовать на носителе; None — не менялось и не сверяется.
#[derive(Clone)]
struct EditExpectations {
    title: Option<String>,
    branch: Option<String>,
    pr: Option<String>,
    priority: Option<String>,
    automerge: Option<bool>,
    depth: Option<Depth>,
    direct: Option<bool>,
    complexity: Option<String>,
    kind: Option<TaskType>,
}

impl EditExpectations {
    fn is_empty(&self) -> bool {
        matches!(
            (
                &self.title,
                &self.branch,
                &self.pr,
                &self.priority,
                self.automerge,
                self.depth,
                self.direct,
                &self.complexity,
                self.kind,
            ),
            (None, None, None, None, None, None, None, None, None)
        )
    }

    /// Несошедшие ключи последнего чтения — в текст громкой ошибки.
    fn mismatches(&self, view: &crate::ports::IssueView) -> Vec<&'static str> {
        let mut out = Vec::new();
        if let Some(t) = &self.title {
            if view.task.title() != t {
                out.push("title");
            }
        }
        if let Some(b) = &self.branch {
            if view.task.branch().map(|x| x.as_str()) != Some(b.as_str()) {
                out.push("branch");
            }
        }
        if let Some(u) = &self.pr {
            if view.task.pr().map(|x| x.as_str()) != Some(u.as_str()) {
                out.push("PR");
            }
        }
        if let Some(p) = &self.priority {
            if view.task.priority() != crate::naming::parse_priority(p) {
                out.push("priority");
            }
        }
        if let Some(a) = self.automerge {
            if view.task.automerge() != a {
                out.push("automerge");
            }
        }
        if self.depth.is_some_and(|d| view.task.depth() != d) {
            out.push("depth");
        }
        if self.direct.is_some_and(|d| view.task.direct() != d) {
            out.push("direct");
        }
        if let Some(c) = &self.complexity {
            if view.task.complexity() != naming::parse_complexity(c) {
                out.push("complexity");
            }
        }
        if self.kind.is_some_and(|k| view.task.kind() != Some(k)) {
            out.push("type");
        }
        out
    }
}

impl TaskWriteUseCase {
    /// Чтение current для канон-гарда edit(): wt-чтение носителя (свежее
    /// против снапшота, #1235). Идемпотентная переустановка (current ==
    /// target) доверяет только свежему носителю (#1437, симптом 2) —
    /// стейл-писец (повтор старого вердикта пробуждённой сессией)
    /// разваливается на fresh-риде. Нечитаемый кеш-вид (строки нет в
    /// лагающем REST-листе — свежесозданная строка, или поле пусто)
    /// различается fresh-ридом: носитель читается — ребро идёт по нему,
    /// отказ по читаемости честен (Low дельта-раунда #1615: прежний
    /// «row #N is not on board» винил носитель за кеш-миссу). Кеш-вид,
    /// отличный от цели, возвращается как Cached — свежую сверку на
    /// отказной ветке и на owner-word триггере (#2325) делает guard_canon.
    /// Громкие отказы None/Empty —
    /// только при подтверждённом fresh (verifiable_current,
    /// контракт #1235/#1236).
    async fn guard_current(
        &self,
        board: &str,
        number: u64,
        target: Status,
    ) -> UsecaseResult<GuardView> {
        let cached = match self.board.row_status(board, number).await? {
            Some(s) if s != Status::Empty => s,
            _ => {
                return Ok(GuardView::Fresh(verifiable_current(
                    board,
                    number,
                    self.board.fresh_row_status(board, number).await?,
                )?));
            }
        };
        if cached != target {
            return Ok(GuardView::Cached(cached));
        }
        Ok(GuardView::Fresh(verifiable_current(
            board,
            number,
            self.board.fresh_row_status(board, number).await?,
        )?))
    }

    /// Гард канона перехода edit(): попытка по кеш-виду (wt-щит #1346,
    /// fast path — fresh-рид не тратится на легальные переходы вне
    /// owner-word триггера); грядущий отказ сверяется со свежим носителем
    /// (#1615), а переданный ответ или owner-word-способная цель — всегда
    /// судятся по свежему носителю (#2325 вариант А): легальный по кешу
    /// переход может прятать носитель Needs attention/Draft, чьё ребро без
    /// ответа запрещено. Кеш-вид за пределами wt-окна мог отстать от
    /// носителя — REST items-индекс
    /// пере-фетчится внутри wt-окна и при read-лаге листа минутного
    /// масштаба несёт до-записный статус ещё минуты (инстанс #1612:
    /// честный носитель «Review Analys», кеш показывал «Analys»,
    /// легальное ребро Review Analys → Todo трижды умерло отказом
    /// «вне канона», вердикт ревьювера висел в воздухе). Отказ
    /// конвейерной стадии дорог (ложная эскалация живой строки).
    /// Квотная дисциплина ADR-113/#1437: точечный GraphQL-рид только
    /// на редких ветках — отказная, идемпотентная, нечитаемый кеш-вид,
    /// owner-word триггер #2325 (один рид на вызов, без повторов).
    async fn guard_canon(
        &self,
        board: &str,
        number: u64,
        status: Status,
        owner_answer: Option<&str>,
        patch: &TaskPatch,
    ) -> UsecaseResult<(Status, bool)> {
        let verdict = patch.verdict;
        // bool — ответ владельца реально понадобился для ребра; квитанция
        // обязана отличать его от ключа, переданного по привычке (#1619).
        // Эффективный класс (#1989): патч, иначе носитель — как в
        // ensure_analys_exit_complete. Иначе составная правка «флаг +
        // статус» судилась бы по старому флагу и проводила строку в
        // тест-контур, который новый флаг запрещает.
        match self.guard_current(board, number, status).await? {
            // Свежий носитель уже оплачен (рид #1437/нечитаемый кеш-вид):
            // повторной fresh-сверки нет — канон-проверка по нему
            GuardView::Fresh(current) => {
                let (carrier_direct, carrier_depth) =
                    self.carrier_classes(number, current, status).await;
                let direct = patch.direct.unwrap_or(carrier_direct);
                let depth = patch.depth.unwrap_or(carrier_depth);
                if uwuwu_domain::Status::can_transition_with(current, status, direct, depth) {
                    if let Some(err) =
                        Self::short_review_verdict_refusal(current, status, depth, verdict)
                    {
                        return Err(err);
                    }
                    return Ok((current, false));
                }
                if uwuwu_domain::Status::can_transition_with_answer(
                    current,
                    status,
                    direct,
                    depth,
                    owner_answer,
                ) {
                    return Ok((current, true));
                }
                // отказ: кеш-вида как источника здесь нет (рид был свежим
                // или кеш нечитаем) — расхождению докладывать нечего
                Err(Self::reject_canon(CanonReject {
                    number,
                    fresh: current,
                    cached: None,
                    to: status,
                    owner_answer,
                    depth,
                }))
            }
            GuardView::Cached(cached) => {
                // #2325 вариант А: ответ передан или цель owner-word-способна
                // (возврат из Needs attention в стадию-источник, подъём драфта
                // в Todo) — кеш-вердикт недостоверен: легальный по кешу
                // переход может прятать носитель Needs attention/Draft, чьё
                // ребро без ответа запрещено, а вердикт с ответом ошибочно
                // метится ignored. Такие переходы судятся по свежему носителю
                // блоком ниже; быстрый путь без свежего рида сохраняется для
                // прочих целей без ответа и для отказной сверки по кешу.
                if !owner_word_fresh_trigger(status, owner_answer) {
                    let (carrier_direct, carrier_depth) =
                        self.carrier_classes(number, cached, status).await;
                    let direct = patch.direct.unwrap_or(carrier_direct);
                    let depth = patch.depth.unwrap_or(carrier_depth);
                    if uwuwu_domain::Status::can_transition_with(cached, status, direct, depth) {
                        if let Some(err) =
                            Self::short_review_verdict_refusal(cached, status, depth, verdict)
                        {
                            return Err(err);
                        }
                        return Ok((cached, false));
                    }
                    if uwuwu_domain::Status::can_transition_with_answer(
                        cached,
                        status,
                        direct,
                        depth,
                        owner_answer,
                    ) {
                        return Ok((cached, true));
                    }
                }
                let fresh = verifiable_current(
                    board,
                    number,
                    self.board.fresh_row_status(board, number).await?,
                )?;
                let (carrier_direct, carrier_depth) =
                    self.carrier_classes(number, fresh, status).await;
                let direct = patch.direct.unwrap_or(carrier_direct);
                let depth = patch.depth.unwrap_or(carrier_depth);
                let answer_used =
                    !uwuwu_domain::Status::can_transition_with(fresh, status, direct, depth)
                        && uwuwu_domain::Status::can_transition_with_answer(
                            fresh,
                            status,
                            direct,
                            depth,
                            owner_answer,
                        );
                if !uwuwu_domain::Status::can_transition_with_answer(
                    fresh,
                    status,
                    direct,
                    depth,
                    owner_answer,
                ) {
                    return Err(Self::reject_canon(CanonReject {
                        number,
                        fresh,
                        cached: Some(cached),
                        to: status,
                        owner_answer,
                        depth,
                    }));
                }
                if let Some(err) = Self::short_review_verdict_refusal(fresh, status, depth, verdict)
                {
                    return Err(err);
                }
                warn_guard_stale_cache(number, cached, fresh);
                Ok((fresh, answer_used))
            }
        }
    }

    /// Вердиктный гейт короткой глубины (#2279, профилактика #1998):
    /// ребро ReviewResult → Review доменом открыто для lite/fast, но
    /// Review на этом ребре ставит ревьюер результатом раунда — без
    /// `verdict: approve` в том же вызове переход отказывается здесь,
    /// на пути записи; доменный `can_transition_with` не трогается.
    /// Полная глубина гейтом не затронута (ребро доменом закрыто).
    /// Остаток принят владельцем: гейт актора не различает, подделанный
    /// approve сессия разработчика передать может — закрывается
    /// видимая форма обхода, не подделка.
    fn short_review_verdict_refusal(
        current: Status,
        to: Status,
        depth: Depth,
        verdict: Option<ReviewVerdict>,
    ) -> Option<UsecaseError> {
        if depth.is_short()
            && current == Status::ReviewResult
            && to == Status::UserReview
            && verdict != Some(ReviewVerdict::Approve)
        {
            Some(UsecaseError::Board(format!(
                "transition {:?} → {:?} on a lite/fast row requires verdict: approve in the same call (#2279) — one write = transition + verdict; Review is set by the reviewer as the round verdict",
                current, to
            )))
        } else {
            None
        }
    }

    /// Честный отказ канона: текст по свежему значению носителя, а не по
    /// кеш-виду; расхождение кеш-вида — в событие лога (догфуд, Low
    /// дельта-раунда #1615: в квадранте «расходятся, носитель тоже
    /// запрещает» кеш-видимое значение было невидимо).
    fn reject_canon(reject: CanonReject<'_>) -> UsecaseError {
        let CanonReject {
            number,
            fresh,
            cached,
            to,
            owner_answer,
            depth,
        } = reject;
        match cached {
            Some(cached) => tracing::warn!(
                event = "board.guard_rejected",
                number,
                cached = %naming::status_name(cached),
                from = %naming::status_name(fresh),
                to = %naming::status_name(to),
                "Гард канона: переход запрещён (свежий носитель подтвердил отказ)"
            ),
            None => tracing::warn!(
                event = "board.guard_rejected",
                number,
                from = %naming::status_name(fresh),
                to = %naming::status_name(to),
                "Гард канона: переход запрещён (свежий носитель подтвердил отказ)"
            ),
        }
        let no_owner_word = owner_answer.is_none_or(|answer| answer.trim().is_empty());
        let hint = if depth.is_short()
            && to == Status::Testing
            && matches!(fresh, Status::InProgress | Status::ReviewResult)
        {
            // #1933/#2163: у строки с укороченной глубиной тест-контур
            // закрыт, рецепт у каждого ребра свой — иначе agent пробует то
            // же ребро снова.
            if fresh == Status::ReviewResult {
                "; lite/fast row: the test contour is closed — a clean approve goes to Review (Result review → Review)"
            } else {
                "; lite/fast row: the test contour is closed — the next stage is Result review; the jump to Review is direct-only"
            }
        } else if fresh == Status::NeedsAttention
            && !uwuwu_domain::Status::can_transition(fresh, to)
            && no_owner_word
        {
            // #1619: самообучающий отказ доезжает до живого агента, даже
            // если его сессия заспавнена до деплоя новой клаузы промпта.
            "; Needs attention → source stage requires owner_answer (the verbatim owner reply, fixed in the body/thread first)"
        } else if fresh == Status::Draft
            && matches!(to, Status::Analys | Status::Todo | Status::InProgress)
            && no_owner_word
        {
            // #1922: драфт вне пайплайна — отказ называет рецепт подъёма.
            "; Draft → pipeline stage requires owner_answer (the verbatim owner word, fixed in the body/thread first)"
        } else {
            ""
        };
        UsecaseError::Board(format!(
            "transition {:?} → {:?} outside the pipeline canon{}",
            fresh, to, hint
        ))
    }

    /// Классы строки с носителя (#1357, #2163): direct гвардит ребро
    /// In Progress → Review, глубина — ReviewResult → UserReview и
    /// запрет тест-контура. На этих рёбрах (и только на них) классы
    /// читаются свежим fields.load, на остальных — (false, Full).
    /// Отдельный метод: edit не несёт редкой читающей ветки
    /// (smell-гигиена дельты).
    async fn carrier_classes(&self, number: u64, current: Status, to: Status) -> (bool, Depth) {
        use Status as S;
        let relevant = matches!(
            (current, to),
            (S::InProgress, S::UserReview)
                | (S::ReviewResult, S::UserReview)
                | (S::InProgress, S::Testing)
                | (S::ReviewResult, S::Testing)
        );
        if !relevant {
            return (false, Depth::Full);
        }
        match self.fields.load(number).await {
            Ok(fields) => (
                fields
                    .get(naming::F_DIRECT)
                    .map(|v| v == "on")
                    .unwrap_or(false),
                // Глубина: правило чтения одно на все сайты
                // (`naming::depth_from_carrier`), тот же источник, что у тика.
                naming::depth_from_carrier(
                    fields.get(naming::F_DEPTH).map(String::as_str),
                    fields.get(naming::F_FACT_TRACK).map(String::as_str),
                    number,
                ),
            ),
            // чтение полей упало — классы неизвестны: классовые рёбра
            // закрыты (консервативно), отказ громкий на следующем
            // гарде канона
            Err(e) => {
                tracing::warn!(
                    event = "board.class_flags_unreadable",
                    number,
                    error = %e,
                    "Классы строки не прочитаны — классовые рёбра закрыты"
                );
                (false, Depth::Full)
            }
        }
    }

    /// Предусловия патча до любой мутации: парность вердикта (#1837) и
    /// классовая пара строки (direct × глубина, #1357/#2163) — отказ
    /// отклоняет вызов целиком, а не только одну ячейку.
    async fn guard_patch_preconditions(
        &self,
        board: &str,
        number: u64,
        patch: &TaskPatch,
    ) -> UsecaseResult<()> {
        if patch.verdict.is_some() && patch.status.is_none() {
            return Err(UsecaseError::Board(
                "verdict requires a status in the same patch — one write = transition + verdict"
                    .into(),
            ));
        }
        if patch.depth.is_some() || patch.direct.is_some() {
            self.guard_class_pair(board, number, patch).await?;
        }
        Ok(())
    }

    /// Классовая пара строки на правке (#2163, было guard_fact_track_edit и
    /// guard_direct_edit #1989): судятся результирующие значения обоих
    /// ключей — значение патча сильнее носителя (#654), статус патча
    /// сильнее текущей стадии. Границы:
    /// - direct + не-Полная глубина несовместимы (direct минует стадии);
    /// - черновик вне пайпа: не-Полная глубина на Draft отклоняется;
    /// - тест-контур закрыт для не-Полной глубины (Testing/Testing review);
    /// - Fast не ставится на строку в Design/Plan review (слово владельца,
    ///   развилка 2 #2163): маршрут Fast без Design — рецепт одной правки
    ///   глубины вместе со статусом In Progress.
    ///
    /// Полная глубина проходит на любой стадии, включая Draft и direct.
    async fn guard_class_pair(
        &self,
        board: &str,
        number: u64,
        patch: &TaskPatch,
    ) -> UsecaseResult<()> {
        // Дисциплина guard_current (#1615): кеш-вид нечитаем — свежее
        // чтение носителя, чтобы только что созданный драфт не проскочил.
        let status = match self.board.row_status(board, number).await? {
            Some(s) if s != Status::Empty => s,
            _ => verifiable_current(
                board,
                number,
                self.board.fresh_row_status(board, number).await?,
            )?,
        };
        let resulting_stage = patch.status.unwrap_or(status);
        let fields = self.fields.load(number).await.map_err(|e| {
            UsecaseError::Board(format!("edit #{number}: class flags unreadable — {e}"))
        })?;
        let carrier_direct = fields.get(naming::F_DIRECT).is_some_and(|v| v == "on");
        let carrier_depth = naming::depth_from_carrier(
            fields.get(naming::F_DEPTH).map(String::as_str),
            fields.get(naming::F_FACT_TRACK).map(String::as_str),
            number,
        );
        let direct = patch.direct.unwrap_or(carrier_direct);
        let depth = patch.depth.unwrap_or(carrier_depth);

        if direct && depth.is_short() {
            return Err(UsecaseError::Board(format!(
                "edit #{number}: direct and a non-full depth are mutually exclusive — a direct row bypasses every stage, so its depth stays full (set depth: \"full\" first, or drop direct)"
            )));
        }
        if let Some(depth_patch) = patch.depth {
            if depth_patch.is_short() {
                if resulting_stage == Status::Draft {
                    return Err(UsecaseError::Board(format!(
                        "edit #{number}: a non-full depth is refused on a Draft row — the draft is outside the pipeline (promote it first, or keep depth: \"full\")"
                    )));
                }
                if matches!(resulting_stage, Status::Testing | Status::ReviewTesting) {
                    return Err(UsecaseError::Board(format!(
                        "edit #{number}: a non-full depth cannot be set inside the testing contour (Testing / Testing review) — leave the test contour first"
                    )));
                }
            }
            if depth_patch == Depth::Fast
                && matches!(resulting_stage, Status::Design | Status::ReviewPlan)
            {
                return Err(UsecaseError::Board(format!(
                    "edit #{number}: depth \"fast\" is refused on a row in Design / Plan review — the fast route has no Design; move the row with task_edit(depth: \"fast\", status: \"In Progress\")"
                )));
            }
        }
        if patch.direct == Some(true) && resulting_stage == Status::Draft {
            return Err(UsecaseError::Board(format!(
                "edit #{number}: direct is refused on a Draft row — promote it first"
            )));
        }
        Ok(())
    }

    /// Контрольное чтение носителя после успешного edit (#1331): одно
    /// read_issue сверяет все записанные значения (тайтл/ветка/PR/приоритет/
    /// automerge/fact_track). Stale — громкая ошибка с перечнем несошедших; Blind —
    /// warning (канон ADR-093: применённую мутацию не ретраят).
    async fn verify_edit_delivery(
        &self,
        board: &str,
        number: u64,
        want: EditExpectations,
    ) -> UsecaseResult<()> {
        if want.is_empty() {
            return Ok(());
        }
        let repo = self.board.clone();
        let bd = board.to_string();
        let matches_want = want.clone();
        let matches = move |v: &crate::ports::IssueView| matches_want.mismatches(v).is_empty();
        match verify_carrier(
            self.clock.as_ref(),
            move || {
                let repo = repo.clone();
                let bd = bd.clone();
                async move { repo.read_issue(&bd, number).await }
            },
            matches,
        )
        .await
        {
            Delivery::Verified(_) => Ok(()),
            Delivery::Stale => {
                // перечень несошедших — контрольное перечитывание носителя:
                // редкая ветка, точный текст громкой ошибки стоит чтения
                let detail = match self.board.read_issue(board, number).await {
                    Ok(view) => {
                        let m = want.mismatches(&view);
                        if m.is_empty() {
                            String::new()
                        } else {
                            format!("mismatched: {} — ", m.join(", "))
                        }
                    }
                    Err(_) => String::new(),
                };
                tracing::error!(
                    event = "write.delivery_mismatch",
                    kind = "edit",
                    number,
                    "Запись edit не подтвердилась контрольным чтением носителя"
                );
                Err(UsecaseError::Board(format!(
                    "edit #{number}: the write was not confirmed by reading the carrier ({detail}\
                     title/branch/PR/priority/automerge/depth) — do not retry blindly, verify via task_get"
                )))
            }
            Delivery::Blind => {
                tracing::warn!(
                    event = "write.delivery_unverified",
                    kind = "edit",
                    number,
                    "Контрольное чтение носителя не удалось — значения не верифицированы"
                );
                Ok(())
            }
        }
    }
}

/// Тело новой задачи: чистый markdown (fm снесён; приоритет/тип — нативные поля).
/// Инвариант держит граница: fm-шапку (агенты копируют старый канон)
/// вырезаем из любого входа — тело не несёт fm независимо от дисциплины
/// вызывающего (инцидент #1151: дример завёл задачу с fm в теле).
fn render_create_body(spec: &NewTask) -> UsecaseResult<String> {
    let safe_title: String = spec
        .title
        .chars()
        .take(crate::runtime_values::title_max_chars())
        .collect();
    let content = if spec.body_md.is_empty() {
        safe_title
    } else {
        // Тот же детектор, что в set_body (#2270, п. 6): fm-шапка и
        // дисплей-шапка task_get срезаются на границе (#1151, #1331),
        // композит карточки в середине — отказ ДО create_issue.
        embedded_card::clean_labeled(&spec.body_md, "new task body")?
    };
    // тело уже в канон-форме (агенты шлют «## Постановка…») — не дублируем
    // H2 (инцидент #1149: скелет prepend'ался к готовому телу)
    Ok(if content.trim_start().starts_with('#') {
        format!("{content}\n")
    } else {
        format!("## Постановка\n\n{content}\n")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::{CommentRef, FmMutator, IssueView};
    use std::collections::HashMap;
    use std::sync::Arc;

    fn spec(body: &str) -> NewTask {
        NewTask {
            title: "t".into(),
            body_md: body.into(),
            kind: None,
            priority: String::new(),
            complexity: String::new(),
            automerge: true,
            direct: false,
            depth: None,
            draft: false,
        }
    }

    /// Мок доски: доска пуста, issue создаётся с номером 1; вызовы
    /// set_board_cells логируются — юзкейс обязан маршрутизировать
    /// Приоритет/Automerge в board-порт (read-your-writes #1258),
    /// а не в fields.store (там эти ячейки снапшота протухали).
    /// Носитель (carrier) — честный read-after-write: мутации обновляют,
    /// read_issue/latest_comments читают записанное; phantom — режим
    /// «мутация отвечает успехом, носитель не меняется» (инцидент #1331,
    /// красный тест дыры контракта); read_err — носитель не читается
    /// (Blind-ветка, ADR-093).
    #[derive(Default)]
    struct FakeBoard {
        cells: std::sync::Mutex<Vec<CellWrite>>,
        /// Записи сложности (#1689) — отдельно от legacy-кортежа ячеек.
        complexity_cells: std::sync::Mutex<Vec<(u64, Option<String>)>>,
        /// Номера, которые issues_with_title «находит» в репо — вход
        /// холодного ящика (#1293): create с таким тайтлом обязан падать.
        cold_hits: Vec<u64>,
        /// Транзиентный сбой REST-поиска (Low-2 ревью): create fail-open.
        search_err: bool,
        carrier: std::sync::Mutex<Carrier>,
        phantom: bool,
        read_err: bool,
    }

    /// Носитель контрольного чтения фейка: мутации пишут, чтения отдают.
    /// Default вручную: Status без derive Default — Empty как «не ставился».
    #[derive(Clone)]
    struct Carrier {
        title: String,
        body: String,
        comments: Vec<CommentRef>,
        branch: Option<String>,
        pr: Option<String>,
        priority: Option<String>,
        complexity: Option<String>,
        automerge: bool,
        direct: bool,
        /// Сырое значение ячейки Depth (#2163): None — не задавалась.
        depth: Option<String>,
        kind: Option<TaskType>,
        status: Status,
    }

    impl Default for Carrier {
        fn default() -> Self {
            Self {
                title: String::new(),
                body: String::new(),
                comments: Vec::new(),
                branch: None,
                pr: None,
                priority: None,
                complexity: None,
                automerge: false,
                direct: false,
                depth: None,
                kind: None,
                status: Status::Empty,
            }
        }
    }

    impl Carrier {
        /// Агрегат для IssueView: поля собираются так же, как адаптер
        /// собирает их из issue-носителя (map_task_fields-семантика).
        fn view(&self, number: u64) -> IssueView {
            let mut task = Task::new(number, self.title.clone(), self.status);
            let branch = self
                .branch
                .as_deref()
                .and_then(uwuwu_domain::BranchName::parse);
            let pr = self.pr.as_deref().and_then(uwuwu_domain::PrUrl::parse);
            let vcs = match (branch, pr) {
                (Some(branch), Some(url)) => uwuwu_domain::Vcs::PullRequest { branch, url },
                (Some(branch), None) => uwuwu_domain::Vcs::Branch(branch),
                (None, Some(url)) => uwuwu_domain::Vcs::Artifact { url },
                (None, None) => uwuwu_domain::Vcs::Local,
            };
            let priority = self
                .priority
                .as_deref()
                .map(crate::naming::parse_priority)
                .unwrap_or(uwuwu_domain::Priority::Empty);
            task.apply_fields(uwuwu_domain::TaskFields::new(
                Default::default(),
                vcs,
                priority,
                false,
            ));
            task.set_complexity(
                self.complexity
                    .as_deref()
                    .map(crate::naming::parse_complexity)
                    .unwrap_or(uwuwu_domain::Complexity::Regular),
            );
            task.set_kind(self.kind);
            task.set_automerge(self.automerge);
            task.set_direct(self.direct);
            task.set_depth(
                self.depth
                    .as_deref()
                    .map(crate::naming::parse_depth)
                    .unwrap_or_default(),
            );
            IssueView {
                task,
                body: self.body.clone(),
                comments: self.comments.clone(),
            }
        }
    }

    /// Запись ячеек снапшота: номер + приоритет + automerge + direct +
    /// depth (#1258, #2163).
    type CellWrite = (
        u64,
        Option<String>,
        Option<bool>,
        Option<bool>,
        Option<String>,
    );

    #[async_trait]
    impl TaskBoardRepo for FakeBoard {
        async fn row_status(&self, _board: &str, _number: u64) -> UsecaseResult<Option<Status>> {
            let status = self.carrier.lock().expect("fake carrier").status;
            Ok((status != Status::Empty).then_some(status))
        }

        async fn row_exists(&self, _board: &str, _number: u64) -> UsecaseResult<bool> {
            Ok(false)
        }

        async fn read_board(&self, _board: &str) -> UsecaseResult<Vec<Task>> {
            Ok(Vec::new())
        }
        async fn set_board_cells(
            &self,
            _b: &str,
            n: u64,
            p: Option<&str>,
            a: Option<bool>,
            d: Option<bool>,
            f: Option<&str>,
            _c: Option<&str>,
        ) -> UsecaseResult<()> {
            self.cells.lock().expect("fake board").push((
                n,
                p.map(str::to_string),
                a,
                d,
                f.map(str::to_string),
            ));
            self.complexity_cells
                .lock()
                .expect("fake board")
                .push((n, _c.map(str::to_string)));
            if !self.phantom {
                let mut c = self.carrier.lock().expect("fake carrier");
                c.priority = p.map(str::to_string);
                c.complexity = _c.map(str::to_string);
                if let Some(a) = a {
                    c.automerge = a;
                }
                if let Some(d) = d {
                    c.direct = d;
                }
                if let Some(f) = f {
                    c.depth = Some(f.to_string());
                }
            }
            Ok(())
        }
        async fn set_status(
            &self,
            _b: &str,
            _n: u64,
            s: Status,
        ) -> UsecaseResult<crate::ports::StatusDelivery> {
            self.carrier.lock().expect("fake carrier").status = s;
            Ok(crate::ports::StatusDelivery::Confirmed {
                actual: naming::status_name(s).to_string(),
            })
        }
        async fn set_session(&self, _b: &str, _n: u64, _slot: Slot, _s: &str) -> UsecaseResult<()> {
            Ok(())
        }
        async fn clear_session(&self, _b: &str, _n: u64, _slot: Slot) -> UsecaseResult<()> {
            Ok(())
        }
        async fn set_branch(
            &self,
            _b: &str,
            _n: u64,
            branch: &uwuwu_domain::BranchName,
        ) -> UsecaseResult<()> {
            if !self.phantom {
                self.carrier.lock().expect("fake carrier").branch =
                    Some(branch.as_str().to_string());
            }
            Ok(())
        }
        async fn set_pr(
            &self,
            _b: &str,
            _n: u64,
            _pr_url: &uwuwu_domain::PrUrl,
        ) -> UsecaseResult<()> {
            Ok(())
        }
        async fn post_comment(&self, n: u64, body: &str) -> UsecaseResult<PostedComment> {
            // фантом возвращает стандартный id без записи носителя:
            // нестандартный (пустой) ответ — отдельная fail-open ветка
            if self.phantom {
                return Ok(PostedComment {
                    node_id: "phantom-comment".into(),
                    ..Default::default()
                });
            }
            let mut c = self.carrier.lock().expect("fake carrier");
            let id = format!("fakec-{}", c.comments.len() + 1);
            c.comments.push(CommentRef {
                id: id.clone(),
                created_ms: 0,
                database_id: None,
                body: body.to_string(),
            });
            let _ = n;
            Ok(PostedComment {
                node_id: id,
                ..Default::default()
            })
        }
        async fn close_issue(&self, _n: u64) -> UsecaseResult<()> {
            Ok(())
        }
        async fn latest_comments(&self, _n: u64) -> UsecaseResult<Vec<CommentRef>> {
            Ok(self.carrier.lock().expect("fake carrier").comments.clone())
        }
        async fn read_issue(&self, _b: &str, n: u64) -> UsecaseResult<IssueView> {
            if self.read_err {
                return Err(UsecaseError::Board("carrier read 503 (мок)".into()));
            }
            Ok(self.carrier.lock().expect("fake carrier").view(n))
        }
        async fn issue_fields(&self, _n: u64) -> UsecaseResult<uwuwu_domain::TaskFields> {
            panic!("create не читает поля доски");
        }
        async fn create_issue(
            &self,
            _board: &str,
            _project: &str,
            _title: &str,
            _body: &str,
            kind_name: Option<&str>,
        ) -> UsecaseResult<u64> {
            // POST с type (#1271): имя «принято» носителем — Carrier видит
            // парс (как живой GitHub: эхо ответа = состояние носителя)
            if !self.phantom {
                self.carrier.lock().expect("fake carrier").kind =
                    kind_name.and_then(crate::naming::parse_task_type);
            }
            Ok(1)
        }
        async fn set_issue_type(&self, _n: u64, kind_name: &str) -> UsecaseResult<()> {
            if !self.phantom {
                self.carrier.lock().expect("fake carrier").kind =
                    crate::naming::parse_task_type(kind_name);
            }
            Ok(())
        }
        async fn rename_issue(&self, _n: u64, t: &str) -> UsecaseResult<()> {
            if !self.phantom {
                self.carrier.lock().expect("fake carrier").title = t.to_string();
            }
            Ok(())
        }
        async fn patch_cells(&self, _n: u64, _m: FmMutator) -> UsecaseResult<()> {
            Ok(())
        }
        async fn close_issue_ext(&self, _n: u64, _np: bool) -> UsecaseResult<()> {
            Ok(())
        }
        async fn archive_row(&self, _b: &str, _n: u64) -> UsecaseResult<()> {
            Ok(())
        }
        async fn issues_with_title(&self, _title: &str) -> UsecaseResult<Vec<u64>> {
            if self.search_err {
                return Err(UsecaseError::Board("search 503 (мок)".into()));
            }
            Ok(self.cold_hits.clone())
        }
        async fn replace_body(&self, _n: u64, b: &str) -> UsecaseResult<()> {
            if !self.phantom {
                self.carrier.lock().expect("fake carrier").body = b.to_string();
            }
            Ok(())
        }
    }

    /// Мок полей issue: записанные патчи хранит, load читает записанное —
    /// read-after-write (ADR-093) прямо в тесте.
    #[derive(Default)]
    struct FakeFields {
        stored: std::sync::Mutex<HashMap<String, String>>,
    }

    #[async_trait]
    impl IssueFieldStore for FakeFields {
        async fn load(&self, _n: u64) -> UsecaseResult<HashMap<String, String>> {
            Ok(self.stored.lock().expect("fake fields").clone())
        }
        async fn store(&self, _n: u64, patch: &[(&str, Option<String>)]) -> UsecaseResult<()> {
            let mut map = self.stored.lock().expect("fake fields");
            for (name, value) in patch {
                match value {
                    Some(v) if !v.is_empty() => {
                        map.insert((*name).into(), v.clone());
                    }
                    _ => {
                        map.remove(*name);
                    }
                }
            }
            Ok(())
        }
    }

    fn writecase(fields: Arc<FakeFields>) -> (TaskWriteUseCase, Arc<FakeBoard>) {
        writecase_with_cold(fields, Vec::new())
    }

    /// Вариант с настроенным носителем: phantom («мутация отвечает успехом,
    /// носитель не меняется» — красный класс инцидента #1331) или read_err
    /// (носитель не читается ни разу — Blind-ветка ADR-093).
    fn writecase_carrier(
        fields: Arc<FakeFields>,
        phantom: bool,
        read_err: bool,
    ) -> TaskWriteUseCase {
        let board = Arc::new(FakeBoard {
            cells: std::sync::Mutex::default(),
            complexity_cells: std::sync::Mutex::default(),
            // правка класса читает статус строки (#1989) — мок несёт
            // живую строку, а не пустой носитель create-тестов
            carrier: std::sync::Mutex::new(Carrier {
                status: Status::InProgress,
                ..Default::default()
            }),
            phantom,
            read_err,
            ..Default::default()
        });
        TaskWriteUseCase {
            board,
            fields,
            boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
            clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
            state: Arc::new(crate::pipeline::tick_tests::MemState::empty()),
        }
    }

    /// Вариант с «холодными» номерами репо (клин #1293): issues_with_title
    /// фейка возвращает их для любого тайтла — create обязан отклонить.
    fn writecase_with_cold(
        fields: Arc<FakeFields>,
        cold_hits: Vec<u64>,
    ) -> (TaskWriteUseCase, Arc<FakeBoard>) {
        let board = Arc::new(FakeBoard {
            cells: std::sync::Mutex::default(),
            complexity_cells: std::sync::Mutex::default(),
            cold_hits,
            ..Default::default()
        });
        let u = TaskWriteUseCase {
            board: board.clone(),
            fields,
            boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
            clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
            state: Arc::new(crate::pipeline::tick_tests::MemState::empty()),
        };
        (u, board)
    }

    /// Холодный ящик (#1293): create с тайтлом закрытой вне снапшота
    /// строки — громкая ошибка дубля (issues_with_title, REST search).
    /// Снапшот-гард (dup_check по read_board) слепнет к архивным тайтлам —
    /// контрмера восстанавливает инвариант «тайтл уникален».
    #[tokio::test]
    async fn create_rejects_title_of_cold_row() {
        let fields = Arc::new(FakeFields::default());
        let (u, _) = writecase_with_cold(fields, vec![1243]);
        let err = u
            .create("uwuwu", spec("тайтл архивной задачи"))
            .await
            .expect_err("холодный дубль обязан отклоняться");
        assert!(
            err.to_string().contains("1243"),
            "ошибка называет холодный номер: {err}"
        );
    }

    /// Сбой REST-поиска (Low-2 ревью #1293) — fail-open: create живёт
    /// (первичный снапшот-гард отработал), warn в логе.
    #[tokio::test]
    async fn create_cold_search_failure_fails_open() {
        let fields = Arc::new(FakeFields::default());
        let board = Arc::new(FakeBoard {
            cells: std::sync::Mutex::default(),
            complexity_cells: std::sync::Mutex::default(),
            cold_hits: Vec::new(),
            search_err: true,
            ..Default::default()
        });
        let u = TaskWriteUseCase {
            board: board.clone(),
            fields,
            boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
            clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
            state: Arc::new(crate::pipeline::tick_tests::MemState::empty()),
        };
        let number = u
            .create("uwuwu", spec("тело против упавшего поиска"))
            .await
            .expect("сбой поиска не валит create");
        assert_eq!(number.number, 1, "issue создан — гард fail-open");
    }

    /// Холодный ящик (#1293, дельта-раунды 2–3): rename в тайтл закрытой
    /// вне снапшота строки — громкая ошибка (чужой номер в тексте);
    /// свой тайтл (тот же номер) холодным дублем не считается —
    /// идемпотентная правка легальна (обе ветки контракта пинятся).
    #[tokio::test]
    async fn rename_rejects_title_of_cold_row_but_allows_own() {
        // ветка отказа: чужой холодный номер — громкая ошибка с ним в тексте
        let fields = Arc::new(FakeFields::default());
        let board = Arc::new(FakeBoard {
            cells: std::sync::Mutex::default(),
            complexity_cells: std::sync::Mutex::default(),
            cold_hits: vec![1243],
            ..Default::default()
        });
        let u = TaskWriteUseCase {
            board: board.clone(),
            fields,
            boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
            clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
            state: Arc::new(crate::pipeline::tick_tests::MemState::empty()),
        };
        let p = TaskPatch {
            title: Some("тайтл архивной задачи".into()),
            ..Default::default()
        };
        let err = u
            .edit("uwuwu", 5, p)
            .await
            .expect_err("rename в холодный тайтл обязан отклоняться");
        assert!(
            err.to_string().contains("1243"),
            "ошибка называет холодный номер: {err}"
        );

        // ветка освобождения: cold содержит СОБСТВЕННЫЙ номер строки —
        // ретрай edit-конверта с тем же тайтлом легален (регресс до
        // !cold.is_empty() ломал бы идемпотентный rename — Low ревью)
        let board = Arc::new(FakeBoard {
            cells: std::sync::Mutex::default(),
            complexity_cells: std::sync::Mutex::default(),
            cold_hits: vec![5],
            ..Default::default()
        });
        let u = TaskWriteUseCase {
            board: board.clone(),
            fields: Arc::new(FakeFields::default()),
            boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
            clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
            state: Arc::new(crate::pipeline::tick_tests::MemState::empty()),
        };
        let p = TaskPatch {
            title: Some("тайтл архивной задачи".into()),
            ..Default::default()
        };
        u.edit("uwuwu", 5, p)
            .await
            .expect("свой номер в cold — rename проходит");
    }

    /// Красный тест бага #1232 → контракт #1258: create маршрутизирует
    /// automerge в board-порт (ячейки снапшота доски), не в fields.store —
    /// там она протухала до TTL (проба #1258: «обновлена», task_list
    /// показывает старое значение).
    #[tokio::test]
    async fn create_writes_automerge_value() {
        let fields = Arc::new(FakeFields::default());
        let (u, board) = writecase(fields.clone());
        u.create("uwuwu", spec("тело")).await.unwrap();
        let cells = board.cells.lock().expect("fake board").clone();
        assert_eq!(
            cells,
            vec![(1, None, Some(true), Some(false), None)],
            "create потерял automerge (мимо board-порта)"
        );
        // fields.store больше не несёт ячейку снапшота (Приоритет/Automerge —
        // единая точка записи board-адаптера); Тип остаётся нативным полем
        assert!(!fields
            .stored
            .lock()
            .expect("fake fields")
            .contains_key("Automerge"));
    }

    /// Выключенный automerge пишет off явно (состояние на носителе, не умолчание).
    #[tokio::test]
    async fn create_writes_automerge_off_when_disabled() {
        let fields = Arc::new(FakeFields::default());
        let (u, board) = writecase(fields);
        let mut s = spec("тело");
        s.automerge = false;
        u.create("uwuwu", s).await.unwrap();
        assert_eq!(
            board.cells.lock().expect("fake board").clone(),
            vec![(1, None, Some(false), Some(false), None)],
        );
    }

    /// Приоритет create — тот же board-порт (#1258).
    #[tokio::test]
    async fn create_writes_priority_to_board_port() {
        let fields = Arc::new(FakeFields::default());
        let (u, board) = writecase(fields);
        let mut s = spec("тело");
        s.priority = "low".into();
        u.create("uwuwu", s).await.unwrap();
        assert_eq!(
            board.cells.lock().expect("fake board").clone(),
            vec![(1, Some("low".into()), Some(true), Some(false), None)],
        );
    }

    #[tokio::test]
    async fn create_writes_regular_complexity_explicitly() {
        let fields = Arc::new(FakeFields::default());
        let (u, board) = writecase(fields);
        u.create("uwuwu", spec("тело")).await.unwrap();
        assert_eq!(
            board.complexity_cells.lock().expect("fake board").clone(),
            vec![(1, Some("regular".into()))],
            "create пишет дефолт явно — поле появляется на носителе с рождения"
        );
    }

    /// direct-create (#1357): строка рождается в In Progress, поля разбора
    /// create пишет явно (пустой priority → medium, automerge off — тул
    /// прокидывает), direct=on на board-порту (кеш-гигиена #1258).
    #[tokio::test]
    async fn create_direct_puts_row_in_progress_with_defaults() {
        let fields = Arc::new(FakeFields::default());
        let (u, board) = writecase(fields);
        let mut s = spec("прямое поручение");
        s.direct = true;
        s.automerge = false;
        u.create("uwuwu", s).await.unwrap();
        assert_eq!(
            board.cells.lock().expect("fake board").clone(),
            vec![(1, Some("medium".into()), Some(false), Some(true), None)],
            "direct: medium/off/on — решение разбора на носителе явно"
        );
        let carrier = board.carrier.lock().expect("fake carrier");
        assert_eq!(
            carrier.status,
            Status::InProgress,
            "direct-строка не застревает в Analys"
        );
        assert!(carrier.direct);
    }

    /// draft-create (#1922): поля разбора пишутся с рождения — подъём
    /// драфта сразу в In Progress минует гейт выхода из Analys, поэтому
    /// пустой Priority ушёл бы в конец очереди CUP (ревью #585).
    #[tokio::test]
    async fn create_draft_writes_parse_fields_and_stays_in_draft() {
        let fields = Arc::new(FakeFields::default());
        let (u, board) = writecase(fields);
        let mut s = spec("черновик агента");
        s.draft = true;
        u.create("uwuwu", s).await.unwrap();
        assert_eq!(
            board.cells.lock().expect("fake board").clone(),
            vec![(1, Some("medium".into()), Some(true), Some(false), None)],
            "draft: medium/on — поля разбора на носителе с рождения"
        );
        assert_eq!(
            board.carrier.lock().expect("fake carrier").status,
            Status::Draft,
            "draft-строка вне пайплайна"
        );
    }

    /// depth-create (#2163): ячейка глубины пишется на board-порт явно,
    /// когда аргумент передан; строка — обычная Analys (вход рукой).
    #[tokio::test]
    async fn create_depth_writes_cell_and_stays_in_analys() {
        let fields = Arc::new(FakeFields::default());
        let (u, board) = writecase(fields);
        let mut s = spec("тело");
        s.depth = Some(Depth::Fast);
        u.create("uwuwu", s).await.unwrap();
        assert_eq!(
            board.cells.lock().expect("fake board").clone(),
            vec![(1, None, Some(true), Some(false), Some("fast".into()))],
            "depth fast пишется явно — состояние на носителе"
        );
        let carrier = board.carrier.lock().expect("fake carrier");
        assert_eq!(
            carrier.status,
            Status::Empty,
            "строка с укороченной глубиной не уходит в In Progress сама"
        );
        assert_eq!(carrier.depth.as_deref(), Some("fast"));
    }

    /// direct + не-Полная глубина взаимоисключающи (#2163): отказ громкий,
    /// строка не рождается.
    #[tokio::test]
    async fn create_direct_and_short_depth_conflict() {
        let fields = Arc::new(FakeFields::default());
        let (u, _) = writecase(fields);
        let mut s = spec("тело");
        s.direct = true;
        s.depth = Some(Depth::Fast);
        let res = u.create("uwuwu", s).await;
        assert!(res.is_err(), "direct + fast — отказ");
    }

    /// Обычная create-строка — канон как был: Analys (set_status не звался),
    /// direct off на носителе, priority не пишется (гейт требует явности).
    #[tokio::test]
    async fn create_ordinary_row_stays_in_analys() {
        let fields = Arc::new(FakeFields::default());
        let (u, board) = writecase(fields);
        u.create("uwuwu", spec("тело")).await.unwrap();
        assert_eq!(
            board.cells.lock().expect("fake board").clone(),
            vec![(1, None, Some(true), Some(false), None)],
            "direct off пишется явно — состояние на носителе"
        );
        assert_eq!(
            board.carrier.lock().expect("fake carrier").status,
            Status::Empty,
            "set_status для обычной строки не вызывается"
        );
    }

    /// Тип уезжает в POST create нативным именем (#1271): маппинг канона
    /// в словарь issue Type и дефолт Feature (канон create) — на носителе.
    /// (tester #1383: пины восстановлены из master — ребейз унёс их вместе
    /// с kind-капчей фейка; на ветке тот же контракт накрыт только на
    /// MCP-поверхности, usecase-уровень остался голым.)
    #[tokio::test]
    async fn create_carries_native_issue_type() {
        let fields = Arc::new(FakeFields::default());
        let (u, board) = writecase(fields.clone());
        let mut s = spec("тело");
        s.kind = Some(TaskType::Bug);
        u.create("uwuwu", s).await.unwrap();
        assert_eq!(
            board.carrier.lock().expect("fake carrier").kind,
            Some(TaskType::Bug),
            "Bug → нативный «Bug» в POST, носитель читает парс"
        );

        let (u, board) = writecase(fields.clone());
        u.create("uwuwu", spec("без типа")).await.unwrap();
        assert_eq!(
            board.carrier.lock().expect("fake carrier").kind,
            Some(TaskType::Feature),
            "None → дефолт feature канона create"
        );
    }

    /// edit(type): нативный issue Type записан и подтверждён контрольным
    /// чтением (#1271, честная квитанция #1331).
    #[tokio::test]
    async fn edit_kind_is_verified_by_carrier_read() {
        let fields = Arc::new(FakeFields::default());
        let (u, board) = writecase(fields);
        u.edit(
            "uwuwu",
            1,
            TaskPatch {
                kind: Some(TaskType::Refactoring),
                ..Default::default()
            },
        )
        .await
        .expect("edit type доставлен");
        assert_eq!(
            board.carrier.lock().expect("fake carrier").kind,
            Some(TaskType::Refactoring),
        );
    }

    /// Фантомный edit(type): PATCH «принят», носитель типа не видит —
    /// громкий отказ с вычисленным перечнем («mismatched: type»).
    #[tokio::test]
    async fn phantom_edit_kind_is_loud() {
        let fields = Arc::new(FakeFields::default());
        let u = writecase_carrier(fields, true, false);
        let err = u
            .edit(
                "uwuwu",
                1,
                TaskPatch {
                    kind: Some(TaskType::Docs),
                    ..Default::default()
                },
            )
            .await
            .expect_err("фантомный edit type — громкий отказ");
        let text = err.to_string();
        assert!(text.contains("was not confirmed"), "текст отказа: {text}");
        assert!(
            text.contains("mismatched: type"),
            "перечень несошедших ключей вычислен: {text}"
        );
    }

    /// task_edit(automerge) — инструмент до-пометки старых строк (#1232):
    /// маршрутизация в board-порт (#1258).
    #[tokio::test]
    async fn edit_patches_automerge() {
        let fields = Arc::new(FakeFields::default());
        let (u, board) = writecase(fields);
        u.edit(
            "uwuwu",
            1,
            TaskPatch {
                automerge: Some(false),
                ..TaskPatch::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            board.cells.lock().expect("fake board").clone(),
            vec![(1, None, Some(false), None, None)],
            "edit direct не пишет — флаг create-only (#1357)"
        );
    }

    /// #2163: глубина правится на живой строке через board-порт
    /// (read-your-writes #1258) и подтверждается чтением носителя.
    #[tokio::test]
    async fn edit_patches_depth_and_verifies_carrier() {
        let fields = Arc::new(FakeFields::default());
        let (u, board) = writecase(fields);
        board.carrier.lock().expect("fake carrier").status = Status::InProgress;
        u.edit(
            "uwuwu",
            1,
            TaskPatch {
                depth: Some(Depth::Fast),
                ..TaskPatch::default()
            },
        )
        .await
        .expect("edit depth");
        assert_eq!(
            board.cells.lock().expect("fake board").clone(),
            vec![(1, None, None, None, Some("fast".into()))],
            "глубина пишется тем же портом, что direct на create"
        );
        assert_eq!(
            board.carrier.lock().expect("fake carrier").depth.as_deref(),
            Some("fast")
        );
    }

    /// #2163: фантомный edit(depth) — громкий отказ по контрольному
    /// чтению, перечень называет ключ.
    #[tokio::test]
    async fn phantom_edit_depth_is_loud() {
        let fields = Arc::new(FakeFields::default());
        let u = writecase_carrier(fields, true, false);
        let err = u
            .edit(
                "uwuwu",
                1,
                TaskPatch {
                    depth: Some(Depth::Fast),
                    ..Default::default()
                },
            )
            .await
            .expect_err("фантомный edit depth — громкий отказ");
        let text = err.to_string();
        assert!(
            text.contains("mismatched: depth"),
            "перечень несошедших ключей: {text}"
        );
    }

    /// #2163: отказ по паре Direct × глубина — на уровне юзкейса, до мутаций.
    #[tokio::test]
    async fn edit_depth_refused_on_direct_row() {
        let fields = Arc::new(FakeFields::default());
        fields
            .stored
            .lock()
            .expect("fake fields")
            .insert(naming::F_DIRECT.into(), "on".into());
        let (u, board) = writecase(fields);
        board.carrier.lock().expect("fake carrier").status = Status::InProgress;
        let err = u
            .edit(
                "uwuwu",
                1,
                TaskPatch {
                    depth: Some(Depth::Fast),
                    ..Default::default()
                },
            )
            .await
            .expect_err("direct + fast — отказ");
        assert!(err.to_string().contains("mutually exclusive"), "{err}");
        assert!(board.cells.lock().expect("fake board").is_empty());
    }

    /// #2163: пара direct × глубина судится по результирующим значениям —
    /// снятие direct вместе с сужением глубины проходит (патч сильнее
    /// носителя, принцип #654).
    #[tokio::test]
    async fn edit_direct_off_with_short_depth_passes() {
        let fields = Arc::new(FakeFields::default());
        fields
            .stored
            .lock()
            .expect("fake fields")
            .insert(naming::F_DIRECT.into(), "on".into());
        let (u, board) = writecase(fields);
        board.carrier.lock().expect("fake carrier").status = Status::InProgress;
        board.carrier.lock().expect("fake carrier").direct = true;
        u.edit(
            "uwuwu",
            1,
            TaskPatch {
                direct: Some(false),
                depth: Some(Depth::Lite),
                ..Default::default()
            },
        )
        .await
        .expect("результирующая пара легальна — правка проходит");
        assert_eq!(
            board.cells.lock().expect("fake board").clone(),
            vec![(1, None, None, Some(false), Some("lite".into()))]
        );
    }

    /// #2163: отказ по классу Draft и по тест-контуру — тот же гард.
    #[tokio::test]
    async fn edit_depth_refused_on_draft_and_testing_rows() {
        for (status, needle) in [
            (Status::Draft, "Draft row"),
            (Status::Testing, "testing contour"),
            (Status::ReviewTesting, "testing contour"),
        ] {
            let (u, board) = writecase(Arc::new(FakeFields::default()));
            board.carrier.lock().expect("fake carrier").status = status;
            let err = u
                .edit(
                    "uwuwu",
                    1,
                    TaskPatch {
                        depth: Some(Depth::Fast),
                        ..Default::default()
                    },
                )
                .await
                .expect_err("класс/стадия запрещают глубину");
            assert!(err.to_string().contains(needle), "{status:?}: {err}");
            assert!(board.cells.lock().expect("fake board").is_empty());
        }
    }

    /// task_edit(priority) — тот же порт (#1258).
    #[tokio::test]
    async fn edit_patches_priority() {
        let fields = Arc::new(FakeFields::default());
        let (u, board) = writecase(fields);
        u.edit(
            "uwuwu",
            1,
            TaskPatch {
                priority: Some("high".into()),
                ..TaskPatch::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            board.cells.lock().expect("fake board").clone(),
            vec![(1, Some("high".into()), None, None, None)],
        );
    }

    #[tokio::test]
    async fn edit_patches_complexity_and_verifies_carrier() {
        let fields = Arc::new(FakeFields::default());
        let (u, board) = writecase(fields);
        u.edit(
            "uwuwu",
            1,
            TaskPatch {
                complexity: Some("high".into()),
                ..TaskPatch::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            board.complexity_cells.lock().expect("fake board").clone(),
            vec![(1, Some("high".into()))]
        );
        assert_eq!(
            board
                .carrier
                .lock()
                .expect("fake carrier")
                .complexity
                .as_deref(),
            Some("high"),
            "контрольное чтение видит записанную сложность"
        );
    }

    /// TaskPatch с одним automerge непуст — пустой патч не глотается.
    #[test]
    fn patch_with_automerge_is_not_empty() {
        let p = TaskPatch {
            automerge: Some(true),
            ..TaskPatch::default()
        };
        assert!(!p.is_empty());
    }

    #[test]
    fn patch_is_empty_only_when_no_field_is_set() {
        // дефолтный патч — менять нечего
        assert!(TaskPatch::default().is_empty());
        // каждое заполненное поле в отдельности делает патч непустым
        let cases = [
            TaskPatch {
                status: Some(Status::Todo),
                ..TaskPatch::default()
            },
            TaskPatch {
                branch: Some("work/x".into()),
                ..TaskPatch::default()
            },
            TaskPatch {
                pr: Some("https://example.test/pull/1".into()),
                ..TaskPatch::default()
            },
            TaskPatch {
                priority: Some("high".into()),
                ..TaskPatch::default()
            },
            TaskPatch {
                title: Some("новый тайтл".into()),
                ..TaskPatch::default()
            },
        ];
        for patch in &cases {
            assert!(!patch.is_empty(), "патч с {patch:?} не пуст");
        }
    }

    #[test]
    fn create_body_no_duplicate_h2() {
        // инцидент #1149: агент шлёт тело в канон-форме — скелет не дублируется
        let canon = "## Постановка\n\nТекст.";
        assert_eq!(
            render_create_body(&spec(canon)).expect("рендер"),
            "## Постановка\n\nТекст.\n"
        );
        assert_eq!(
            render_create_body(&spec(canon))
                .expect("рендер")
                .matches("## Постановка")
                .count(),
            1
        );
        // голый текст — скелет добавляется
        assert_eq!(
            render_create_body(&spec("просто текст")).expect("рендер"),
            "## Постановка\n\nпросто текст\n"
        );
        // пустое тело — тайтл как постановка
        assert_eq!(
            render_create_body(&spec("")).expect("рендер"),
            "## Постановка\n\nt\n"
        );
    }

    #[test]
    fn create_body_strips_fm() {
        // инцидент #1151: дример скопировал fm-шапку старого канона —
        // граница вырезает fm независимо от дисциплины агента
        let with_fm = "---\nstatus: Draft\npriority: medium\n---\n## Постановка\n\nТекст.";
        let out = render_create_body(&spec(with_fm)).expect("рендер");
        assert!(!out.contains("status:"), "fm вырезан: {out}");
        assert_eq!(out.matches("## Постановка").count(), 1);
    }

    #[test]
    fn create_body_strips_full_card_header() {
        // #1632: task_create идёт через тот же гард — копия карточки
        // task_get (тайтл-строка + fm) в body_md срезается на границе
        let card_copy = "#1526 t — In Progress\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\n\n## Постановка\n\nТекст.";
        let out = render_create_body(&spec(card_copy)).expect("рендер");
        assert!(!out.contains("--- fm ---"), "шапка вырезана: {out}");
        assert!(!out.contains("#1526"), "тайтл-строка вырезана: {out}");
        assert_eq!(out, "## Постановка\n\nТекст.\n");
    }

    #[test]
    fn create_body_strips_task_get_header_without_trailing_newline() {
        let header = "--- fm ---\nbranch: x\npr: y\nautomerge: true\ndirect: false\nfact_track: false\ntype: feature\nbody_hash: h\nbody_bytes: 66";
        let out = render_create_body(&spec(header)).expect("рендер");
        assert!(
            !out.contains("body_bytes"),
            "остаток шапки не становится телом: {out}"
        );
    }

    /// task_create: CRLF-копия карточки в body даёт чистое тело новой
    /// задачи — тот же гард на втором входе записи.
    #[test]
    fn create_body_strips_crlf_card_header() {
        let card = "#1526 t — In Progress\r\n\r\n--- fm ---\r\nbranch: b\r\npr: —\r\nautomerge: true\r\ndirect: false\r\nfact_track: false\r\ntype: bug\r\nbody_hash: h\r\n\r\n## Постановка\r\nТекст.";
        let out = render_create_body(&spec(card)).expect("рендер");
        assert_eq!(out, "## Постановка\r\nТекст.\n", "тело без шапки: {out}");
    }

    /// Дисплей-шапка task_get срезается на границе записи (fm-стек
    /// инцидента #1331: агент копирует вывод task_get назад в task_body).
    /// Все четыре формы рендера — актуальная (#1604+#1631, fact_track и
    /// body_bytes) и три легаси (#1631+, #1271+, до #1271).
    #[test]
    fn task_get_display_header_is_stripped() {
        // актуальный рендер (#1604+#1631): 8 ключей, body_bytes последним
        let md = "--- fm ---\nbranch: work/task-1604\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: 9de430c691c92328\nbody_bytes: 36\n\n## Постановка\nтекст";
        assert_eq!(strip_task_get_header(md), "## Постановка\nтекст");
        // легаси #1631..#1604: 7 ключей, fact_track без body_bytes
        let md_legacy7 = "--- fm ---\nbranch: work/task-1331\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: —\nbody_hash: 9de430c691c92328\n\n## Постановка\nтекст";
        assert_eq!(strip_task_get_header(md_legacy7), "## Постановка\nтекст");
        // легаси #1271..#1631: 6 ключей, без fact_track/body_bytes
        let md_legacy6 = "--- fm ---\nbranch: x\npr: —\nautomerge: true\ndirect: false\ntype: bug\nbody_hash: h\n\n## Т";
        assert_eq!(strip_task_get_header(md_legacy6), "## Т");
        // легаси до #1271: 5 ключей, без type
        let md_legacy5 = "--- fm ---\nbranch: work/task-1331\npr: —\nautomerge: true\ndirect: false\nbody_hash: 9de430c691c92328\n\n## Постановка\nтекст";
        assert_eq!(strip_task_get_header(md_legacy5), "## Постановка\nтекст");
    }

    /// fm-стек из чистых fm-блоков, без тайтл-строк (#1331): форма A
    /// тоже применяется циклически — срезаются все слои, не только
    /// первый.
    #[test]
    fn task_get_stacked_fm_blocks_are_stripped() {
        let fm = "--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\n\n";
        let md = format!("{fm}{fm}## Постановка\nтело");
        assert_eq!(strip_task_get_header(&md), "## Постановка\nтело");
    }

    /// Полная копия карточки (#1632): тайтл-строка рендера + пустая
    /// строка + fm-блок — срезается целиком, на носителе тело.
    #[test]
    fn task_get_full_card_copy_is_stripped() {
        let md = "#1526 Bug: гардин молчит — In Progress\n\n--- fm ---\nbranch: work/task-1526\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: 9de430c691c92328\n\n## Постановка\nтекст";
        assert_eq!(strip_task_get_header(md), "## Постановка\nтекст");
    }

    /// Полная копия карточки без тела — срезается в пустоту (пустой
    /// эффективный контент → отказ #1572 на границе записи).
    #[test]
    fn task_get_full_card_without_body_strips_to_empty() {
        let md = "#1526 t — In Progress\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\n\n";
        assert_eq!(strip_task_get_header(md), "");
    }

    /// fm-стек (#1331): подряд идущие шапки карточек срезаются все.
    #[test]
    fn task_get_stacked_card_headers_are_stripped() {
        let layer = |title: &str| {
            format!(
                "{title}\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: \
                 false\nfact_track: false\ntype: bug\nbody_hash: h\n\n"
            )
        };
        let md = format!(
            "{}{}{}## Постановка\nтело",
            layer("#1 t — In Progress"),
            layer("#2 t — Design"),
            layer("#3 t — Todo"),
        );
        assert_eq!(strip_task_get_header(&md), "## Постановка\nтело");
    }

    /// Смешанный стек: внешний слой легаси-7 (fact_track без
    /// body_bytes) + внутренний легаси-6 (без fact_track) — срезаются
    /// ОБА: легаси-наборы приземлились с #506 (#1604 в мастере), страж
    /// границы перевёрнут (решение 6 плана #1632). Актуальная
    /// восьмиключевая форма — в пинах ниже.
    #[test]
    fn task_get_stacked_mixed_render_and_legacy_layers_are_stripped() {
        let fresh = "#1 t — In Progress\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\n\n";
        let legacy = "#2 t — Todo\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\ntype: bug\nbody_hash: h\n\n";
        let md = format!("{fresh}{legacy}## Тело");
        assert_eq!(strip_task_get_header(&md), "## Тело");
    }

    /// Карточка актуального рендера (#2163): девять ключей, `body_bytes`
    /// последним, `depth` на месте `fact_track`.
    fn card_copy_current(title: &str) -> String {
        format!(
            "{title}\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: \
             false\ndepth: full\ncomplexity: regular\ntype: bug\nbody_hash: h\nbody_bytes: 42\n\n## Постановка\nтекст"
        )
    }

    /// Карточка поколения #1689..#2163 — `fact_track` + `complexity`.
    /// Поколение живое: сессии, заспавненные до деплоя, цитируют такие
    /// карточки, и правка тела по ним обязана срезаться молча.
    fn card_copy_previous(title: &str) -> String {
        format!(
            "{title}\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: \
             false\nfact_track: false\ncomplexity: regular\ntype: bug\nbody_hash: h\nbody_bytes: 42\n\n## Постановка\nтекст"
        )
    }

    #[test]
    fn task_get_fresh_render_card_copy_is_stripped() {
        let md = card_copy_current("#1632 t — In Progress");
        assert_eq!(strip_task_get_header(&md), "## Постановка\nтекст");
    }

    /// Карточка предыдущего поколения (с `fact_track`) — под отдельным
    /// пином: зеркало рендера обязано срезать каждое поколение, а не
    /// только актуальное.
    #[test]
    fn task_get_previous_render_with_fact_track_is_stripped() {
        let md = card_copy_previous("#1689 t — In Progress");
        assert_eq!(strip_task_get_header(&md), "## Постановка\nтекст");
    }

    /// Прежний рендер (8 ключей, без complexity) остаётся читаемым:
    /// карточки, скопированные до #1689, не уезжают телом.
    #[test]
    fn task_get_previous_render_still_strips_as_legacy() {
        let md = "#1526 t — In Progress\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\nbody_bytes: 42\n\n## Постановка\nтекст";
        assert_eq!(strip_task_get_header(md), "## Постановка\nтекст");
    }

    /// Терминатор «конец входа» (#1604) в форме B: шапка актуального
    /// рендера без хвостового переноса срезается в пустоту — на границе
    /// записи это отказ #1572.
    #[test]
    fn task_get_fresh_render_card_without_newline_strips_to_empty() {
        let md = "#1632 t — In Progress\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\ndepth: full\ncomplexity: regular\ntype: bug\nbody_hash: h\nbody_bytes: 42";
        assert_eq!(strip_task_get_header(md), "");
    }

    /// Стек: внешний слой актуального рендера (8 ключей) + внутренний
    /// легаси-6 — срез циклом, на носителе тело.
    #[test]
    fn task_get_stacked_fresh_render_and_legacy_layers_are_stripped() {
        let fresh = "#1 t — In Progress\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\nbody_bytes: 42\n\n";
        let legacy = "#2 t — Todo\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\ntype: bug\nbody_hash: h\n\n";
        let md = format!("{fresh}{legacy}## Тело");
        assert_eq!(strip_task_get_header(&md), "## Тело");
    }

    /// Шапка без хвостового переноса срезается: терминатор последнего
    /// ключа — конец входа (#1604), дельта приземлилась с #506.
    #[test]
    fn task_get_header_without_trailing_newline_is_stripped() {
        let md = "--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h";
        assert_eq!(strip_task_get_header(md), "");
    }

    /// Карточка рендера с заданной тайтл-строкой и валидным fm-блоком:
    /// всё, кроме самой тайтл-строки, удовлетворяет форме B — падение
    /// теста однозначно называет сломанный барьер тайтла.
    fn card_copy_with_title(title: &str) -> String {
        format!(
            "{title}\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: \
             false\nfact_track: false\ntype: bug\nbody_hash: h\n\n## Постановка\nтекст"
        )
    }

    /// fm-блока за тайтлом нет — не карточка, вход цел.
    #[test]
    fn task_get_title_without_fm_block_is_kept() {
        let md = "#1526 t — In Progress\n\n## Постановка\nтекст";
        assert_eq!(strip_task_get_header(md), md);
    }

    /// Пустой строки перед fm нет — не карточка, вход цел.
    #[test]
    fn task_get_title_without_blank_line_before_fm_is_kept() {
        let md = "#1526 t — In Progress\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\n\nтекст";
        assert_eq!(strip_task_get_header(md), md);
    }

    /// CRLF-карточка (#1637): тот же слой шапки срезается с обоими
    /// переносами; байты тела (здесь CRLF) не меняются.
    #[test]
    fn task_get_crlf_card_header_is_stripped() {
        let md = "#1526 t — In Progress\r\n\r\n--- fm ---\r\nbranch: b\r\npr: —\r\nautomerge: true\r\ndirect: false\r\nfact_track: false\r\ntype: bug\r\nbody_hash: h\r\n\r\n## Постановка\r\nтекст";
        assert_eq!(strip_task_get_header(md), "## Постановка\r\nтекст");
    }

    /// Все четыре набора ключей рендера срезаются и в CRLF-форме.
    #[test]
    fn task_get_crlf_display_header_variants_are_stripped() {
        let as_crlf = |md: &str| md.replace('\n', "\r\n");
        let fresh = "--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\nbody_bytes: 42\n\n## Тело";
        let legacy7 = "--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\n\n## Тело";
        let legacy6 = "--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\ntype: bug\nbody_hash: h\n\n## Тело";
        let legacy5 =
            "--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nbody_hash: h\n\n## Тело";
        for md in [fresh, legacy7, legacy6, legacy5] {
            let crlf = as_crlf(md);
            assert_eq!(strip_task_get_header(&crlf), "## Тело", "форма: {crlf}");
        }
    }

    /// Терминатор конца входа работает и в CRLF: последний ключ без
    /// переноса срезает шапку целиком.
    #[test]
    fn task_get_crlf_header_without_trailing_newline_strips_to_empty() {
        let md = "#1637 t — In Progress\r\n\r\n--- fm ---\r\nbranch: b\r\npr: —\r\nautomerge: true\r\ndirect: false\r\nfact_track: false\r\ntype: bug\r\nbody_hash: h\r\nbody_bytes: 42";
        assert_eq!(strip_task_get_header(md), "");
    }

    /// Одна политика хвоста для LF и CRLF: все ведущие пустые строки
    /// после последнего ключа снимаются, паритет с живым кодом.
    #[test]
    fn task_get_blank_tail_lines_are_stripped_in_both_line_endings() {
        let lf = "--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\n\n\n\n## Тело";
        let crlf = lf.replace('\n', "\r\n");
        assert_eq!(strip_task_get_header(lf), "## Тело");
        assert_eq!(strip_task_get_header(&crlf), "## Тело");
    }

    /// CRLF-стек: актуальный слой и легаси-слой срезаются оба.
    #[test]
    fn task_get_crlf_mixed_stack_is_stripped() {
        let fresh = "#1 t — In Progress\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\nbody_bytes: 42\n\n";
        let legacy = "#2 t — Todo\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\ntype: bug\nbody_hash: h\n\n";
        let md = format!("{fresh}{legacy}## Тело").replace('\n', "\r\n");
        assert_eq!(strip_task_get_header(&md), "## Тело");
    }

    /// CRLF-близнецы LF-барьеров: без пустой строки, не-рендер-тайтл и
    /// fm в середине текста не трогаются.
    #[test]
    fn task_get_crlf_barriers_are_kept() {
        let no_blank = "#1526 t — In Progress\r\n--- fm ---\r\nbranch: b\r\npr: —\r\nautomerge: true\r\ndirect: false\r\nfact_track: false\r\ntype: bug\r\nbody_hash: h\r\n\r\nтекст";
        assert_eq!(strip_task_get_header(no_blank), no_blank);
        let not_title = "## Постановка\r\n\r\n--- fm ---\r\nbranch: b\r\npr: —\r\nautomerge: true\r\ndirect: false\r\nfact_track: false\r\ntype: bug\r\nbody_hash: h\r\n\r\nтекст";
        assert_eq!(strip_task_get_header(not_title), not_title);
        let in_middle = "## Секция\r\n\r\n--- fm ---\r\nbranch: x\r\npr: y\r\nautomerge: true\r\ndirect: false\r\nfact_track: false\r\ntype: —\r\nbody_hash: h\r\n\r\nтекст";
        assert_eq!(strip_task_get_header(in_middle), in_middle);
    }

    /// Тестер #1637 (Low код-ревью): CRLF-близнецы барьеров «тайтл без
    /// fm-блока» и не-рендер-тайтла (нет `#` / нет разделителя статуса)
    /// не срезаются — путь, где тайтл и пустая строка проходят, а срез
    /// останавливается на маркере, оставался без пина.
    #[test]
    fn task_get_crlf_title_barriers_are_kept() {
        let no_fm = "#1526 t — In Progress\r\n\r\n## Постановка\r\nтекст";
        assert_eq!(strip_task_get_header(no_fm), no_fm);
        for title in ["1526 t — In Progress", "#1526 t In Progress"] {
            let md = card_copy_with_title(title).replace('\n', "\r\n");
            assert_eq!(
                strip_task_get_header(md.as_str()),
                md.as_str(),
                "тайтл: {title}"
            );
        }
    }

    /// Тестер #1637 (Low код-ревью): форма A без хвостового переноса
    /// срезается и в CRLF — паритет с LF-пином для всех четырёх наборов.
    #[test]
    fn task_get_crlf_form_a_without_trailing_newline_strips_to_empty() {
        let h8 = "--- fm ---\r\nbranch: x\r\npr: y\r\nautomerge: true\r\ndirect: false\r\nfact_track: false\r\ntype: feature\r\nbody_hash: h\r\nbody_bytes: 66";
        let h7 = "--- fm ---\r\nbranch: x\r\npr: y\r\nautomerge: true\r\ndirect: false\r\nfact_track: false\r\ntype: bug\r\nbody_hash: h";
        let h6 = "--- fm ---\r\nbranch: x\r\npr: y\r\nautomerge: true\r\ndirect: false\r\ntype: bug\r\nbody_hash: h";
        let h5 =
            "--- fm ---\r\nbranch: x\r\npr: y\r\nautomerge: true\r\ndirect: false\r\nbody_hash: h";
        for md in [h8, h7, h6, h5] {
            assert_eq!(strip_task_get_header(md), "", "форма: {md}");
        }
    }

    /// Тестер #1637 (Low код-ревью): переносы строк в шапке независимы —
    /// смешанный LF/CRLF-слой срезается, байты тела не меняются.
    #[test]
    fn task_get_mixed_line_endings_header_is_stripped() {
        let md = "#1526 t — In Progress\r\n\n--- fm ---\r\nbranch: b\npr: —\r\nautomerge: true\ndirect: false\r\nfact_track: false\ntype: bug\r\nbody_hash: h\n\n## Постановка\r\nтекст\n";
        assert_eq!(strip_task_get_header(md), "## Постановка\r\nтекст\n");
    }

    /// «Тайтл» не рендер-формы (## Постановка) — вход цел.
    #[test]
    fn task_get_non_render_title_is_kept() {
        let md = "## Постановка\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\n\nтекст";
        assert_eq!(strip_task_get_header(md), md);
    }

    /// Барьер решётки: тайтл без `#` — не рендер; вход цел.
    #[test]
    fn task_get_title_without_hash_is_kept() {
        let md = card_copy_with_title("1526 t — In Progress");
        assert_eq!(strip_task_get_header(md.as_str()), md.as_str());
    }

    /// Барьер « — »: тайтл без разделителя статуса — не рендер.
    #[test]
    fn task_get_title_without_dash_separator_is_kept() {
        let md = card_copy_with_title("#1526 t In Progress");
        assert_eq!(strip_task_get_header(md.as_str()), md.as_str());
    }

    /// Барьер цифр: тайтл без номера — не рендер.
    #[test]
    fn task_get_title_without_digits_is_kept() {
        let md = card_copy_with_title("# — In Progress");
        assert_eq!(strip_task_get_header(md.as_str()), md.as_str());
    }

    /// Барьер пробела после номера: `#1526t` — не рендер.
    #[test]
    fn task_get_title_without_space_after_digits_is_kept() {
        let md = card_copy_with_title("#1526t — In Progress");
        assert_eq!(strip_task_get_header(md.as_str()), md.as_str());
    }

    #[test]
    fn task_get_header_in_middle_is_kept() {
        let md =
            "## Секция\n\n--- fm ---\nbranch: x\npr: y\nautomerge: true\ndirect: false\nfact_track: false\ntype: —\nbody_hash: h\n\nтекст";
        assert_eq!(
            strip_task_get_header(md),
            md,
            "«шапка» в середине тела — не наша граница"
        );
    }

    #[test]
    fn task_get_header_only_without_trailing_newline_strips_to_empty() {
        let h8 = "--- fm ---\nbranch: x\npr: y\nautomerge: true\ndirect: false\nfact_track: false\ntype: feature\nbody_hash: h\nbody_bytes: 66";
        assert_eq!(strip_task_get_header(h8), "");
        let h7 = "--- fm ---\nbranch: x\npr: y\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h";
        assert_eq!(strip_task_get_header(h7), "");
        let h6 =
            "--- fm ---\nbranch: x\npr: y\nautomerge: true\ndirect: false\ntype: bug\nbody_hash: h";
        assert_eq!(strip_task_get_header(h6), "");
        let h5 = "--- fm ---\nbranch: x\npr: y\nautomerge: true\ndirect: false\nbody_hash: h";
        assert_eq!(strip_task_get_header(h5), "");
    }

    #[test]
    fn task_get_header_partial_or_foreign_is_kept() {
        // неполный набор ключей — не рендер task_get
        let md = "--- fm ---\nbranch: x\npr: y\n\n## Тело";
        assert_eq!(strip_task_get_header(md), md);
        // посторонняя строка в «шапке» — не трогаем
        let md2 = "--- fm ---\nbranch: x\nслучайная строка\nautomerge: true\nbody_hash: h\n\n## Т";
        assert_eq!(strip_task_get_header(md2), md2);
        // валидный fm старого канона — это fm_lite, не дисплей-шапка
        let md3 = "---\ntitle: x\n---\nтекст";
        assert_eq!(strip_task_get_header(md3), md3);
        // лишний посторонний ключ в наборе — не рендер (актуальная
        // 8-ключевая форма с чужой строкой между type и body_hash)
        let md4 = "--- fm ---\nbranch: x\npr: y\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nслучайная строка\nbody_hash: h\nbody_bytes: 1\n\n## Т";
        assert_eq!(strip_task_get_header(md4), md4);
    }

    // --- Честные квитанции: контрольное чтение носителя (#1331) ---

    /// Красный класс инцидента #1331: мутация отвечает успехом, носитель
    /// не меняется — task_body обязан отказывать громко, а не рапортовать
    /// квитанцию о недоставленном теле.
    #[tokio::test]
    async fn phantom_body_write_is_loud() {
        let u = writecase_carrier(Arc::new(FakeFields::default()), true, false);
        let err = u
            .set_body("uwuwu", 1, Some("## Новое тело\n"))
            .await
            .expect_err("фантомная запись тела — громкий отказ");
        assert!(
            err.to_string().contains("was not confirmed"),
            "текст отказа: {err}"
        );
    }

    /// Коммент: пост «принят» с id, лента носителя его не содержит — громко.
    #[tokio::test]
    async fn phantom_comment_is_loud() {
        let u = writecase_carrier(Arc::new(FakeFields::default()), true, false);
        let err = u
            .comment(1, "probe-1331", None)
            .await
            .expect_err("фантомный коммент — громкий отказ");
        assert!(
            err.to_string().contains("was not confirmed"),
            "текст отказа: {err}"
        );
    }

    /// edit с полями: ветка записана, носитель её не видит — громко.
    /// Пин на вычисленный перечень («не сошлись: ветка») — регресс к
    /// статичному тексту без контрольного перечитывания ловится здесь
    /// (раунд 2 ревью #1331: вербикт-подстроки — живая практика репо).
    #[tokio::test]
    async fn phantom_edit_fields_are_loud() {
        let u = writecase_carrier(Arc::new(FakeFields::default()), true, false);
        let err = u
            .edit(
                "uwuwu",
                1,
                TaskPatch {
                    branch: Some("work/task-1".into()),
                    ..Default::default()
                },
            )
            .await
            .expect_err("фантомный edit — громкий отказ");
        let text = err.to_string();
        assert!(text.contains("was not confirmed"), "текст отказа: {text}");
        assert!(
            text.contains("mismatched: branch"),
            "перечень несошедших ключей вычислен, не статичен: {text}"
        );
    }

    /// rename: тайтл записан, носитель отдаёт старый — громко (находка
    /// Common ревью плана: rename в скоупе честных квитанций).
    #[tokio::test]
    async fn phantom_rename_is_loud() {
        let u = writecase_carrier(Arc::new(FakeFields::default()), true, false);
        let err = u
            .edit(
                "uwuwu",
                1,
                TaskPatch {
                    title: Some("новый тайтл".into()),
                    ..Default::default()
                },
            )
            .await
            .expect_err("фантомный rename — громкий отказ");
        assert!(
            err.to_string().contains("was not confirmed"),
            "текст отказа: {err}"
        );
    }

    /// Blind-ветка (ADR-093): носитель не читается — успех с непроверенной
    /// квитанцией от отправленного тела; ретрай мутации не навязывается.
    #[tokio::test]
    async fn blind_body_warns_and_reports_sent_body() {
        let u = writecase_carrier(Arc::new(FakeFields::default()), false, true);
        let r = u.set_body("uwuwu", 1, Some("## Тело\n")).await.unwrap();
        assert!(!r.verified, "непроверенная квитанция");
        assert_eq!(r.body_hash, md_section::body_hash("## Тело\n"));
        assert_eq!(r.body_size, "## Тело\n".len());
    }

    /// Честный носитель: квитанция от прочитанного с носителя.
    #[tokio::test]
    async fn honest_body_receipt_carries_carrier_body() {
        let u = writecase_carrier(Arc::new(FakeFields::default()), false, false);
        let r = u.set_body("uwuwu", 1, Some("## Тело\n")).await.unwrap();
        assert!(r.verified, "квитанция с контрольным чтением");
        assert_eq!(r.body_hash, md_section::body_hash("## Тело\n"));
    }

    /// Честный носитель: коммент найден в ленте — успех.
    #[tokio::test]
    async fn honest_comment_is_verified() {
        let u = writecase_carrier(Arc::new(FakeFields::default()), false, false);
        u.comment(1, "текст", None)
            .await
            .expect("доставленный коммент");
    }

    // ==== общий предикат ленты: гард парности и срез не расходятся (#2156 Low) ====

    #[test]
    fn comments_tail_predicate_agrees_with_strip() {
        let marker = "--- comments (latest 1 of 1) ---";
        let without = format!("## П\n\n{marker}\n```\nнезакрытый фенс\n");
        assert_eq!(
            strip_comments_tail(&without),
            without,
            "маркер без записей остаётся телом"
        );
        let lines: Vec<&str> = without.lines().collect();
        assert!(!comments_tail_starts_at(&lines, 2, false));

        let with = format!("## П\n\n{marker}\n---\n2026-11-24T04:59:18Z\nкоммент\n");
        let lines: Vec<&str> = with.lines().collect();
        assert!(comments_tail_starts_at(&lines, 2, false));
        assert!(
            !strip_comments_tail(&with).contains("latest"),
            "распознанная лента срезается"
        );
    }

    // ==== гарды write-path тел (#1572) — кромки юнит-уровня ====

    /// Порог сжатия: новое < 70% старого — отказ; ровно на пороге —
    /// запись (граница зафиксирована, целочисленная арифметика).
    #[test]
    fn shrink_threshold_boundary_is_pinned() {
        assert!(!radical_shrink(1000, 700), "ровно 70% — не сжатие");
        assert!(radical_shrink(1000, 699), "байт за порогом — сжатие");
        assert!(radical_shrink(1024, 716), "секция: 716/1024 за порогом");
        assert!(!radical_shrink(1024, 717), "секция: 717/1024 в норме");
    }

    /// Гард пустой записи (сценарий 1): set_body(None) — отказ с длиной
    /// текущего тела и рецептом; носитель не тронут.
    #[tokio::test]
    async fn set_body_without_content_refuses_with_carrier_len() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let body = "## А\nтело носителя\n";
        u.set_body("uwuwu", 1, Some(body)).await.unwrap();
        let err = u
            .set_body("uwuwu", 1, None)
            .await
            .expect_err("запись без body отказывает");
        let text = err.to_string();
        assert!(
            text.contains(&format!("{} bytes", body.len())),
            "длина текущего тела в отказе: {text}"
        );
        assert!(text.contains("task_get"), "рецепт чтения: {text}");
        assert!(text.contains("body: \"\""), "рецепт очистки: {text}");
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert_eq!(stored, body, "носитель цел");
    }

    /// Явная whitespace-строка телом — осознанная очистка: пишется пустое
    /// тело (whitespace-мусор носителем не становится).
    #[tokio::test]
    async fn set_body_whitespace_only_clears_deliberately() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        u.set_body("uwuwu", 1, Some("  \n\t ")).await.unwrap();
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert!(stored.trim().is_empty(), "носитель очищен: {stored:?}");
    }

    /// Гард пустой записи (сценарий 3): set_body_section(None, …) — отказ
    /// с мерой текущей секции; секция цела.
    #[tokio::test]
    async fn set_body_section_without_content_refuses_with_section_len() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let body = "## А\n1234567\n\n## Б\nвторое\n";
        u.set_body("uwuwu", 1, Some(body)).await.unwrap();
        let hash = md_section::body_hash(body);
        let err = u
            .set_body_section(
                "uwuwu",
                1,
                SectionWrite {
                    section: "А",
                    content: None,
                    base_hash: &hash,
                    confirm: false,
                },
            )
            .await
            .expect_err("запись без content отказывает");
        let text = err.to_string();
        assert!(
            text.contains(&format!("{} bytes", "1234567".len())),
            "мера текущей секции в отказе: {text}"
        );
        assert!(text.contains("task_get"), "рецепт чтения: {text}");
        assert!(text.contains("content: \"\""), "рецепт очистки: {text}");
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert_eq!(stored, body, "носитель цел");
    }

    // ==== гард вставки композитной карточки в середину тела (#2149) ====

    /// Полная копия карточки `task_get` по живому рендеру `api/tools.rs`:
    /// девять ключей с `body_bytes`, тайтл-строка, fm-маркер и чужая секция.
    fn pasted_card() -> &'static str {
        "#1798 t — In Progress\n\n\
         --- fm ---\n\
         branch: work/task-1798\n\
         pr: —\n\
         automerge: true\n\
         direct: false\n\
         fact_track: true\n\
         complexity: low\n\
         type: bug\n\
         body_hash: 0123456789abcdef\n\
         body_bytes: 42\n\n\
         ## Постановка\n\n\
         Чужой фрагмент.\n"
    }

    /// Красный тест инцидента #1798: композит, вставленный в середину тела,
    /// проходил под Ok-квитанцией — ведущая шапка и хвост срезались, а
    /// середина оставалась эффективным контентом. Отказ обязан называть
    /// место (секцию и строку) и рецепт; носитель не тронут.
    #[tokio::test]
    async fn set_body_refuses_card_pasted_into_middle() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let original = "## Постановка\n\nСвоё тело.\n\n## План\n\nСвой план.\n";
        u.set_body("uwuwu", 1, Some(original)).await.unwrap();
        let pasted = format!(
            "## Постановка\n\nСвоё тело.\n\n{}\n## План\n\nСвой план.\n",
            pasted_card()
        );
        let err = u
            .set_body("uwuwu", 1, Some(&pasted))
            .await
            .expect_err("вставка карточки в середину — громкий отказ");
        let text = err.to_string();
        assert!(text.contains("embedded"), "причина отказа: {text}");
        assert!(text.contains("line"), "место находки — строка: {text}");
        assert!(text.contains("Постановка"), "секция находки: {text}");
        assert!(text.contains("fence"), "рецепт обхода цитаты: {text}");
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert_eq!(stored, original, "носитель цел");
    }

    /// Сдвиг номера строки (Low ревью фикс-раунда): ведущая карточка
    /// срезается, вторая застряла в середине. Отказ обязан называть
    /// строку 23 исходного ввода агента, а не строку очищенного текста.
    #[tokio::test]
    async fn set_body_line_number_counts_leading_card_offset() {
        let (u, _) = writecase(Arc::new(FakeFields::default()));
        let input = format!(
            "{}## Постановка\n\nСвоё тело.\n\n{}\n## План\n\nСвой план.\n",
            pasted_card(),
            pasted_card()
        );
        let err = u
            .set_body("uwuwu", 1, Some(&input))
            .await
            .expect_err("вторая карточка отклоняется");
        let text = err.to_string();
        assert!(
            text.contains("line 23"),
            "номер строки по вводу агента: {text}"
        );
    }

    /// Легитимная цитата композитной карточки внутри код-фенса проходит
    /// байт-в-байт (рекомендация А из постановки).
    #[tokio::test]
    async fn set_body_writes_card_quoted_in_fence() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let body = format!(
            "## Постановка\n\n```markdown\n{}```\n\n## План\n\nСвой план.\n",
            pasted_card()
        );
        u.set_body("uwuwu", 1, Some(&body))
            .await
            .expect("цитата в фенсе проходит");
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert_eq!(stored, body, "тело записано байт-в-байт");
    }

    /// Актуальное поколение карточки (`depth`) срезается тем же путём,
    /// что и предыдущее: оба поколения держит `strip_task_get_header`.
    #[tokio::test]
    async fn set_body_strips_current_render_card() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let input = format!(
            "{}## Постановка\n\nСвоё тело.\n",
            card_copy_current("#2163 t — In Progress")
        );
        u.set_body("uwuwu", 1, Some(&input))
            .await
            .expect("актуальная карточка срезается");
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert!(stored.contains("## Постановка\n\nСвоё тело."), "{stored}");
        assert!(!stored.contains("--- fm ---"), "шапка ушла: {stored}");
        assert!(
            !stored.contains("depth: full"),
            "ключ глубины ушёл: {stored}"
        );
    }

    /// Маркер ленты сам по себе — второй признак склейки: в середине тела
    /// он не является хвостом и не срезается старым кодом (записи за ним
    /// нет), но остаётся мусором карточки.
    #[tokio::test]
    async fn set_body_refuses_comments_marker_in_middle() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let original = "## Постановка\n\nСвоё тело.\n";
        u.set_body("uwuwu", 1, Some(original)).await.unwrap();
        let pasted = "## Постановка\n\nСвоё тело.\n\n--- comments (latest 1 of 1) ---\n\nцитата\n";
        let err = u
            .set_body("uwuwu", 1, Some(pasted))
            .await
            .expect_err("маркер ленты в середине — громкий отказ");
        let text = err.to_string();
        assert!(text.contains("embedded"), "причина отказа: {text}");
        assert!(text.contains("line"), "строка находки: {text}");
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert_eq!(stored, original, "носитель цел");
    }

    /// Секционная дельта с цитатой карточки в фенсе проходит: второй путь
    /// гарда не должен блокировать легитимное цитирование.
    #[tokio::test]
    async fn set_body_section_writes_card_quoted_in_fence() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let body = "## План\n\nСвой план.\n";
        u.set_body("uwuwu", 1, Some(body)).await.unwrap();
        let hash = md_section::body_hash(body);
        let quoted = format!("```markdown\n{}```\n", pasted_card());
        u.set_body_section(
            "uwuwu",
            1,
            SectionWrite {
                section: "План",
                content: Some(&quoted),
                base_hash: &hash,
                confirm: false,
            },
        )
        .await
        .expect("цитата в фенсе проходит и через секцию");
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert!(
            stored.contains("```markdown\n#1798 t — In Progress\n\n--- fm ---"),
            "цитата цела: {stored}"
        );
    }

    /// Штатный композит (шапка в начале, лента в конце) по-прежнему
    /// срезается: гард не должен стрелять по позициям, которые чистит старый
    /// код (#1648).
    #[tokio::test]
    async fn set_body_still_strips_leading_card_and_comments_tail() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let input = format!(
            "{}## Постановка\n\nСвоё тело.\n\n--- comments (latest 1 of 1) ---\n---\n2026-12-08T04:52:37Z\nчужой коммент\n",
            pasted_card()
        );
        u.set_body("uwuwu", 1, Some(&input))
            .await
            .expect("штатный композит срезается");
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert!(stored.contains("## Постановка\n\nСвоё тело."), "{stored}");
        assert!(!stored.contains("--- fm ---"), "шапка ушла: {stored}");
        assert!(!stored.contains("comments (latest"), "лента ушла: {stored}");
        assert!(
            !stored.contains("2026-12-08"),
            "штамп коммента ушёл: {stored}"
        );
    }

    /// Секционный путь: та же вставка через `content` отклоняется с именем
    /// секции; носитель цел (сценарий «склейка в середине отклонена»).
    #[tokio::test]
    async fn set_body_section_refuses_card_in_content() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let body = "## Постановка\n\nСвоё тело.\n\n## План\n\nСвой план.\n";
        u.set_body("uwuwu", 1, Some(body)).await.unwrap();
        let hash = md_section::body_hash(body);
        let pasted = format!("{}\n## План\n\nСвой план.\n", pasted_card());
        let err = u
            .set_body_section(
                "uwuwu",
                1,
                SectionWrite {
                    section: "План",
                    content: Some(&pasted),
                    base_hash: &hash,
                    confirm: false,
                },
            )
            .await
            .expect_err("композит в секционной дельте — громкий отказ");
        let text = err.to_string();
        // Карточка несёт h2, поэтому на секционном пути её перехватывает
        // гард чужого заголовка (#2166) раньше детектора #2149. Оба отказа
        // громкие и называют секцию; пин не зависит от порядка гардов.
        assert!(
            text.contains("foreign heading") || text.contains("embedded"),
            "причина отказа: {text}"
        );
        assert!(text.contains("section «План»"), "секция в отказе: {text}");
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert_eq!(stored, body, "носитель цел");
    }

    /// Секционный случай без заголовков (Low ревью фикс-раунда 2): фрагмент
    /// `--- fm ---` с тремя якорями не перехватывается гардом #2166 — отказ
    /// обязан быть именно `embedded`, то есть детектором #2149.
    #[tokio::test]
    async fn set_body_section_refuses_headingless_card_fragment() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let body = "## Постановка\n\nСвоё тело.\n\n## План\n\nСвой план.\n";
        u.set_body("uwuwu", 1, Some(body)).await.unwrap();
        let hash = md_section::body_hash(body);
        let fragment =
            "--- fm ---\nbranch: work/task-1798\npr: —\nbody_hash: 0123456789abcdef\n\nЧужой фрагмент.\n";
        let err = u
            .set_body_section(
                "uwuwu",
                1,
                SectionWrite {
                    section: "План",
                    content: Some(fragment),
                    base_hash: &hash,
                    confirm: false,
                },
            )
            .await
            .expect_err("фрагмент карточки без заголовков отклоняется");
        let text = err.to_string();
        assert!(text.contains("embedded"), "детектор #2149: {text}");
        assert!(text.contains("section «План»"), "секция в отказе: {text}");
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert_eq!(stored, body, "носитель цел");
    }

    /// Гард парности (#2156): непарный контент отказывает до записи —
    /// носитель байт-в-байт прежний (инстанс uwuwu#1993, путь секционной правки).
    #[tokio::test]
    async fn set_body_section_unpaired_fence_refuses_without_writing() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let body = "## Критерии приёмки\nстарое\n\n## Риски и откат\nтекст\n";
        u.set_body("uwuwu", 1, Some(body)).await.unwrap();
        let hash = md_section::body_hash(body);
        let err = u
            .set_body_section(
                "uwuwu",
                1,
                SectionWrite {
                    section: "Критерии приёмки",
                    content: Some("```gherkin\nСценарий: x"),
                    base_hash: &hash,
                    confirm: false,
                },
            )
            .await
            .expect_err("непарный фенс отказывает");
        let text = err.to_string();
        assert!(text.contains("line 1"), "строка открытия: {text}");
        assert!(text.contains("unaddressable"), "предупреждение: {text}");
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert_eq!(stored, body, "носитель цел — записи не было");
        assert_eq!(
            md_section::body_hash(&stored),
            hash,
            "body_hash не сдвинулся"
        );
    }

    /// Append в тело, оканчивающееся внутри незакрытого фенса, отказывает до
    /// записи (ревью #2156 Common): иначе квитанция «Appended» обещала бы
    /// секцию, которая легла бы в фенс и осталась недоступной.
    #[tokio::test]
    async fn set_body_section_append_into_unclosed_fence_refuses_without_writing() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let body = "## Родитель\n```gherkin\nкод\n";
        u.set_body("uwuwu", 1, Some(body)).await.unwrap();
        let hash = md_section::body_hash(body);
        let err = u
            .set_body_section(
                "uwuwu",
                1,
                SectionWrite {
                    section: "Новая",
                    content: Some("контент\n"),
                    base_hash: &hash,
                    confirm: false,
                },
            )
            .await
            .expect_err("append в незакрытый фенс отказывает");
        let text = err.to_string();
        assert!(text.contains("unclosed"), "причина: {text}");
        assert!(
            text.contains("body line 2") && text.contains("```gherkin"),
            "строка открытия и её база: {text}"
        );
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert_eq!(stored, body, "носитель цел — записи не было");
    }

    /// Секция ровно на полу (1024 байта) под гардом сжатия; байтом ниже —
    /// полностью редактируема без confirm (граница пола зафиксирована).
    /// Носитель утяжелён: телесное плечо молчит — проверяется именно пол
    /// секционного плеча.
    #[tokio::test]
    async fn section_shrink_floor_boundary_is_pinned() {
        let mk = |tail: usize| {
            format!(
                "## Head\nдержатель\n\n## Tail\n{}\n\n## More\n{}\n",
                "x".repeat(tail),
                "f".repeat(3072)
            )
        };
        // Пол из [api] section_guard_floor — не литерал (uwuwu#1726).
        let floor = section_guard_floor();
        let (u, _) = writecase(Arc::new(FakeFields::default()));
        let body = mk(floor);
        u.set_body("uwuwu", 1, Some(&body)).await.unwrap();
        let hash = md_section::body_hash(&body);
        let err = u
            .set_body_section(
                "uwuwu",
                1,
                SectionWrite {
                    section: "Tail",
                    content: Some("y"),
                    base_hash: &hash,
                    confirm: false,
                },
            )
            .await
            .expect_err("секция на полу под гардом");
        assert!(err.to_string().contains("radical shrink"), "{err}");
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let body = mk(floor - 1);
        u.set_body("uwuwu", 1, Some(&body)).await.unwrap();
        let hash = md_section::body_hash(&body);
        u.set_body_section(
            "uwuwu",
            1,
            SectionWrite {
                section: "Tail",
                content: Some("y"),
                base_hash: &hash,
                confirm: false,
            },
        )
        .await
        .expect("секция ниже пола свободно редактируема");
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert!(stored.contains("## Tail\ny"), "контент записан: {stored}");
    }

    /// Явная очистка большой секции мимо гарда сжатия: пустой content —
    /// осознанный акт (рецепт отказа полного task_body на неё опирается).
    #[tokio::test]
    async fn explicit_clear_of_fat_section_bypasses_shrink_guard() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let body = format!(
            "## Head\nдержатель\n\n## Tail\n{}\n\n## More\nнаполнитель\n",
            "x".repeat(2048)
        );
        u.set_body("uwuwu", 1, Some(&body)).await.unwrap();
        let hash = md_section::body_hash(&body);
        let report = u
            .set_body_section(
                "uwuwu",
                1,
                SectionWrite {
                    section: "Tail",
                    content: Some(""),
                    base_hash: &hash,
                    confirm: false,
                },
            )
            .await
            .expect("явная очистка без confirm");
        assert!(report.cleared, "секция очищена");
        assert_eq!(report.section_was, 2048, "мера снятой секции");
        assert_eq!(report.section_now, 0, "очищено");
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert!(
            stored.contains("## Tail") && !stored.contains("xxx"),
            "чисто"
        );
    }

    /// Плечо тела (класс #1277): маленькая секция (< пола), но тело
    /// срезано за треть — отказ; с confirm проходит с пометкой.
    #[tokio::test]
    async fn body_shoulder_fires_when_section_is_below_floor() {
        let (u, _) = writecase(Arc::new(FakeFields::default()));
        // тело ≈2КБ, секция «А» 800 байт (< пола 1024), замена на 10 байт:
        // секционное плечо молчит по полу, телесное — стреляет (>30%)
        let body = format!("## А\n{}\n\n## Б\n{}\n", "a".repeat(800), "b".repeat(1200));
        u.set_body("uwuwu", 1, Some(&body)).await.unwrap();
        let hash = md_section::body_hash(&body);
        let err = u
            .set_body_section(
                "uwuwu",
                1,
                SectionWrite {
                    section: "А",
                    content: Some("0123456789"),
                    base_hash: &hash,
                    confirm: false,
                },
            )
            .await
            .expect_err("срез трети тела — отказ");
        assert!(
            err.to_string().contains("radical shrink"),
            "телесное плечо: {err}"
        );
        // осознанное сокращение — confirm проводит
        let report = u
            .set_body_section(
                "uwuwu",
                1,
                SectionWrite {
                    section: "А",
                    content: Some("0123456789"),
                    base_hash: &hash,
                    confirm: true,
                },
            )
            .await
            .expect("confirm проводит");
        assert!(report.confirmed, "квитанция помечает confirm");
        assert_eq!(report.section_was, 800, "было по секции");
        assert_eq!(report.section_now, 10, "стало по секции");
    }

    /// Числа гарда объясняют отказ при хилинге дублей (ревью #1572 Low):
    /// контент дублей входит в меру «было» — отказ несёт весь снятый
    /// объём (секция+дубль), «ровных» чисел по секции не бывает; дубль —
    /// треть тела, правка секции без сжатия получает отказ с честными
    /// числами и проходит через confirm.
    #[tokio::test]
    async fn duplicate_healing_volume_is_counted_in_section_was() {
        let (u, _) = writecase(Arc::new(FakeFields::default()));
        // секция 1000Б + дубль 3500Б (треть тела) + наполнитель: обычная
        // правка секции 1000→950 стирает 4550Б (хилинг) — тело сжато за треть
        let body = format!(
            "## А\n{}\n\n## А\n{}\n\n## Б\n{}\n",
            "a".repeat(1000),
            "a".repeat(3500),
            "b".repeat(5500)
        );
        u.set_body("uwuwu", 1, Some(&body)).await.unwrap();
        let hash = md_section::body_hash(&body);
        let err = u
            .set_body_section(
                "uwuwu",
                1,
                SectionWrite {
                    section: "А",
                    content: Some(&"z".repeat(950)),
                    base_hash: &hash,
                    confirm: false,
                },
            )
            .await
            .expect_err("срез снятого объёма с дублем — отказ");
        let text = err.to_string();
        assert!(
            text.contains("section 4500 → 950 bytes"),
            "мера «было» включает дубль — числа объясняют отказ: {text}"
        );
        // осознанная правка с хилингом — confirm проводит
        let report = u
            .set_body_section(
                "uwuwu",
                1,
                SectionWrite {
                    section: "А",
                    content: Some(&"z".repeat(950)),
                    base_hash: &hash,
                    confirm: true,
                },
            )
            .await
            .expect("confirm проводит осознанную правку с хилингом");
        assert!(report.confirmed, "квитанция помечает confirm");
        assert_eq!(report.section_was, 4500, "весь снятый объём в квитанции");
    }

    /// «Было» и «стало» одной меры — байты строк без переводов строк
    /// (ревью #1572 Low): многострочная правка не показывает фальшивый
    /// рост на число строк.
    #[tokio::test]
    async fn receipt_measures_are_symmetric_on_multiline_section() {
        let (u, _) = writecase(Arc::new(FakeFields::default()));
        let body = "## А\naaa\nbbb\nccc\n\n## Б\nвторое\n";
        u.set_body("uwuwu", 1, Some(body)).await.unwrap();
        let hash = md_section::body_hash(body);
        let report = u
            .set_body_section(
                "uwuwu",
                1,
                SectionWrite {
                    section: "А",
                    content: Some("x\ny"),
                    base_hash: &hash,
                    confirm: false,
                },
            )
            .await
            .expect("многострочная дельта");
        assert_eq!(report.section_was, 9, "три строки по три байта");
        assert_eq!(report.section_now, 2, "две строки по одному байту");
        assert!(
            report.section_now < report.section_was,
            "без фальшивого роста"
        );
    }

    /// Квитанция несёт было/стало по телу и по секции (контракт #1409)
    /// и на обычной дельте без confirm.
    #[tokio::test]
    async fn receipt_carries_was_new_lengths_on_ordinary_delta() {
        let (u, _) = writecase(Arc::new(FakeFields::default()));
        let body = "## А\n12345\n\n## Б\nвторое\n";
        u.set_body("uwuwu", 1, Some(body)).await.unwrap();
        let hash = md_section::body_hash(body);
        let report = u
            .set_body_section(
                "uwuwu",
                1,
                SectionWrite {
                    section: "А",
                    content: Some("1234"),
                    base_hash: &hash,
                    confirm: false,
                },
            )
            .await
            .expect("обычная дельта");
        assert_eq!(report.body_was, body.len());
        assert_eq!(report.section_was, 5);
        assert_eq!(report.section_now, 4);
        assert!(!report.confirmed, "без confirm");
        assert!(report.verified, "честная квитанция");
    }

    /// Фасттрек #2157: срез из task_get вместе со строкой заголовка —
    /// нормальный вход, а не ошибка; три записи подряд не копят заголовки,
    /// квитанция называет снятие отдельно от дублей старого тела.
    #[tokio::test]
    async fn leading_heading_in_content_is_stripped_and_reported_on_repeated_writes() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let mut body = "## План\n### Срезы\nстарое\n".to_string();
        u.set_body("uwuwu", 1, Some(&body)).await.unwrap();
        for text in ["первый", "второй", "третий"] {
            let hash = md_section::body_hash(&body);
            let content = format!("### Срезы\n\n{text}\n");
            let report = u
                .set_body_section(
                    "uwuwu",
                    1,
                    SectionWrite {
                        section: "### Срезы",
                        content: Some(&content),
                        base_hash: &hash,
                        confirm: false,
                    },
                )
                .await
                .expect("срез вместе с заголовком — штатный вход");
            assert_eq!(report.leading_headings_stripped, 1, "снятие в квитанции");
            assert_eq!(report.duplicates_removed, 0, "дубли старого тела — другое");
            let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
            assert_eq!(
                stored.matches("### Срезы").count(),
                1,
                "заголовок один: {stored}"
            );
            assert!(stored.contains(text), "контент записан: {stored}");
            body = stored;
        }
    }

    /// Ведущий заголовок с именем секции, но другим уровнем, — отказ до
    /// записи: переименование секционным путём не делается (ревью Common).
    #[tokio::test]
    async fn foreign_leading_heading_refuses_before_write() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let body = "## План\n### Срезы\nстарое\n";
        u.set_body("uwuwu", 1, Some(body)).await.unwrap();
        let hash = md_section::body_hash(body);
        let err = u
            .set_body_section(
                "uwuwu",
                1,
                SectionWrite {
                    section: "### Срезы",
                    content: Some("## Срезы\nтекст\n"),
                    base_hash: &hash,
                    confirm: false,
                },
            )
            .await
            .expect_err("переименование секционным путём отказывает");
        assert!(err.to_string().contains("rename"), "рецепт: {err}");
        assert!(
            err.to_string().contains("task_body"),
            "полная замена: {err}"
        );
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert_eq!(stored, body, "носитель не тронут");
    }

    /// Ревью High: неполный срез из task_get (только строка заголовка)
    /// отказывает до записи, а не очищает секцию молча в обход гарда сжатия.
    #[tokio::test]
    async fn heading_only_content_refuses_without_touching_carrier() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let body = "## План\n### Срезы\nстарое\n";
        u.set_body("uwuwu", 1, Some(body)).await.unwrap();
        let hash = md_section::body_hash(body);
        let err = u
            .set_body_section(
                "uwuwu",
                1,
                SectionWrite {
                    section: "### Срезы",
                    content: Some("### Срезы"),
                    base_hash: &hash,
                    confirm: false,
                },
            )
            .await
            .expect_err("только заголовок — не очистка, а отказ");
        assert!(err.to_string().contains("clear"), "рецепт: {err}");
        assert!(
            err.to_string().contains("content"),
            "рецепт полного контента: {err}"
        );
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert_eq!(stored, body, "носитель не тронут");
    }

    fn comments_tail(marker: &str, entries: &[(&str, &str)]) -> String {
        let mut out = format!("\n\n{marker}\n");
        for (stamp, text) in entries {
            out.push_str(&format!("---\n{stamp}\n{text}\n"));
        }
        out
    }

    #[test]
    fn comments_tail_strip_keeps_body_bytes_with_and_without_trailing_newline() {
        for body in ["## П\n\nтело\n", "## П\n\nтело"] {
            let input = format!(
                "{body}{}",
                comments_tail(
                    "--- comments (latest 2 of 2) ---",
                    &[
                        ("2026-11-24T04:59:18Z", "первый"),
                        ("2026-11-24T05:00:00Z", "второй")
                    ]
                )
            );
            assert_eq!(strip_comments_tail(&input), body, "body: {body:?}");
        }
    }

    #[test]
    fn comments_tail_strip_recognises_legacy_marker() {
        let body = "## П\n\nтело\n";
        let input = format!(
            "{body}{}",
            comments_tail(
                "--- comments (latest) ---",
                &[("2026-11-24T04:59:18Z", "коммент")]
            )
        );
        assert_eq!(strip_comments_tail(&input), body);
    }

    #[test]
    fn comments_tail_strip_keeps_sections_appended_after_dump() {
        for base in ["## П\n\nтело\n", "## П\n\nтело"] {
            let dump = comments_tail(
                "--- comments (latest 1 of 1) ---",
                &[("2026-11-24T04:59:18Z", "коммент")],
            );
            let assembled = format!("{base}{dump}\n## План\n\nновая секция\n");
            let expected = format!("{base}\n## План\n\nновая секция\n");
            assert_eq!(strip_comments_tail(&assembled), expected, "base: {base:?}");
        }
    }

    #[test]
    fn comments_tail_strip_keeps_section_when_heading_inside_comment() {
        let input = "## П\n\nтело\n\n\n--- comments (latest 1 of 1) ---\n---\n2026-11-24T04:59:18Z\nтекст\n\n## Внутри коммента\n\nещё текст\n\n## План\n\nсекция\n";
        let out = strip_comments_tail(input);
        assert!(out.contains("## План\n\nсекция"), "секция цела: {out}");
        assert!(!out.contains("--- comments (latest"), "маркер ушёл: {out}");
    }

    #[test]
    fn comments_tail_strip_keeps_marker_inside_fence() {
        let body =
            "## П\n\n```\n--- comments (latest 1 of 1) ---\n---\n2026-11-24T04:59:18Z\nкод\n```\n";
        assert_eq!(strip_comments_tail(body), body);
    }

    #[test]
    fn comments_tail_strip_continues_after_false_marker() {
        let input = "## П\n\n--- comments (latest) ---\n\nтело\n\n\n--- comments (latest 1 of 1) ---\n---\n2026-11-24T04:59:18Z\nкоммент\n";
        assert_eq!(
            strip_comments_tail(input),
            "## П\n\n--- comments (latest) ---\n\nтело\n"
        );
    }

    #[test]
    fn comments_tail_strip_resets_fence_at_entry_start() {
        let input = "## П\n\nтело\n\n\n--- comments (latest 2 of 2) ---\n---\n2026-11-24T04:59:18Z\n```\nнезакрытый fence\n---\n2026-11-24T05:00:00Z\nвторой\n\n## План\n\nсекция\n";
        let out = strip_comments_tail(input);
        assert!(out.contains("## План\n\nсекция"), "секция цела: {out}");
        assert!(!out.contains("--- comments (latest"), "маркер ушёл: {out}");
    }

    #[test]
    fn comments_tail_strip_cycles_through_stacked_dumps() {
        let old = comments_tail(
            "--- comments (latest) ---",
            &[("2026-11-24T04:59:18Z", "старый")],
        );
        let current = comments_tail(
            "--- comments (latest 1 of 1) ---",
            &[("2026-11-25T04:59:18Z", "текущий")],
        );
        let input = format!("## П\n\nтело\n{old}\n## План\n\nсекция\n{current}");
        assert_eq!(
            strip_comments_tail(&input),
            "## П\n\nтело\n\n## План\n\nсекция\n"
        );
    }

    #[test]
    fn comments_tail_strip_accepts_crlf_entries() {
        let body = "## П\r\n\r\nтело\r\n";
        let input = format!(
            "{body}\r\n\r\n--- comments (latest 1 of 1) ---\r\n---\r\n2026-11-24T04:59:18Z\r\nкоммент\r\n"
        );
        assert_eq!(strip_comments_tail(&input), body);
    }

    #[test]
    fn comments_tail_marker_without_entries_is_kept() {
        let body = "## П\n\n--- comments (latest 1 of 1) ---\n\nцитата в теле\n";
        assert_eq!(strip_comments_tail(body), body);
    }

    #[test]
    fn comments_tail_strip_keeps_section_when_heading_in_first_of_two_entries() {
        let input = "## П\n\nтело\n\n\n--- comments (latest 2 of 2) ---\n---\n2026-11-24T04:59:18Z\nпервый\n\n## Внутри коммента\n\nещё\n---\n2026-11-24T05:00:00Z\nвторой\n\n## План\n\nсекция\n";
        let out = strip_comments_tail(input);
        assert!(out.contains("## План\n\nсекция"), "секция цела: {out}");
        assert!(!out.contains("--- comments (latest"), "маркер ушёл: {out}");
        assert!(
            !out.contains("2026-11-24T04:59:18Z"),
            "первая запись ушла: {out}"
        );
        assert!(!out.contains("первый"), "тело первой записи ушло: {out}");
    }

    #[test]
    fn comments_tail_strip_accepts_crlf_seam_before_section() {
        let body = "## П\r\n\r\nтело\r\n";
        let input = format!(
            "{body}\r\n\r\n--- comments (latest 1 of 1) ---\r\n---\r\n2026-11-24T04:59:18Z\r\nкоммент\r\n\r\n## План\r\n\r\nсекция\r\n"
        );
        let out = strip_comments_tail(&input);
        assert!(
            out.contains("## План\r\n\r\nсекция"),
            "CRLF-стык цел: {out}"
        );
        assert!(!out.contains("--- comments"), "маркер снят: {out}");
    }

    // ---- tester #1648: независимые пины главного сценария и стыка ----

    // На юнит-уровне проверяем сам хелпер: композицию трёх приватных срезов
    // из места вызова (set_body) закрывают интеграционные пины на MCP-поверхности.

    #[test]
    fn tester_copied_card_tail_strips_to_exact_body() {
        let body = "## Постановка\n\nтело для копии.\n";
        let tail = "\n\n--- comments (latest 2 of 2) ---\n---\n2026-11-24T04:59:18Z\nпервый\n\
                    ---\n2026-11-24T05:00:00Z\nвторой\n";
        let copied = format!("{body}{tail}");
        assert_eq!(
            strip_comments_tail(&copied),
            body,
            "копия карточки → тело байт-в-байт"
        );
    }

    #[test]
    fn tester_legacy_marker_is_stripped() {
        let body = "## Постановка\n\nтело.\n";
        let tail = "\n\n--- comments (latest) ---\n---\n2026-11-23T10:00:00Z\nлегаси\n";
        assert_eq!(strip_comments_tail(&format!("{body}{tail}")), body);
    }

    #[test]
    fn tester_seam_exact_bytes_lf_and_crlf() {
        let comment = "\n\n--- comments (latest 1 of 1) ---\n---\n2026-11-24T04:59:18Z\nкоммент\n";
        let comment_crlf = "\r\n\r\n--- comments (latest 1 of 1) ---\r\n---\r\n2026-11-24T04:59:18Z\r\nкоммент\r\n";
        for (base, tail, section, expected) in [
            (
                "## П\n\nтело\n",
                comment,
                "\n## План\n\nсекция\n",
                "## П\n\nтело\n\n## План\n\nсекция\n",
            ),
            (
                "## П\n\nтело",
                comment,
                "\n## План\n\nсекция\n",
                "## П\n\nтело\n## План\n\nсекция\n",
            ),
            (
                "## П\r\n\r\nтело\r\n",
                comment_crlf,
                "\r\n## План\r\n\r\nсекция\r\n",
                "## П\r\n\r\nтело\r\n\r\n## План\r\n\r\nсекция\r\n",
            ),
        ] {
            let assembled = format!("{base}{tail}{section}");
            assert_eq!(strip_comments_tail(&assembled), expected, "base: {base:?}");
        }
    }

    #[test]
    fn tester_clean_body_roundtrip_is_untouched() {
        for body in [
            "## Постановка\n\nчистое тело без ленты.\n",
            "--- comments (latest 1 of 1) ---\n\nцитата в прозе без записей\n",
        ] {
            assert_eq!(
                strip_comments_tail(body),
                body,
                "не трогаем без сигнатуры ленты"
            );
        }
    }

    // ==== #2114: заявленное вложение без URL — громкий отказ до записи ====

    /// Красный тест #2114 (сценарий 1): create с телом «скриншот приложен
    /// (image-….png)» без http(s)-URL сегодня пишется молча — после фикса
    /// отказ до create_issue, строки нет, рецепт назван.
    #[tokio::test]
    async fn create_refuses_claimed_attachment_without_url() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let body = "## Постановка\n\nСкриншот: приложен к задаче (`image-27fb40c0.png`)\n";
        let err = u
            .create("uwuwu", spec(body))
            .await
            .expect_err("заявленное вложение без URL — отказ до записи");
        let text = err.to_string();
        assert!(text.contains("blob_put"), "рецепт в отказе: {text}");
        assert!(text.contains("GET"), "GET-сверка в отказе: {text}");
        assert!(
            board.cells.lock().expect("fake board").is_empty(),
            "строки нет — create_issue не вызывался"
        );
    }

    /// #2270 (п. 6): композит карточки task_get в середине тела создания —
    /// отказ до create_issue (тот же детектор, что в set_body), строки нет.
    #[tokio::test]
    async fn create_refuses_pasted_card_in_body() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let body = "## Постановка\n\nтело\n\n--- fm ---\nbranch: x\npr: y\n\
                    body_hash: abc\n\nпродолжение\n";
        let err = u
            .create("uwuwu", spec(body))
            .await
            .expect_err("вставленная карточка в create — отказ до записи");
        let text = err.to_string();
        assert!(text.contains("new task body"), "метка носителя: {text}");
        assert!(text.contains("code fence"), "рецепт в отказе: {text}");
        assert!(
            board.cells.lock().expect("fake board").is_empty(),
            "строки нет — create_issue не вызывался"
        );
    }

    /// Красный тест #2114 (сценарий 1, task_body): task_body с тем же телом
    /// отказывает до replace_body — носитель остаётся целым.
    #[tokio::test]
    async fn set_body_refuses_claimed_attachment_without_url() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let clean = "## Постановка\n\nчистое тело\n";
        u.set_body("uwuwu", 1, Some(clean)).await.unwrap();
        let bad = "## Постановка\n\nСкриншот: приложен к задаче (`image-b118a965.png`)\n";
        let err = u
            .set_body("uwuwu", 1, Some(bad))
            .await
            .expect_err("заявленное вложение без URL — отказ до записи");
        assert!(
            err.to_string().contains("blob_put"),
            "рецепт в отказе: {err}"
        );
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert_eq!(stored, clean, "носитель цел");
    }

    /// Контроль от ложных отказов: URL из blob_put в теле — запись идёт.
    #[tokio::test]
    async fn claimed_attachment_with_url_is_written() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let body = "## Постановка\n\nСкриншот приложен: image-27fb40c0.png\n\
                    https://blobs.example.test/blobs/uwuwu/1/a1b2c3d4-image.png\n";
        u.create("uwuwu", spec(body))
            .await
            .expect("тело с URL проходит create");
        u.set_body("uwuwu", 1, Some(body))
            .await
            .expect("тело с URL проходит task_body");
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert!(stored.contains("https://"), "URL доехал: {stored}");
    }

    /// Контроль от ложных отказов: `.png` обсуждается как файл в
    /// репозитории, без заявления вложения — запись идёт.
    #[tokio::test]
    async fn image_filename_without_claim_is_written() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let body = "## Постановка\n\nОбсуждаем файл assets/screen-final.png в репозитории.\n";
        u.create("uwuwu", spec(body))
            .await
            .expect("имя файла без заявления — не отказ");
        u.set_body("uwuwu", 1, Some(body))
            .await
            .expect("имя файла без заявления — не отказ task_body");
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert!(
            stored.contains("assets/screen-final.png"),
            "тело цело: {stored}"
        );
    }

    /// #2114 (Common-3 ревью): комментарий — такой же носитель вложений,
    /// как тело. Заявление именем файла без URL рядом — отказ до поста.
    #[tokio::test]
    async fn comment_refuses_claimed_attachment_without_url() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        let err = u
            .comment(
                1,
                "Скриншот приложен (image-27fb40c0.png) — смотри отчёт",
                None,
            )
            .await
            .expect_err("комментарий с заявлением без URL — отказ");
        assert!(
            err.to_string().contains("blob_put"),
            "рецепт в отказе: {err}"
        );
        let comments = board.latest_comments(1).await.unwrap();
        assert!(comments.is_empty(), "поста не было");
    }

    /// Контроль: комментарий с URL рядом с заявленным вложением проходит.
    #[tokio::test]
    async fn comment_with_near_url_is_posted() {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        u.comment(
            1,
            "Скриншот приложен (image-27fb40c0.png): https://host/x.png",
            None,
        )
        .await
        .expect("URL рядом — комментарий проходит");
        let comments = board.latest_comments(1).await.unwrap();
        assert_eq!(comments.len(), 1, "комментарий доставлен");
    }

    // ── direct-флаг на существующей строке (MCP task_edit) ──

    fn class_fields() -> Arc<FakeFields> {
        Arc::new(FakeFields {
            stored: std::sync::Mutex::new(HashMap::from([
                (crate::naming::F_PRIORITY.to_string(), "medium".to_string()),
                (crate::naming::F_AUTOMERGE.to_string(), "on".to_string()),
            ])),
        })
    }

    #[tokio::test]
    async fn direct_flag_edit_on_existing_row_is_confirmed() {
        // Класс direct ставится правкой без пересоздания строки: носитель
        // после записи подтверждает флаг (контрольное чтение edit()).
        writecase_carrier(class_fields(), false, false)
            .edit(
                "uwuwu",
                1,
                TaskPatch {
                    direct: Some(true),
                    ..Default::default()
                },
            )
            .await
            .expect("direct на живой строке записан и подтверждён носителем");
    }

    #[tokio::test]
    async fn direct_flag_edit_opens_review_edge_with_new_flag() {
        writecase_carrier(class_fields(), false, false)
            .edit(
                "uwuwu",
                1,
                TaskPatch {
                    direct: Some(true),
                    status: Some(Status::UserReview),
                    ..Default::default()
                },
            )
            .await
            .expect("совместная правка флага и статуса судится по новому флагу");
    }
}
