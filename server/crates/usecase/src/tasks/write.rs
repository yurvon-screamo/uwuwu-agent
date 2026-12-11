//! Write-юзкейсы задач: create/edit/claim/comment/close/body.
//! Канон cli: тайтл уникален на доске, create идемпотентен по тайтлу,
//! fm ≡ поля (двойная запись держится портом), комменты — issue comments.

use crate::error::{UsecaseError, UsecaseResult};
use crate::naming;
use crate::ports::{
    Clock, CommentRef, IssueFieldStore, StatusDelivery, TaskBoardRepo, TickStateStore,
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

#[async_trait]
pub trait TaskWriter: Send + Sync {
    /// Создание: Analys (create-дефолт #1135), лейбл proj:<project>,
    /// fm-скелет; дубль тайтла — ошибка.
    async fn create(&self, project: &str, spec: NewTask) -> UsecaseResult<u64>;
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
    /// Коммент (reply — цитатный якорь).
    async fn comment(&self, number: u64, text: &str, reply_to: Option<&str>) -> UsecaseResult<()>;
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
    ) -> UsecaseResult<String> {
        let (id, stale) = self
            .comment_verified_stateful(number, text, reply_to)
            .await?;
        if stale {
            return Err(stale_comment_error(number));
        }
        Ok(id)
    }

    /// Как `comment_verified`, но исход `Stale` не отказ: id поста известен,
    /// и вызывающий (вопросы #2007) обязан его сохранить — иначе коммент
    /// лежит в карточке неадресованным и будит держателя, а запись теряется.
    /// Возвращает (id, stale): stale = носитель пост не подтвердил.
    pub async fn comment_verified_stateful(
        &self,
        number: u64,
        text: &str,
        reply_to: Option<&str>,
    ) -> UsecaseResult<(String, bool)> {
        if text.trim().is_empty() {
            return Err(UsecaseError::Board("the comment is empty".into()));
        }
        // #2114: комментарий — штатный носитель вложений (скрины отчётов
        // через blob_put). Гард стоит в общей точке comment-путей: comment,
        // comment_verified и comment_verified_stateful (#2007) — до поста.
        crate::attachment_guard::guard(text)?;
        let body = match reply_to {
            Some(anchor) => format!("> {anchor}\n\n{text}"),
            None => text.to_string(),
        };
        let id = self.board.post_comment(number, &body).await?;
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
            return Ok((id, false));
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
                Ok((id, false))
            }
            Delivery::Stale => {
                tracing::error!(
                    event = "write.delivery_mismatch",
                    kind = "comment",
                    number,
                    "Пост коммента не подтвердился чтением ленты носителя"
                );
                Ok((id, true))
            }
            Delivery::Blind => {
                tracing::warn!(
                    event = "write.delivery_unverified",
                    kind = "comment",
                    number,
                    "Чтение ленты носителя не удалось — мутация принята, маркировка сохранена"
                );
                self.state.mark_own_comment(&id, self.clock.now_ms());
                Ok((id, false))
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
    async fn create(&self, project: &str, spec: NewTask) -> UsecaseResult<u64> {
        if spec.title.trim().is_empty() {
            return Err(UsecaseError::Board("title is empty".into()));
        }
        // #2114: заявленное вложение без URL — отказ до чтения доски и
        // create_issue (строки нет, рецепт в тексте отказа).
        crate::attachment_guard::guard(&spec.body_md)?;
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
                &render_create_body(&spec),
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
        if spec.draft {
            self.board.set_status(&board, number, Status::Draft).await?;
        } else if spec.direct {
            self.board
                .set_status(&board, number, Status::InProgress)
                .await?;
        }
        Ok(number)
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
                .guard_canon(&board, number, status, answer, patch.depth, patch.direct)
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

    async fn comment(&self, number: u64, text: &str, reply_to: Option<&str>) -> UsecaseResult<()> {
        self.comment_verified(number, text, reply_to)
            .await
            .map(|_| ())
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
    /// отказной ветке делает guard_canon. Громкие отказы None/Empty —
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
    /// fast path — fresh-рид не тратится на легальные переходы);
    /// грядущий отказ сверяется со свежим носителем (#1615): кеш-вид за
    /// пределами wt-окна мог отстать от носителя — REST items-индекс
    /// пере-фетчится внутри wt-окна и при read-лаге листа минутного
    /// масштаба несёт до-записный статус ещё минуты (инстанс #1612:
    /// честный носитель «Review Analys», кеш показывал «Analys»,
    /// легальное ребро Review Analys → Todo трижды умерло отказом
    /// «вне канона», вердикт ревьювера висел в воздухе). Отказ
    /// конвейерной стадии дорог (ложная эскалация живой строки).
    /// Квотная дисциплина ADR-113/#1437: точечный GraphQL-рид только
    /// на редких ветках — отказная, идемпотентная, нечитаемый кеш-вид
    /// (один рид на вызов, без повторов).
    async fn guard_canon(
        &self,
        board: &str,
        number: u64,
        status: Status,
        owner_answer: Option<&str>,
        patch_depth: Option<Depth>,
        patch_direct: Option<bool>,
    ) -> UsecaseResult<(Status, bool)> {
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
                let direct = patch_direct.unwrap_or(carrier_direct);
                let depth = patch_depth.unwrap_or(carrier_depth);
                if uwuwu_domain::Status::can_transition_with(current, status, direct, depth) {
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
                let (carrier_direct, carrier_depth) =
                    self.carrier_classes(number, cached, status).await;
                let direct = patch_direct.unwrap_or(carrier_direct);
                let depth = patch_depth.unwrap_or(carrier_depth);
                if uwuwu_domain::Status::can_transition_with(cached, status, direct, depth) {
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
                let fresh = verifiable_current(
                    board,
                    number,
                    self.board.fresh_row_status(board, number).await?,
                )?;
                let (carrier_direct, carrier_depth) =
                    self.carrier_classes(number, fresh, status).await;
                let direct = patch_direct.unwrap_or(carrier_direct);
                let depth = patch_depth.unwrap_or(carrier_depth);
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
                tracing::warn!(
                    event = "board.guard_stale_cache",
                    number,
                    cached = %naming::status_name(cached),
                    fresh = %naming::status_name(fresh),
                    "Кеш-вид гарда отстал от носителя — переход проведён по свежему чтению (#1615)"
                );
                Ok((fresh, answer_used))
            }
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
fn render_create_body(spec: &NewTask) -> String {
    let safe_title: String = spec
        .title
        .chars()
        .take(crate::runtime_values::title_max_chars())
        .collect();
    let content = if spec.body_md.is_empty() {
        safe_title
    } else {
        // fm и дисплей-шапка task_get — на границе (инвариант сервера,
        // #1151; fm-стек инцидента #1331)
        strip_comments_tail(crate::fm_lite::strip(strip_task_get_header(&spec.body_md)))
    };
    // тело уже в канон-форме (агенты шлют «## Постановка…») — не дублируем
    // H2 (инцидент #1149: скелет prepend'ался к готовому телу)
    if content.trim_start().starts_with('#') {
        format!("{content}\n")
    } else {
        format!("## Постановка\n\n{content}\n")
    }
}

#[cfg(test)]
#[path = "write_tests.rs"]
mod tests;
