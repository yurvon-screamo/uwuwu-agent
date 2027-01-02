//! Порты юзкейс-слоя: требования к инфре. Сигнатуры — на доменных типах
//! и нативных ошибках (UsecaseError); инфра (uwuwu-server) реализует их
//! поверх gh/опенкода/ФС.

use crate::error::{UsecaseError, UsecaseResult};
use async_trait::async_trait;
use uwuwu_domain::{
    Agent, AgentSlot, BranchName, ModelRef, PrUrl, ReviewVerdict, Slot, SpawnModel, Status, Task,
    TaskFields, UtcMinute,
};

pub use uwuwu_domain::CommentChannel;

/// Мутатор fm-ячеек задачи (branch/pr/priority/…).
pub type FmMutator =
    Box<dyn for<'a> FnOnce(&'a mut std::collections::BTreeMap<String, String>) + Send>;

/// Исход статусной записи (#1437): честная квитанция — подтверждением
/// служит только свежее чтение носителя (мимо write-through и
/// индексного кеша). Текст ответа MCP task_edit строится из этого
/// исхода, не из факта отсутствия ошибки.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusDelivery {
    /// Носитель подтвердил запись свежим чтением; actual — raw-имя
    /// статуса с носителя (может расходиться с каноническим
    /// написанием псевдонимом — «Вейт», семантика равна).
    Confirmed { actual: String },
    /// GitHub принял мутацию, свежее чтение носителя в бюджете verify
    /// применения не показало (read-лаг Projects v2 / rate limit):
    /// success не заявляется, агенту предписано контрольное чтение
    /// носителя.
    Unverified { reason: String },
}

/// Правка записи вопроса под блокировкой store (#2007): замыкание
/// возвращает отказ перехода — тогда запись не трогается.
pub type QuestionMutator = Box<
    dyn FnOnce(
            &mut crate::tasks::questions::QuestionRecord,
        ) -> Result<(), uwuwu_domain::TransitionError>
        + Send,
>;

/// Исход фактической пробы доставки ветки (#2610): сервер живёт на
/// Railway и чекаутов исполнителя не видит — факт добывает адаптер на
/// канале исполнителя (bootstrap-сессия + run_shell скрипта пробы).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchDelivery {
    /// Ветка не впереди main ни в одной форме (ahead равен нулю).
    Delivered,
    /// Ветка впереди main: недоставленные коммиты молчаливое закрытие
    /// теряют (инстанс #2208).
    Undelivered {
        /// Число коммитов впереди (максимум по формам).
        ahead: u64,
        /// Форма рефа-победителя: remote/local (как в выводе скрипта).
        form: String,
        /// Резолв main скриптом (master/main/…).
        main: String,
    },
    /// Проба недоступна (сессия не создана, shell без вывода, fetch
    /// упал, ref не найден, вывод не распарсился) — гейт fail-closed.
    Unknown {
        /// Названная причина по грамматике скрипта/адаптера.
        reason: String,
    },
}

/// Порт пробы доставки ветки (#2610): одна реализация на доску
/// (Gateway исполнителя + чекаут из проводки main), носитель только
/// проводит Arc в адаптеры досок.
#[async_trait]
pub trait BranchDeliveryProbe: Send + Sync {
    async fn probe(
        &self,
        board: &str,
        branch: &str,
        number: u64,
        pr_url: Option<&str>,
    ) -> BranchDelivery;
}

/// Доска задач: чтение строк + мутации носителя (поля+fm синхронны —
/// инвариант «fm ≡ поля» держит реализация).
#[async_trait]
pub trait TaskBoardRepo: Send + Sync {
    async fn read_board(&self, board: &str) -> UsecaseResult<Vec<Task>>;

    /// Все строки доски с этим номером (#1812): номер уникален только в
    /// пределах одного issue-пространства, на общей доске его могут нести
    /// хаб-issue и issue репозитория проекта. Дефолт строит identities из
    /// снапшота — адаптеры без item id возвращают пустые `item_id`/`repo`;
    /// носитель Projects v2 переопределяет метод и несёт оба ключа.
    async fn rows_with_number(&self, board: &str, number: u64) -> UsecaseResult<Vec<RowRef>> {
        Ok(self
            .read_board(board)
            .await?
            .into_iter()
            .filter(|t| t.number() == number)
            .map(|t| RowRef {
                item_id: String::new(),
                number: t.number(),
                title: t.title().to_string(),
                status: t.status(),
                repo: String::new(),
            })
            .collect())
    }

    /// Статусная запись с честным исходом (#1437): Ok несёт исход
    /// подтверждения носителем — echo мутации и серверные кеши не
    /// доказательство применения (инстансы 19–20.11: «обновлена» при
    /// no-op на носителе). Err — мутация не принята (гард, HTTP,
    /// носитель отказал).
    async fn set_status(
        &self,
        board: &str,
        number: u64,
        status: Status,
    ) -> UsecaseResult<StatusDelivery>;
    /// Свежий статус строки с носителя, мимо кэшей доски — гард канона
    /// edit() обязан сверяться с носителем, не со снапшотом (#1235).
    /// None — Status-значения на носителе нет (строки нет на доске /
    /// поле не задано); Some(Empty) — значение носителя непарсящееся.
    async fn row_status(&self, board: &str, number: u64) -> UsecaseResult<Option<Status>>;
    /// Свежий статус строки с НОСИТЕЛЯ мимо всех серверных кешей
    /// (write-through и индексный): доказательство идемпотентного
    /// гарда edit() (#1437, симптом 2 — стейл-писец проводил
    /// перезапись как «переустановку» поверх кеш-лага), отказной
    /// ветки канон-гарда (#1615 — отказ по кеш-виду подтверждается
    /// носителем, легальное ребро идёт по свежему чтению) и материал
    /// verify статусной записи. Реализации без кешей могут не
    /// переопределять — дефолт делегирует row_status.
    async fn fresh_row_status(&self, board: &str, number: u64) -> UsecaseResult<Option<Status>> {
        self.row_status(board, number).await
    }
    /// Предикат присутствия строки на доске — независим от читаемости
    /// Status (строка без поля/в read-лаге всё ещё строка; close-поиск
    /// доски #1236).
    async fn row_exists(&self, board: &str, number: u64) -> UsecaseResult<bool>;
    /// Заявка сессии в слот (claim/спавн-привязка).
    async fn set_session(
        &self,
        board: &str,
        number: u64,
        slot: Slot,
        session: &str,
    ) -> UsecaseResult<()>;

    /// Владельцы сессии по id или префиксу (#2496): строки task_sessions,
    /// чей session_id равен аргументу или начинается с него, включая
    /// cleared; порядок — новейшая строка первой (id DESC). Источник
    /// различения «сессия снесена / сессии не было» для вердикта
    /// session_export. Дефолт — громкий отказ: адаптер без журнала
    /// сессий не отвечает молча пустым списком (пусто = «неизвестна»).
    async fn session_owner_by_id_or_prefix(
        &self,
        _session: &str,
    ) -> UsecaseResult<Vec<SessionOwner>> {
        Err(UsecaseError::Board(format!(
            "session owners for {_session}: carrier does not keep a session journal"
        )))
    }

    /// Заявка ветки задачи (фабрика при спавне: task-env создал env,
    /// ветка `work/task-<row>` существует — ячейка правдива; ADR-041).
    async fn set_branch(&self, board: &str, number: u64, branch: &BranchName) -> UsecaseResult<()>;

    /// Запись canonical PR-ячейки (issue-field «PR») — дозаполнение
    /// демоном из резолва пробы (#1519): пустая/протухшая ячейка при
    /// живом PR по ветке заполняется до мержа. Доменный тип — парс
    /// валидной формы один раз у вызывающего (ревью Low раунда 3:
    /// три копии PrUrl::parse в имплементациях — не контракт). Путь
    /// task_edit (IssueFieldStore, мимо снапшота — «Ветка/PR/Тип живут
    /// мимо снапшота»); read-your-writes не требуется — enrichment
    /// прочтёт носитель следующим проходом.
    async fn set_pr(&self, board: &str, number: u64, pr_url: &PrUrl) -> UsecaseResult<()>;

    /// Запись нестатусных ячеек снапшота доски (Приоритет, Automerge):
    /// поле + кеш-гигиена одним методом (паттерн set_session/set_branch).
    /// Контракт read-your-writes (#1258): после записи read_board отражает
    /// записанные значения сразу — write-through кешированного снапшота
    /// при живой строке, инвалидация при отсутствующей (окно create).
    /// None — ячейку не трогаем. Ветка/PR/Тип живут мимо снапшота —
    /// идут через IssueFieldStore напрямую. direct (#1357) и глубина
    /// пайпа (#2163, ранее fact_track #1631) — как automerge: состояние
    /// на носителе явно, write-through тот же; direct и глубина правятся
    /// на edit (create-only снят #654): не тронутые ячейки приходят как None.
    // Семь параметров (без self) — принятый техдолг #1662: рефактор в value-объект
    // выходит за рамки введения сложности (#1689) и делается отдельно.
    #[allow(clippy::too_many_arguments)]
    async fn set_board_cells(
        &self,
        board: &str,
        number: u64,
        priority: Option<&str>,
        automerge: Option<bool>,
        direct: Option<bool>,
        depth: Option<&str>,
        complexity: Option<&str>,
    ) -> UsecaseResult<()>;

    /// Очистить сессию слота строки (переход в раунд свежих глаз:
    /// ревью/тест-сессии не переживают смену стадии — канон сессий).
    async fn clear_session(&self, board: &str, number: u64, slot: Slot) -> UsecaseResult<()>;
    /// Опубликовать коммент; возвращает три идентичности созданного
    /// коммента (#2270): node_id — верификация доставки и маркировка
    /// (пустой — id недоступен: маркировка невозможна, self-эхо-фильтр
    /// деградирует честно — fail-open); database_id — числовой id для
    /// reply_to; html_url — URL коммента.
    async fn post_comment(&self, number: u64, body: &str) -> UsecaseResult<PostedComment>;
    /// Опубликовать коммент в явный канал (#2399). Дефолт делегирует
    /// `post_comment` (канал носителя без колонки теряется — адаптеры с
    /// каналом переопределяют).
    async fn post_comment_in_channel(
        &self,
        number: u64,
        body: &str,
        _channel: CommentChannel,
        _actor: Option<&str>,
    ) -> UsecaseResult<PostedComment> {
        self.post_comment(number, body).await
    }
    /// Опубликовать коммент с разрешённым автором целиком (#2605):
    /// kind + снимок ссылки. Дефолт несёт только kind прежним портом;
    /// носители с колонкой `actor_ref` переопределяют.
    async fn post_comment_authored(
        &self,
        number: u64,
        body: &str,
        channel: CommentChannel,
        author: Option<&CommentAuthor>,
    ) -> UsecaseResult<PostedComment> {
        self.post_comment_in_channel(number, body, channel, author.map(|a| a.kind.as_str()))
            .await
    }
    /// Закрыть issue (Done по канону = closed).
    async fn close_issue(&self, number: u64) -> UsecaseResult<()>;
    /// Хвост комментов задачи (для wakeup: новые против последнего).
    async fn latest_comments(&self, number: u64) -> UsecaseResult<Vec<CommentRef>>;
    /// Полная карта задачи: агрегат + тело issue + все комменты.
    async fn read_issue(&self, board: &str, number: u64) -> UsecaseResult<IssueView>;
    /// Проба доставки ветки (#2610) для доски: носитель, не знающий
    /// исполнителя (memory-стенд, фейки), отвечает None — гейт зовёт
    /// это Unknown (fail-closed), а не тихим «доставлено».
    fn delivery_probe(&self, _board: &str) -> Option<std::sync::Arc<dyn BranchDeliveryProbe>> {
        None
    }
    /// Окно ленты комментариев от свежего края (#2331): offset новейших
    /// пропускается, берутся ещё limit; возврат — окно по возрастанию
    /// времени внутри окна + честный total носителя. Дефолт — громкий
    /// отказ: адаптер, не умеющий листать ленту за первую страницу,
    /// обязан сказать об этом, а не вернуть молча пустое окно.
    async fn comments_window(
        &self,
        number: u64,
        _offset: usize,
        _limit: usize,
    ) -> UsecaseResult<CommentsWindow> {
        Err(UsecaseError::Board(format!(
            "comments window #{number}: carrier does not paginate the comment feed"
        )))
    }
    /// Окно ленты по каналу (#2399 UC-4): offset/limit — по
    /// отфильтрованному множеству, total — честное число канала.
    /// Дефолт сканирует `comments_window` страницами (кап скана —
    /// окно 500 у юзкейса) и фильтрует локально; носители с каналом
    /// переопределяют прямым запросом.
    async fn comments_window_channel(
        &self,
        number: u64,
        offset: usize,
        limit: usize,
        channel: CommentChannel,
    ) -> UsecaseResult<CommentsWindow> {
        let page = 50usize;
        let mut filtered: Vec<CommentRef> = Vec::new();
        let mut scanned = 0usize;
        loop {
            let window = self.comments_window(number, scanned, page).await?;
            let total = window.total;
            let empty = window.comments.is_empty();
            filtered.extend(window.comments.into_iter().filter(|c| c.channel == channel));
            scanned += page;
            if scanned >= total || empty {
                let count = filtered.len();
                let shown: Vec<CommentRef> = filtered
                    .into_iter()
                    .rev()
                    .skip(offset)
                    .take(limit)
                    .rev()
                    .collect();
                return Ok(CommentsWindow {
                    comments: shown,
                    total: count,
                });
            }
        }
    }
    /// Дешёвое обогащение: только нативные поля issue (сессии/ветка/PR/
    /// приоритет/тип) одним REST-зовом — без тела и повторного snapshot
    /// доски. Snapshot Projects v2 глобальных полей issue не несёт:
    /// без enrichment тик не видит сессии стадии (wakeup недостижим,
    /// needs_spawn вечен — инцидент ночи 15-16.11).
    async fn issue_fields(&self, number: u64) -> UsecaseResult<TaskFields>;
    /// Создание issue (лейбл proj:<project>) + строка на доске board
    /// (Analys — create-дефолт #1135; опция ставится по имени колонки).
    /// kind_name — имя типа в нативном словаре issue Type (task_type_
    /// native_name; #1271): идёт в теле POST одним вызовом, эхо ответа
    /// сверяется с запросом — «silently dropped» без push-доступа ловится
    /// громко на границе носителя. None — тип не ставится (не бывает из
    /// create-юзкейса: дефолт Feature резолвится выше).
    async fn create_issue(
        &self,
        board: &str,
        project: &str,
        title: &str,
        body: &str,
        kind_name: Option<&str>,
    ) -> UsecaseResult<u64>;
    /// html_url issue по номеру — поле квитанции create (#2270).
    /// Дефолт None (адаптеры без носителя не выдумывают URL);
    /// GitHub-хаб отвечает каноническим URL своего репозитория.
    async fn issue_html_url(&self, _number: u64) -> Option<String> {
        None
    }
    /// История правок тела (#2270): total — размер множества строго
    /// после `after_ms`; edits — окно новейших правок в порядке выдачи
    /// носителя (новейшие первыми); predecessor — база диффа окна.
    /// Дефолт — пустая история (моки); живой носитель переопределяет.
    async fn body_edits(
        &self,
        _number: u64,
        _after_ms: u64,
        _limit: usize,
    ) -> UsecaseResult<BodyEdits> {
        Ok(BodyEdits::default())
    }
    /// Самая ранняя записанная правка тела по номерам (#2637): карта
    /// number → edited_ms старейшей ревизии (создание строки — первая
    /// ревизия, метка «(earliest recorded)» полной истории). Номер без
    /// записанных ревизий в карту не попадает (потребитель читает это
    /// как null). Дефолт — пустая карта (адаптеры без носителя ревизий);
    /// живой носитель и стенд переопределяют.
    async fn body_first_edits(
        &self,
        _board: &str,
        _numbers: &[u64],
    ) -> UsecaseResult<std::collections::BTreeMap<u64, u64>> {
        Ok(std::collections::BTreeMap::new())
    }
    /// Запись нативного типа issue (PATCH issue {"type": имя}; #1271):
    /// неизвестное имя — HTTP 422 от GitHub (громко через gherr),
    /// тихий дроп без push-доступа ловится сверкой эха ответа.
    async fn set_issue_type(&self, number: u64, kind_name: &str) -> UsecaseResult<()>;
    /// Переименование (тайтл уникален — дубль отвергается юзкейсом выше).
    async fn rename_issue(&self, number: u64, title: &str) -> UsecaseResult<()>;
    /// Точечная правка fm-ячеек (branch/pr/priority/…) с сохранением контента.
    async fn patch_cells(&self, number: u64, mutate: FmMutator) -> UsecaseResult<()>;
    /// Закрытие с причиной (completed|not_planned).
    async fn close_issue_ext(&self, number: u64, not_planned: bool) -> UsecaseResult<()>;
    /// Архивировать строку доски (терминальную — клин холодного ящика
    /// #1293): Projects v2 убирает её из items (снапшот сжимается),
    /// строка остаётся доступной через unarchive. Реализация НЕ обязана
    /// инвалидинировать снапшот на каждую строку — волна архиваций
    /// держит кеш живым (построчный ре-фетч полного снимка выжег бы
    /// бюджет первой волной); свежий срез даёт invalidate_snapshot.
    async fn archive_row(&self, board: &str, number: u64) -> UsecaseResult<()>;
    /// Сброс снапшота доски: реализация с кешем забывает срез —
    /// следующий read_board читает носитель. Клин зовёт один раз на
    /// волну (финал), не на каждую строку. Дефолт — no-op (носители
    /// без кеша).
    fn invalidate_snapshot(&self, _board: &str) {}
    /// Остаток GraphQL-бюджета носителя (точек): None — носитель не
    /// сообщает, бюджет-гайд клина пропускает.
    fn gql_budget_remaining(&self) -> Option<u64> {
        None
    }
    /// Номера issues репо с точно этим тайтлом (включая закрытые):
    /// dup_check create против холодного ящика (#1293) — тайтл уникален
    /// на доске и после архивации старых строк.
    async fn issues_with_title(&self, title: &str) -> UsecaseResult<Vec<u64>>;
    /// Полная замена тела issue (как записано; fm-шапка стрипается на
    /// границе юзкейса — тела без fm, поля нативные).
    async fn replace_body(&self, number: u64, body_md: &str) -> UsecaseResult<()>;
}

/// Идентичность строки доски — второй ключ адресации (#1812). Номер issue
/// уникален только внутри одного issue-пространства: хаб-issue и issue
/// репозитория проекта на одной доске могут иметь одинаковый номер.
/// `item_id` (Projects v2 item) различает строки; `repo` называет носитель
/// issue — пусто, если адаптер не сообщил (мок/фреймы без репозитория).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowRef {
    pub item_id: String,
    pub number: u64,
    pub title: String,
    pub status: Status,
    pub repo: String,
}

impl RowRef {
    /// Человекочитаемая кандидатура в отказе неоднозначности. Адаптер
    /// без item id (мок/фрейм без Pv2) честно говорит «id unknown» —
    /// пустое место в тексте отказа не выдаёт несуществующий ключ.
    pub fn describe(&self) -> String {
        let id = if self.item_id.is_empty() {
            "id unknown".to_string()
        } else {
            format!("item {}", self.item_id)
        };
        let repo = if self.repo.is_empty() {
            String::new()
        } else {
            format!(", repo {}", self.repo)
        };
        format!(
            "{} «{}» [{}]{}",
            id,
            self.title,
            crate::status_name(self.status),
            repo
        )
    }
}

/// Строка журнала сессий задачи (#2496): факт клейма сессии слотом.
/// `slot` — ключ слота носителя (slot_key); `claimed_at`/`cleared_at` —
/// RFC3339; cleared_at — факт снятия слота, НЕ время сноса сессии
/// исполнителем. Одна сессия может иметь несколько строк (повторный
/// клейм, cleared-история) — потребитель берёт новейшую.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionOwner {
    pub number: u64,
    pub slot: String,
    pub session_id: String,
    pub claimed_at: String,
    pub cleared_at: Option<String>,
}

/// Задача целиком: для карточки task_get (агентские чтения).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueView {
    pub task: Task,
    /// Компонованное тело (совместимость MCP-формата, #2373): итог
    /// первой секцией, затем постановка. Каноничные поля — ниже.
    pub body: String,
    /// Постановка (#2373): тело минус секция «Итог».
    pub statement: String,
    /// Итог (#2373): результат; пусто — секция ещё не написана.
    pub result: String,
    pub comments: Vec<CommentRef>,
    /// Полное число комментариев на носителе (поле `comments` issue),
    /// когда носитель его несёт; None — носитель не заявил, потребитель
    /// откатывается к числу прочитанных (#2331: заголовок окна обязан
    /// называть честный total, а не размер первой страницы фетча).
    pub comments_total: Option<usize>,
}

/// Окно ленты комментариев (#2331): показанный срез в хронологическом
/// порядке (по возрастанию внутри окна) + полное число комментариев
/// на носителе. Окно адресуется от свежего края: offset пропускает
/// столько новейших, limit ограничивает размер окна.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommentsWindow {
    pub comments: Vec<CommentRef>,
    pub total: usize,
}

/// Живой док: содержимое и blob SHA из одного и того же ответа.
/// SHA из кэша `doc_shas` не годится для квитанции удаления (#1658).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocSnapshot {
    pub content: String,
    pub blob_sha: String,
}

/// Результат пост-проверки удаления по дереву commit ref.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostCheck {
    ConfirmedAbsent,
    Disagreement(String),
    Unverified(String),
}

/// Коммит удаления path из вики; бэкап собирается выше по слою.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocDeleteCommit {
    pub commit_sha: String,
    pub post_check: PostCheck,
}

/// Исход append-записи: число строк после записи и то, что случилось с fm —
/// квитанция тула обязана назвать освежение/пропуск `lastmod` (#2154).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppendOutcome {
    pub lines: usize,
    pub fm: crate::fm_guard::AppendFm,
}

/// Вики-репозиторий: чтение/запись доков (MCP docs_*, кроны, дример).
#[async_trait]
pub trait WikiRepo: Send + Sync {
    /// markdown дока по слагу (docs/** без .md); None — не найден.
    async fn read_doc(&self, slug: &str) -> UsecaseResult<Option<String>>;

    /// Чтение с blob SHA живого файла. Defaults are loud: an adapter that
    /// does not implement the delete path must never claim a backup SHA.
    async fn read_doc_with_sha(&self, slug: &str) -> UsecaseResult<Option<DocSnapshot>> {
        Err(UsecaseError::Board(format!(
            "wiki {slug}: read_doc_with_sha is not implemented"
        )))
    }

    /// Снимок для write-пути (#1714): содержимое и blob sha из одного
    /// чтения. Дефолт — адаптер без версий: sha неизвестен, проверка
    /// коммита не требуется; GitHub-адаптер переопределяет живым чтением.
    async fn read_doc_snapshot(&self, slug: &str) -> UsecaseResult<Option<DocSnapshot>> {
        Ok(self.read_doc(slug).await?.map(|content| DocSnapshot {
            content,
            blob_sha: String::new(),
        }))
    }
    /// Снимок для точного поиска (#2053, NFT-1; SQL-фильтр #2612): sha из
    /// префикса архива, корпус целиком (total_docs), доки под префиксом
    /// (docs_seen) и только доки, содержащие иглу (docs), в порядке слага.
    /// Адаптер фильтрует сам: юзкейс считает вхождения по возвращённым
    /// телам (доки без иглы в счёт не дают). Префикс без совпадений —
    /// честный ноль с docs_seen: 0; пустой корпус — громкий отказ
    /// (total_docs: 0). Дефолт громкий: адаптер без снимка не должен
    /// выдавать «ничего не найдено».
    async fn grep_docs(
        &self,
        pattern: &str,
        prefix: &str,
    ) -> UsecaseResult<crate::docs_grep::GrepSnapshot> {
        let _ = (pattern, prefix);
        Err(UsecaseError::Board(
            "wiki: grep_docs is not implemented".into(),
        ))
    }

    /// Пути .md под префиксом (напр. «Projects/uwuwu»), без docs/.
    async fn list_docs(&self, prefix: &str) -> UsecaseResult<Vec<String>>;
    /// Слаги + git blob-sha всех доков (одно дерево): инкрементальный
    /// синк сравнивает sha и читает содержимое ТОЛЬКО изменившихся
    /// (иначе семантик-тик сканирует сотни read_doc до бюджета —
    /// таймаут-каскад 16.11).
    async fn doc_shas(&self) -> UsecaseResult<Vec<(String, String)>>;
    /// Перезапись дока (commit в ветку, ff-only).
    async fn write_doc(&self, slug: &str, content: &str, message: &str) -> UsecaseResult<()>;

    /// Перезапись со снимком версии (#1714): `expected_sha` — blob sha из
    /// чтения, на котором построен `content`. Расхождение в дереве коммита —
    /// RaceRef без повторной мутации; None — адаптер без живой версии.
    /// Дефолт делегирует обычной записи, чтобы моки не несли версию.
    async fn write_doc_checked(
        &self,
        slug: &str,
        content: &str,
        message: &str,
        expected_sha: Option<&str>,
    ) -> UsecaseResult<()> {
        let _ = expected_sha;
        self.write_doc(slug, content, message).await
    }

    /// Append строки в конец существующего дока (ff-only). Несуществующий
    /// таргет — доменный отказ AppendMissing (#1613: append не создаёт,
    /// создание — только docs_write); возвращает строк после записи
    /// (#1353: ответ тула отражает факт, не эхо ввода) и исход fm-ветки
    /// (#2154: `lastmod` := now, шапка без fm не изобретается).
    async fn append_doc(
        &self,
        slug: &str,
        line: &str,
        message: &str,
        now: &str,
    ) -> UsecaseResult<AppendOutcome>;

    /// Атомарная вставка строки таблицы с серверной выдачей глобального
    /// ID (#2614, UC-1): чтение свежего контента, max по классу и запись
    /// — под блокировкой строки дока в одной транзакции адаптера, окно
    /// между чтением агента и записью отсутствует по построению.
    /// Номер от вызывающего не принимается: шаблон несёт `{id}`.
    /// Дефолт громкий — адаптер без реализации не выдаёт «успех».
    async fn insert_numbered_row(
        &self,
        slug: &str,
        anchor: &str,
        class: crate::docs_insert::IdClass,
        row_template: &str,
        message: &str,
        now: &str,
    ) -> UsecaseResult<crate::docs_insert::InsertOutcome> {
        let _ = (anchor, class, row_template, message, now);
        Err(UsecaseError::Board(format!(
            "wiki {slug}: insert_numbered_row is not implemented"
        )))
    }

    /// Удаление файла дока ff-only коммитом; old_blob_sha — снимок живой
    /// версии из квитанции. Несовпадение blob в дереве коммита — явный
    /// RaceRef, без ретрая; файла уже нет — DocAbsentAtRef; дерево
    /// недоступно — PrecheckUnavailable. In-memory моки — стабы и sha не
    /// сверяют: контракт проверяется адаптером Git Data.
    async fn delete_doc(
        &self,
        slug: &str,
        old_blob_sha: &str,
        message: &str,
    ) -> UsecaseResult<DocDeleteCommit> {
        Err(UsecaseError::Board(format!(
            "wiki {slug}: delete_doc is not implemented ({old_blob_sha}, {message})"
        )))
    }
}

/// Коммент задачи в терминах wakeup: идентичность + время создания.
/// `id` — node_id (верификация доставки); `database_id` — числовой id
/// носителя для reply_to (#2270), None у адаптеров без живого POST.
/// `actor_kind` — роль автора на носителе (#2399: пусто у моков без
/// актора); `channel` — канал комментария (#2399 UC-1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentRef {
    pub id: String,
    pub database_id: Option<u64>,
    pub created_ms: u64,
    pub body: String,
    pub actor_kind: String,
    /// Снимок прикладной ссылки автора (#2605): имя OAuth-клиента
    /// при kind `oauth`; штамп релея `owner_answer` при kind `owner`
    /// (#2733); у ролевых авторов — None.
    pub actor_ref: Option<String>,
    pub channel: CommentChannel,
}

/// Штамп релейного поста использованного `owner_answer` (#2733):
/// серверный пост ответа владельца несёт `actor_ref == "owner_answer"`
/// при kind `owner`. Boot-загрузка PG-реестра «своих» поднимает такие
/// посты после рестарта serve; UI-комментарии владельца без штампа
/// будят конвейер (#2605). Единственный источник значения: пост —
/// `post_owner_answer_comment`, загрузка — `state_pg_worker`.
pub const OWNER_ANSWER_RELAY_REF: &str = "owner_answer";

/// Автор комментария одним типом (#2605): kind — роль или литерал
/// `oauth`, `actor_ref` — снимок имени OAuth-клиента на момент
/// записи (переименование клиента строки не переписывает); при kind
/// `owner` — штамп релея [`OWNER_ANSWER_RELAY_REF`] (#2733).
/// `identity` — идентичность автора для посессионного реестра
/// «своих» (#2789, граница (б) #2733): сессия фабричного автора
/// (`ses_…`) либо снимок внешнего исполнителя (`oauth:<имя>`).
/// Значение несёт тот же смысл только там, где вызывающий путь его
/// ставит: ролевой пост без идентичности метится глобально, а пост
/// kind `oauth` и релей без идентичности метки не получают вовсе
/// (None в строке) — вызывающие пути решают это по своему контракту,
/// поле само по себе среза не определяет.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentAuthor {
    pub kind: String,
    pub actor_ref: Option<String>,
    pub identity: Option<String>,
}

impl CommentAuthor {
    pub fn role(kind: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            actor_ref: None,
            identity: None,
        }
    }

    pub fn oauth(snapshot: impl Into<String>) -> Self {
        Self {
            kind: "oauth".to_string(),
            actor_ref: Some(snapshot.into()),
            identity: None,
        }
    }

    /// Снимок идентичности автора (#2789): та же идентичность идёт
    /// в строку комментария (`author_identity`) и в живую метку
    /// реестра «своих» — один источник, расхождение невозможно.
    pub fn with_identity(mut self, identity: Option<String>) -> Self {
        self.identity = identity;
        self
    }
}

tokio::task_local! {
    /// Снимок имени OAuth-клиента текущего MCP-вызова (#2605):
    /// ставит диспетчер /mcp после гейта, читает только резолв
    /// автора комментария. Никогда не берётся из аргументов тула.
    pub static COMMENT_OAUTH_AUTHOR: String;
    /// Признак фабричного клиента транспорта (#2682 UC-148): ставит
    /// диспетчер по конфигу гейта рядом со снимком имени. Читает
    /// только проверка наличия `session` на прямом посте.
    pub static COMMENT_FACTORY_CLIENT: bool;
}

/// Снимок OAuth-автора транспорта текущего вызова, если гейт его дал.
pub fn comment_oauth_author() -> Option<String> {
    COMMENT_OAUTH_AUTHOR.try_with(|s| s.clone()).ok()
}

/// Признак фабричного клиента текущего вызова (#2682): вне скоупа
/// диспетчера — false (обязательность выключена).
pub fn comment_factory_client() -> bool {
    COMMENT_FACTORY_CLIENT.try_with(|b| *b).unwrap_or(false)
}

/// Выполнить будущую работу под транспортом целиком (#2682): снимок
/// имени плюс признак фабричного клиента одним скоупом диспетчера.
pub async fn scoped_comment_transport<Fut: std::future::Future>(
    name: &str,
    factory: bool,
    fut: Fut,
) -> Fut::Output {
    COMMENT_OAUTH_AUTHOR
        .scope(name.to_string(), COMMENT_FACTORY_CLIENT.scope(factory, fut))
        .await
}

/// Результат публикации коммента (#2270): все три идентичности из
/// ответа POST носителя одним возвратом порта.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PostedComment {
    pub node_id: String,
    pub database_id: Option<u64>,
    pub html_url: String,
    /// Эффективный канал поста (#2399): квитанция называет фактическое
    /// место записи и при выводе канала из сессии/цели ответа.
    pub channel: CommentChannel,
}

/// Одна правка тела в истории (#2270): после-образ тела целиком —
/// дифф между соседними правками считает юзкейс.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyEdit {
    /// Метка editedAt в мс (UTC) — граница `after` исключительная.
    pub edited_ms: u64,
    /// Логин редактора.
    pub editor: String,
    /// Полный после-образ тела после этой правки.
    pub after_body: String,
}

/// Окно истории тела (#2270): total — множество строго после after;
/// edits — показанное окно новейших правок в порядке выдачи носителя
/// (новейшие первыми); predecessor — правка непосредственно старше
/// старейшей показанной в полной истории (база её диффа), когда она
/// существует; None — старейшая показанная есть старейшая в истории.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BodyEdits {
    pub total: usize,
    pub edits: Vec<BodyEdit>,
    pub predecessor: Option<BodyEdit>,
}

/// Ссылка на сессию опенкода исполнителя.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSpec {
    /// cwd сессии на исполнителе (мастер-чекаут или env задачи).
    pub directory: String,
    pub title: String,
    /// Агент сессии: дефолтная или роль конвейера (AgentSlot).
    pub agent: AgentSlot,
    /// Именованный агент опенкода (agents/<name>.md в cwd сессии):
    /// боты с fm agent — методичка в agent-md, не в промптах.
    /// Приоритетнее agent-слота.
    pub custom_agent: Option<String>,
    /// Модель спавна — обязательна (#1154, решение владельца 17.11:
    /// единый механизм = карта моделей сервера в теле спавна; body.model
    /// перекрывает любые деф-модели, деф-файлы агентов моделей не несут).
    pub model: ModelRef,
    /// Вариант модели (opencode model.variant, напр. «high»); None — без.
    pub variant: Option<String>,
    /// Bootstrap-сессия подготовки env: НЕ тарифицируется спавн-бюджетом —
    /// логический спавн тарифа = рабочая сессия (e2e 15.11: полный цикл
    /// с ре-энтри съедал 10/10 из-за bootstrap-пар).
    pub bootstrap: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liveness {
    Alive,
    Dead,
    Unknown,
}

/// Последний ответ ассистента сессии (форма message tail сверена живой
/// пробой опенкода 2.3.0: type/finish/content[].text, time.created).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssistantReply {
    /// ms создания сообщения (базовая метка «до промпта» vs «после»).
    pub created_ms: u64,
    /// Текстовые части ответа (content[].text), склеенные новой строкой.
    pub text: String,
    /// finish-маркер присутствует — ответ завершён (иначе ещё стримится).
    pub finished: bool,
    /// Ответ — самое свежее сообщение сессии: после него нет ни промптов,
    /// ни tool-call'ов. «Ход завершён»: агент ответил и ждёт (#1206).
    pub is_latest: bool,
    /// Сырое значение finish-маркера API («stop» | «tool-calls» | …);
    /// None — сообщение ещё стримится. Различает шаг хода
    /// («tool-calls» — тула позади, ход продолжается) и финал хода
    /// (#1209, живая проба 17.11).
    pub finish: Option<String>,
    /// Модель этого ответа (assistant.model: providerID/id) — по ней
    /// видно, какая модель отказала в ходе (#2786).
    pub model: Option<ModelRef>,
    /// Терминальный отказ провайдера в этом ответе (finish=error, error.*).
    /// None — ответ без ошибки (или ошибка не записана в форме).
    pub error: Option<TurnError>,
}

/// Ошибка провайдера в ассистентском ответе (journal сессии, #2786):
/// форма message.error — type/message/status (+ response.body с телом
/// провайдера). Живая проба 2.5.1: 429 приходит как
/// provider.rate-limit с телом 1302/1308 в response.body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnError {
    /// error.type (provider.rate-limit | provider.quota | provider.transport …).
    pub kind: String,
    /// error.status, если OpenCode его записал.
    pub status: Option<u16>,
    /// error.message + тело ответа провайдера (усечённое).
    pub message: String,
}

impl TurnError {
    /// Класс лимита провайдера (#2786): тип rate-limit, статус 429 или
    /// текст про rate/usage limit/too many requests/429. Билинговый
    /// provider.quota (402) сюда не входит — это не лимит времени.
    pub fn is_rate_limited(&self) -> bool {
        let kind = self.kind.to_lowercase();
        let text = self.message.to_lowercase();
        kind.contains("rate-limit")
            || kind.contains("rate_limit")
            || self.status == Some(429)
            || text.contains("429")
            || text.contains("rate limit")
            || text.contains("rate_limit")
            || text.contains("usage limit")
            || text.contains("too many requests")
    }

    /// Usage-лимит (#2875): окно в часы (1308) — ретрай его не лечит,
    /// свитч на фолбэк-модель обоснован.
    pub fn is_usage_limited(&self) -> bool {
        let text = self.message.to_lowercase();
        text.contains("usage limit") || text.contains("\"1308\"")
    }

    /// Concurrency/requests-лимит (#2875): короткое окно (1302) —
    /// модель не свитчим, ход долечивает ретрай плагина. Usage старше:
    /// при обоих маркерах это usage.
    pub fn is_concurrency_limited(&self) -> bool {
        if self.is_usage_limited() {
            return false;
        }
        let text = self.message.to_lowercase();
        text.contains("rate limit reached for requests")
            || text.contains("\"1302\"")
            || text.contains("rate limit exceeded")
            || text.contains("rate_limit_error")
    }

    /// Прерванный ход (#2793): kind `aborted` без регистра или фраза
    /// про невозобновляемость в сообщении. Матчит также ручные и
    /// пик-interrupt — поведение то же (возврат комментарием), текст
    /// коммента причину не обещает.
    pub fn is_interrupted(&self) -> bool {
        if self.kind.eq_ignore_ascii_case("aborted") {
            return true;
        }
        let text = self.message.to_lowercase();
        text.contains("interrupted repeatedly") || text.contains("will not be resumed")
    }

    /// Метка класса ошибки для подписей (#2793): пустой kind
    /// нормализован — единственная точка правила для коммента возврата
    /// и подписи парковки.
    pub fn kind_label(&self) -> &str {
        if self.kind.is_empty() {
            "unknown"
        } else {
            self.kind.as_str()
        }
    }

    /// Исключения транзиентности (#2793 вариант B) с приоритетом над
    /// позитивными маркерами: auth/invalid credential, no-route/model
    /// unavailable, биллинговый provider.quota без 429.
    fn is_owner_park(&self) -> bool {
        let kind = self.kind.to_lowercase();
        let text = self.message.to_lowercase();
        if kind.contains("auth") || text.contains("invalid credential") {
            return true;
        }
        if kind.contains("no-route") {
            return true;
        }
        if text.contains("model unavailable") || text.contains("no route") {
            return true;
        }
        kind.contains("quota") && self.status != Some(429)
    }

    /// Транзиентный отказ провайдера — ход завершился, но сам не
    /// продолжится (#2793, слово владельца 20.12.2026 вариант B):
    /// статус 429/5xx, kind transport/timeout/overloaded/rate-limit,
    /// сообщение про таймаут/перегрузку. Исключения с приоритетом над
    /// транзиентностью: auth/invalid credential, no-route/model
    /// unavailable, биллинговый provider.quota без 429 — те паркуются
    /// владельцу.
    pub fn is_transient(&self) -> bool {
        !self.is_owner_park() && self.has_transient_marker()
    }

    /// Позитивные маркеры транзиентности (#2793): статус 429/5xx или
    /// kind/message с транспортным маркером.
    fn has_transient_marker(&self) -> bool {
        if self.status == Some(429) {
            return true;
        }
        if self.status.is_some_and(|s| (500..600).contains(&s)) {
            return true;
        }
        let kind = self.kind.to_lowercase();
        let kind_hit = [
            "transport",
            "timeout",
            "overloaded",
            "rate-limit",
            "rate_limit",
        ]
        .iter()
        .any(|m| kind.contains(m));
        if kind_hit {
            return true;
        }
        let text = self.message.to_lowercase();
        text.contains("timed out") || text.contains("overloaded")
    }
}

/// Проба терминального состояния последнего хода сессии (#2793):
/// liveness видит сессию, а не ход — после рестартов serve ход мог
/// оборваться (idle `failed` + aborted-ошибка или ассистент с
/// aborted/транзиентной провайдерной ошибкой, срез 0) при живой
/// сессии. Эскалация сталла по пробе решает: вернуть строку в стадию
/// комментарием или парковаться владельцу.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnProbe {
    /// Ошибка терминального хода из носителя журнала (idle при
    /// `outcome="failed"`, иначе ассистентское сообщение); None —
    /// терминальной ошибки в хвосте нет.
    pub error: Option<TurnError>,
    /// Исход последнего завершённого хода из idle-записи листинга
    /// хвоста («failed»|«interrupted»|…), если запись найдена.
    pub idle_outcome: Option<String>,
    /// После записи ошибки ход продолжился: первый сверху ассистент
    /// новее записи ошибки (завершён или ещё стримится). User-промпт
    /// сам по себе superseded не ставит (пинги/wakeup — user-записи).
    pub superseded: bool,
    /// `time.created` записи-источника выбранной ошибки (idle при
    /// ошибке из idle, иначе ассистентского сообщения) — метка смерти
    /// для границы возвратов.
    pub death_created_ms: Option<u64>,
}

impl TurnProbe {
    /// Ход мёртв или транзиентно отказал и не superseded: эскалация
    /// возвращает строку в стадию вместо парковки (#2793).
    pub fn returnable_turn(&self) -> bool {
        !self.superseded
            && self
                .error
                .as_ref()
                .is_some_and(|e| e.is_interrupted() || e.is_transient())
    }

    /// Носитель в usage-лимите (#3025): окно лимита ещё живо — пинговать
    /// сессию значит сжечь ход тем же отказом. Единственный носитель
    /// предиката (uwuwu#3066): дример, wakeup-удержание, мастер-пара и
    /// кроны судят через него.
    pub fn usage_limited_fresh(&self, now_ms: u64) -> bool {
        usage_limit_window_open(
            self.error.as_ref(),
            self.superseded,
            self.death_created_ms.unwrap_or_default(),
            now_ms,
        )
    }
}

/// Окно usage-лимита открыто: терминальная ошибка хода — usage-класса,
/// не superseded (сессию не продолжили вручную, #3024), и моложе TTL
/// фолбэка. С возрастом TTL и старше — false: пробная попытка идёт
/// обычным путём, при новом отказе окно меряется от его created_ms.
/// TTL — `RATE_LIMIT_FALLBACK_TTL_MS` (30 мин).
pub(crate) fn usage_limit_window_open(
    error: Option<&TurnError>,
    superseded: bool,
    death_created_ms: u64,
    now_ms: u64,
) -> bool {
    match error {
        Some(err) if err.is_usage_limited() && !superseded => {
            now_ms.saturating_sub(death_created_ms)
                < crate::pipeline::rate_limit_recovery::RATE_LIMIT_FALLBACK_TTL_MS
        }
        _ => false,
    }
}

/// Устройство-исполнитель из реестра (#2475): маршрут спавна живёт
/// в реестре, не в конфиге сервера. Источник — `DeviceRouteSource`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceRoute {
    pub name: String,
    pub url: String,
    pub is_default: bool,
    pub enabled: bool,
    pub projects: Vec<String>,
}

/// Источник маршрутов реестра устройств для роутера сессий (#2475):
/// PG-реализация — в сервере, стендовая — одна зашитая запись.
#[async_trait]
pub trait DeviceRouteSource: Send + Sync {
    async fn device_routes(&self) -> UsecaseResult<Vec<DeviceRoute>>;
}

#[async_trait]
pub trait AgentSessionGateway: Send + Sync {
    async fn create_session(&self, spec: &SessionSpec) -> UsecaseResult<String>;
    /// Префлайт MCP-авторизации спавна (#2519, UC-1): валидна только
    /// запись `uwuwu` со статусом connected в `GET /mcp` за директорией
    /// создаваемой сессии. Дефолт Ok — гейтвеи без пробы (фейки портов)
    /// не переопределяют; прод-клиент опрашивает pending/absent до
    /// бюджета (живой стенд 2.4.2, С0: запрос за свежей директорией сам
    /// доводит сервер до connected без создания сессии — ветка A).
    /// Декоратор бюджета вызывает пробу до регистрации спавна и только
    /// для не-bootstrap сессий; отказ — `McpPreflight`, спавн и prompt
    /// не происходят, бюджет не сжигается.
    async fn mcp_preflight(&self, _directory: &str) -> UsecaseResult<()> {
        Ok(())
    }
    /// Актуализация снимка MCP-каталога локации под текущую поверхность
    /// тулов сервера (#2658, ветка A пробы P0): гейтвей сверяет
    /// watermark локации с surface_hash и при отставании выполняет
    /// connect-only re-init локации (POST .../mcp/uwuwu/connect —
    /// на подключённой локации это полный re-init снимка, mid-life
    /// сессии видят свежий каталог). Исход — `McpSurfaceOutcome`
    /// (#2684): переход выполнен / уже свежая (или гейтвей без
    /// поверхности) / мёртвый каталог в реестре. Дефолт Fresh.
    async fn mcp_surface_refresh(&self, _directory: &str) -> UsecaseResult<McpSurfaceOutcome> {
        Ok(McpSurfaceOutcome::Fresh)
    }
    async fn prompt(&self, session: &str, text: &str) -> UsecaseResult<()>;
    /// Пин агента слота на живой сессии перед доставкой хода (#1300):
    /// opencode `POST /session/:id/agent` (switchAgent). Живая проба
    /// 2.3.2: session.agent персистится; prompt-эндпоинт агент-поле не
    /// несёт (openapi additionalProperties:false — тихий discard), поэтому
    /// пин живёт отдельным зовном. Дефолт no-op — гейтвеи без ручки
    /// (фейки портов) не переопределяют; прод-клиент и бюджет-обёртка
    /// несут настоящую механику (прецедент abort_session).
    async fn switch_agent(&self, _session: &str, _agent: Agent) -> UsecaseResult<()> {
        Ok(())
    }
    /// Актуализация модели живой сессии по текущей карте (#1923) перед
    /// доставкой промпта: opencode `POST /session/:id/model`
    /// (204, модель действует со следующего model call). Идемпотентна —
    /// совпадающая модель не отправляет запрос (лишний model-switched
    /// сдвигал бы активность и забивал ленту). Ok(true) — модель сменена,
    /// Ok(false) — уже совпадала. Дефолт Ok(false) — гейтвеи без ручки
    /// (фейки портов) не переопределяют; прод-клиент и бюджет-обёртка
    /// несут настоящую механику (прецедент switch_agent).
    async fn switch_model(&self, _session: &str, _model: SpawnModel) -> UsecaseResult<bool> {
        Ok(false)
    }
    /// Slash-команда сессии (детерминированные shell-блоки — env-подготовка,
    /// спавн стадий task-env #1431). Бюджет ожидания ответа: POST /command
    /// синхронен — opencode отвечает после полного завершения shell-блока,
    /// per-request таймаут обязан покрывать длительность скрипта; бюджет
    /// приходит от юзкейса (та же механика, что у run_shell),
    /// общий клиентский таймаут адаптера не трогается.
    async fn run_command(
        &self,
        session: &str,
        name: &str,
        args: &str,
        budget_ms: u64,
    ) -> UsecaseResult<()>;
    /// Прямой shell в рабочей директории сессии БЕЗ LLM-поворота (#1526:
    /// вырезаем slash-команду task-env-gc — её user-сообщение
    /// «ENV-GC … / Служебная команда конвейера…» плодило мусорные сессии
    /// в листинге исполнителя и жгло поворот на проход). POST
    /// /session/:id/shell синхронен (204 после завершения shell-блока);
    /// per-request таймаут = budget_ms. Возврат: stdout shell-блока при
    /// завершённом статусе; None — дедлайн (исхода нет). Транспортный Err
    /// — отказ запроса (юзкейс считает строкой failed). Дефолт Err:
    /// фейки без shell-ручки отказывают громко, не тихим None.
    async fn run_shell(
        &self,
        _session: &str,
        _command: &str,
        _budget_ms: u64,
    ) -> UsecaseResult<Option<String>> {
        Err(UsecaseError::Session(
            "run_shell не поддерживается гейтвеем".into(),
        ))
    }
    async fn liveness(&self, session: &str) -> Liveness;
    async fn delete_session(&self, session: &str) -> UsecaseResult<()>;
    /// Прервать активный ход сессии (преемпшен CUP #1259): opencode
    /// `POST /session/:id/abort` — «stop any ongoing AI processing».
    /// Дефолт Ok(()) — фейки портов не переопределяют; прод-гейтвеи
    /// (opencode, budget-обёртка) несут настоящую ручку.
    async fn abort_session(&self, _session: &str) -> UsecaseResult<()> {
        Ok(())
    }
    /// Бюджетная проба без мутаций (преемпшен #1259: готовность
    /// кандидата проверяется ДО гашения жертвы — жертва зря не гибнет).
    /// Дефолт true — ограничение только у budget-обёртки.
    fn spawn_allowed(&self) -> bool {
        true
    }
    /// Занятость окна контекста сессии, % лимита модели исполнителя
    /// (#1221, ADR-082): токены свежайшего assistant-поворота против
    /// limit.context каталога моделей — `session.tokens` кумулятивен
    /// и непригоден. Ok(None) — не измерить (assistant-поворотов нет /
    /// модели нет в каталоге); Err — транспортный отказ (тик переживает
    /// пропуском). Дефолт None — гейтвеи без ручки (фейки) не измеряют.
    async fn context_usage_pct(
        &self,
        _session: &str,
        _model: &ModelRef,
    ) -> UsecaseResult<Option<f64>> {
        Ok(None)
    }
    /// Нативный компакт сессии (#1221, ADR-082): POST /session/:id/compact —
    /// durable admission («исполнится на ближайшей границе шага», сам будит
    /// idle-луп сессии). Дефолт Ok(()) — фейки портов не переопределяют;
    /// прод-гейтвеи (opencode, budget-обёртка) несут настоящую ручку
    /// (прецедент abort_session).
    async fn compact_session(&self, _session: &str) -> UsecaseResult<()> {
        Ok(())
    }
    /// Абсолютные токены контекста (свежайший assistant-поворот), uwuwu#3258:
    /// порог автокомпакта девелопера пары задан в токенах, не в процентах.
    /// Ok(None) — не измерить; дефолт — не поддерживается.
    async fn context_tokens(&self, _session: &str) -> UsecaseResult<Option<u64>> {
        Ok(None)
    }
    /// Перенос сессии в другой каталог (`POST /session/:id/move`): у пары —
    /// только возврат девелопера из env прошлого батча в стабильный каталог
    /// (uwuwu#3425). Дефолт — не поддерживается, повтор следующим тиком.
    async fn move_session(&self, _session: &str, _directory: &str) -> UsecaseResult<()> {
        Err(UsecaseError::Session(
            "move_session не поддерживается гейтвеем".into(),
        ))
    }
    /// Живые фоновые джобы сессии (#1823): Ok(None) — running-джобов
    /// нет; Ok(Some(age_ms)) — есть, возраст младшего running-джоба
    /// (uwuwu#3009: max started)
    /// (now − Job.Time.started исполнителя). Дефолт Err — ручки нет
    /// (прецедент run_shell): тихий Ok(None) без ручки маскировал бы
    /// баг под «джобов нет», гейт молча возвращал бы старую механику.
    async fn background_busy(&self, session: &str) -> UsecaseResult<Option<u64>> {
        Err(UsecaseError::Session(format!(
            "background_busy не поддерживается гейтвеем ({session})"
        )))
    }
    /// ms последней активности сессии (последнее сообщение) или None.
    async fn last_activity_ms(&self, session: &str) -> UsecaseResult<Option<u64>>;
    /// Маркер незавершённой компакции (#1857): ms создания свежайшего
    /// compaction-сообщения журнала со `status=running` — нативный
    /// compact в полёте, ходы сессии блокированы до его завершения.
    /// Ok(None) — маркера нет (компакция не идёт или уже завершена/
    /// упала). Err — транспортный отказ пробы. Дефолт Ok(None) —
    /// фейки портов не переопределяют; прод-клиент и бюджет-обёртка
    /// несут настоящую пробу (прецедент context_usage_pct).
    async fn compaction_running_ms(&self, _session: &str) -> UsecaseResult<Option<u64>> {
        Ok(None)
    }
    /// Последний ассистентский ответ сессии (для ботов: ожидание реплая).
    async fn last_assistant_reply(&self, session: &str) -> UsecaseResult<Option<AssistantReply>>;
    /// Проба терминального состояния последнего хода (#2793): ошибка,
    /// idle-исход, superseded и метка смерти. Дефолт через
    /// `last_assistant_reply` (фейки не переопределяют): ошибка оттуда,
    /// `idle_outcome: None`, `superseded: false` — ошибка в самом
    /// последнем ответе, новее нечего; смерть — его `created_ms`.
    /// Прод-клиент опенкода читает оба носителя журнала (idle+assistant).
    async fn last_turn_probe(&self, session: &str) -> UsecaseResult<Option<TurnProbe>> {
        Ok(self
            .last_assistant_reply(session)
            .await?
            .map(|reply| TurnProbe {
                error: reply.error,
                idle_outcome: None,
                superseded: false,
                death_created_ms: Some(reply.created_ms),
            }))
    }
    /// Список сессий исполнителя (для дримера: idle-детект).
    async fn list_sessions(&self) -> UsecaseResult<Vec<SessionInfo>>;
    /// Экспорт сессии (сообщения/сводка) — контент для дримера.
    async fn export_session(&self, session: &str) -> UsecaseResult<String>;
}

/// Сессия исполнителя в терминах дримера.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: String,
    /// Заголовок сессии на носителе (bootstrap env-gc: «env-gc {доска}»;
    /// точный ключ рипера протухших bootstrap-сессий #1526 — матчинг
    /// только по нему, каталог/агент для опознания не годятся).
    pub title: String,
    pub agent: String,
    /// Директория сессии (cwd); пустая — исполнитель не отдал location:
    /// вне раскладки гарда спавна (#1163), никогда не матчится.
    pub directory: String,
    /// ms эпохи последнего обновления.
    pub updated_ms: u64,
    /// Родительская сессия: у дочерних агентов крона/чата она есть. Дочки
    /// не самостоятельные источники опыта — их работа входит в родителя
    /// (слово владельца 10.12, #2284); у корневых сессий None.
    pub parent_id: Option<String>,
    /// «succeeded»|«failed»|… финал ПОСЛЕДНЕГО завершённого хода (при новом
    /// ходе не очищается — живость не выражает, для этого `busy`).
    pub outcome: String,
    /// Токены сессии (in+out): пустышки-прерывания = 0 — дример их не берёт.
    pub total_tokens: u64,
    /// Ход идёт прямо сейчас (`time.busy > time.idle` в API исполнителя):
    /// семантика LLM-траты для CUP-капа. `outcome` — атрибут последнего
    /// завершённого хода и при новом ходе не очищается, «живость» он не
    /// выражает (разбор #1231).
    pub busy: bool,
}

/// Состояние PR проекта: источник вердиктов автомержа.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrState {
    /// PR не найден ни по ячейке, ни по ветке.
    Missing,
    /// PR-URL задан в PR-форме, но вендор хоста гейтвеем не управляется
    /// (чужой GHE-хост, Gitea-инстанс без токена, API-отказ инстанса):
    /// строка ждёт владельца в Review — не bounce (#1269).
    Foreign,
    /// GitHub считает (mergeable=null / чеки бегут): вердикт следующего тика.
    Pending,
    /// Квота GitHub исчерпана (defer-гейт адаптера, #2439): состояние
    /// неизвестно до reset/backoff. Матрица полей по классам отказа:
    /// Core с reset — `reset_epoch=Some`, `retry_after_secs=None`;
    /// Core без reset и GraphQL-лимит — `retry_after_secs=Some`
    /// (применённый backoff); Secondary — `retry_after_secs=Some`
    /// (эффективная задержка гейта). Пустой обоих полей вариант
    /// конструкторы не производят.
    Deferred {
        reset_epoch: Option<i64>,
        retry_after_secs: Option<u64>,
    },
    Open {
        mergeable: bool,
        ci_green: bool,
        /// Зелёный ли вердикт прочитан из проверок головы (GitHub —
        /// только когда контексты головы прочитаны и это зелёный либо
        /// красный вердикт; Gitea — только когда combined status
        /// прочитан, #2619). false на GitHub — вердикт неизвестен
        /// (пустой rollup головы или зелёный вердикт конфликтной
        /// головы, #2725), на Gitea — конвенция ADR-112: required-чеки
        /// держит форж, фабрика их не читала; проводной ci_green в
        /// pr_status такой вердикт зелёным не отдаёт.
        ci_verified: bool,
        /// Допустимость сочетания «голова + текущая база»: CI-ран считался
        /// на merge-рефе с базой на момент его создания (#2189).
        /// Вендорную пробу ставят адаптеры. GitHub: при разрешающем
        /// `mergeable_state` (`clean`/`unstable`) — true независимо от
        /// снимка, потому что GitHub подтвердил текстовый мерж против
        /// текущего конца базы, а CI этого сочетания не гонял (гард #2189
        /// ослаблен осознанно, #2468; компенсация — post-merge CI мастера);
        /// при `behind` — false (strict-удержание, bounce «обнови ветку»).
        /// Gitea — true по конвенции ADR-112 без доказательства свежести
        /// (остаток #2189: без block_on_outdated_branch класс жив и на
        /// этом плече).
        base_fresh: bool,
    },
    Merged,
    /// PR закрыт без мержа (#2613): `head_ref` — голова PR из тела пробы.
    /// Демон различает по ней собственный закрытый PR строки (голова ==
    /// ветка строки → bounce в работу) от целевого закрытого PR в ячейке
    /// (чужая/неизвестная голова или пустая ветка строки → терминально
    /// в Review). Веточная проба по построению даёт равенство.
    Closed {
        head_ref: Option<String>,
    },
}

/// Вердикт пробы вместе с PR, о котором вердикт (#1519): url — конкретная
/// цель вердикта — идентифицированный PR (ячейка, если она жива; иначе —
/// веточная проба; Foreign — URL ячейки); None — цели вердикта нет
/// (Missing: ветки/URL нет или PR не существует). Демон дозаполняет
/// canonical PR-ячейку этим URL до мержа и мержит по нему — мержится ровно
/// то, что прощупано.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrProbe {
    pub state: PrState,
    pub url: Option<String>,
    /// SHA головы PR-ветки на момент пробы (#2526): гейт повторного
    /// тестирования сверяет его с HEAD на момент fail тестера. None —
    /// проба не несёт голову (Deferred/Missing/Foreign, тело без sha):
    /// гейт инертен fail-open.
    pub head_sha: Option<String>,
}

#[async_trait]
pub trait PrGateway: Send + Sync {
    /// Проба PR: по ячейке (URL) либо по head-ветке.
    async fn probe(
        &self,
        project_repo: &str,
        pr_url: Option<&str>,
        branch: Option<&str>,
    ) -> UsecaseResult<PrProbe>;
    /// Мерж PR (merge-commit; Gitea — мерж или нативное расписание
    /// авто-мержа #1848: Ok = «принято форжем», факт мержа добирает probe).
    async fn merge(&self, project_repo: &str, pr_url: &str) -> UsecaseResult<()>;
}

/// Вердикт зонда «required CI на голове ветки» (uwuwu#2492 срез 2).
/// Required-контексты — union classic branch protection и branch
/// rules (uwuwu#2559); без достоверного набора ни в одном источнике
/// вердикт Uncovered, а не тихое Green.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MasterCiVerdict {
    /// Все required завершены успешно (или required-контекстов нет).
    Green,
    /// Хотя бы один required завершён провалом.
    Red {
        failed_required: Vec<String>,
        run_urls: Vec<String>,
    },
    /// Хотя бы один required в работе или ещё не отрепорчен.
    Pending,
    /// Квота исчерпана (defer-гейт адаптера): вердикта нет до reset.
    Deferred,
    /// Ни classic protection, ни branch rules достоверного
    /// required-набора не дали (uwuwu#2559).
    Uncovered,
}

/// Голова ветки по дешёвой пробе (uwuwu#2492): тик сверяет sha с
/// маркером до полного зонда чеков, поэтому голова — отдельный вызов.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MasterCiHead {
    Sha(String),
    Deferred,
}

/// Зонд required CI головы ветки (uwuwu#2492 срез 2). Отдельный порт,
/// не расширение PrGateway: единственная реализация — GitHub-адаптер;
/// проход тика доходит только до досок с явным флагом применимости
/// (BoardPlan.master_ci_applies), поэтому вендорного вердикта здесь нет.
#[async_trait]
pub trait MasterCiProbe: Send + Sync {
    /// Текущий sha головы ветки одним GET (или Deferred под гейтом квоты).
    async fn head_sha(&self, project_repo: &str, branch: &str) -> UsecaseResult<MasterCiHead>;
    /// Полная классификация required-контекстов на заданном sha:
    /// union protection и branch rules → контексты, состояние имени —
    /// check-runs, иначе combined status коммита.
    async fn master_ci(
        &self,
        project_repo: &str,
        branch: &str,
        sha: &str,
    ) -> UsecaseResult<MasterCiVerdict>;
}

/// Маркер эпизода watcher красного master (uwuwu#2492): один на пару
/// (доска, репозиторий), персистентность — TickStateStore.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MasterCiMark {
    pub sha: String,
    pub verdict: MasterCiVerdictMark,
    pub task: Option<u64>,
    /// Тайтл уже занят дублем вне снапшота (холодный ящик): на том же
    /// sha второй create не повторяется никогда.
    #[serde(default)]
    pub title_taken: bool,
    /// Упавшие required последнего Red-эпизода — тело повторного create.
    #[serde(default)]
    pub failed_required: Vec<String>,
    #[serde(default)]
    pub run_urls: Vec<String>,
    pub checked_ms: u64,
}

/// Сериализуемая форма вердикта в маркере (MasterCiVerdict несёт
/// данные Red отдельно — поля маркера выше).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MasterCiVerdictMark {
    Green,
    Red,
    Pending,
    Uncovered,
}

/// Трек незавершённого крон-рана (#1480, снос журнала): файр записан —
/// ран ждёт факта завершения от сессии исполнителя. Пустая строка сессии —
/// краш между записью файра и спавном: тишина-детект ведёт по fired_ms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronRunTrack {
    pub session: String,
    pub fired_ms: u64,
    /// last_fire до этого рана: повтор после usage-лимита (#3132) идёт
    /// с исходным окном аудита, не сдвигая его на попытку повтора.
    pub prev_fire_ms: Option<u64>,
    /// Доставленные повторы после usage-лимита (#3132); предел —
    /// `USAGE_RETRY_CAP` (#3334), старый state читается как 0.
    pub usage_retries: u32,
}

/// Машинный учёт крона (state.json, секция `crons`, #1480 — снос журнала):
/// last_fire — факт файра (источник is_due вместо журнальной строки),
/// anchor — якорь первой встречи (None не файрит: крон без факта ждёт
/// ближайшей плановой минуты, #1517 — класс масс-догона на потере state),
/// run — незавершённый ран (детект тишины), deferred_since — файр due,
/// но отложен (детект пропуска), deferred_minute — jst-индекс плановой
/// минуты отложенного файра (Cron-вид; вытеснение следующей минутой =
/// потерянный файр, #2828), fails — счётчик отказов (канон ADR-103
/// «счётчики отказов — в state»), last_fail — время и причина последнего
/// отказа (видимая запись в cron_list; раньше причина жила только в логе,
/// которого после ротации деплоя нет, #2828).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CronRow {
    pub last_fire_ms: Option<u64>,
    pub anchor_ms: Option<u64>,
    pub deferred_since_ms: Option<u64>,
    pub deferred_minute: Option<u64>,
    /// Держатель эпизода отложения, запомненный при взводе (#2828, ревью
    /// раунд 2): причина вытеснения называет его, даже если в тик
    /// обнаружения кап уже свободен.
    pub deferred_cause: Option<String>,
    pub run: Option<CronRunTrack>,
    pub fails: u32,
    pub last_fail_ms: Option<u64>,
    pub last_fail_reason: Option<String>,
    /// Последняя потерянная плановая минута (#2828, ревью раунд 1):
    /// отдельный слот — периодическая причина порогового детекта не
    /// затирает запись о вытеснении/истечении окна.
    pub last_miss_ms: Option<u64>,
    pub last_miss_reason: Option<String>,
}

/// Персистентное состояние кронов — третий делегат StateStore
/// (рядом с TickStateStore); md-мастер остаётся чистой
/// декларацией, runtime-факты — в state (канон ADR-103).
pub trait CronStateStore: Send + Sync {
    fn cron_row(&self, name: &str) -> CronRow;
    fn set_cron_row(&self, name: &str, row: CronRow);
    fn save(&self) -> UsecaseResult<()>;
}

/// Watermark поверхности MCP-тулов (#2658): per (база serve,
/// директория) — последнее значение surface_hash сервера, для
/// которого локация заведомо переподключена эффективным переходом.
/// None — локация ни разу не актуализирована (stale по определению).
pub trait McpSurfaceStore: Send + Sync {
    fn mcp_surface_get(&self, base: &str, directory: &str) -> Option<String>;
    fn mcp_surface_set(&self, base: &str, directory: &str, surface_hash: &str);
    /// Реестр мёртвых локаций (#2684): отметка per (base, directory)
    /// переживает смену поверхности; пишет только boot-pass по
    /// подтверждённому GET-404. Дефолты — отметок нет (фейки).
    fn mcp_surface_dead_marked(&self, _base: &str, _directory: &str) -> bool {
        false
    }
    fn mcp_surface_dead_mark(&self, _base: &str, _directory: &str) {}
    fn mcp_surface_dead_clear(&self, _base: &str, _directory: &str) {}
    /// Доказательство ручки `/mcp` базы: хотя бы один watermark базы.
    fn mcp_surface_dead_proven(&self, _base: &str) -> bool {
        false
    }
    /// Один персист отметок в конце boot-pass, если писались.
    fn mcp_surface_flush_dead(&self) {}
}

/// Исход актуализации поверхности локации (#2684): вместо bool —
/// переход / свежая / пропуск по реестру мёртвых.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpSurfaceOutcome {
    Transitioned,
    Fresh,
    SkippedDead,
}

/// Часы: домен считает минуту UTC; оркестрация — эпоху.
pub trait Clock: Send + Sync {
    fn utc_minute(&self) -> UtcMinute;
    fn now_ms(&self) -> u64;
    /// Пауза между контрольными чтениями носителя после мутации (#1331,
    /// план-контракт «3×1с»): смягчает ложные Stale-отказы на секундном
    /// лаге видимости носителя. Дефолт — мгновенный возврат: фейки часов
    /// тестов не спят; SystemClock спит реально.
    fn sleep_ms(&self, _ms: u64) {}
}

/// Снимок окна подписки провайдера моделей (лимитный гейт сталл-детекта,
/// #1477): факт «окно подписки исчерпано» — глобальный для подписки, не
/// пер-сессионный.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuotaSnapshot {
    /// Окно подписки исчерпано — ходы провайдера встают на паузу.
    pub exhausted: bool,
    /// Заполнение окна в процентах, если провайдер его отдал.
    pub window_pct: Option<u8>,
    /// Заявленный провайдером резет (epoch ms), если отдал; ядро резет
    /// не вычисляет — пауза по факту повторных проб.
    pub reset_at_ms: Option<u64>,
}

/// Проба квоты подписки провайдера моделей (#1477): гейт сталл-детекта
/// классифицирует лимитную тишину (простой ходов из-за исчерпания окна
/// подписки — не сбой сессии). Привязка к провайдеру — за трейтом
/// (требование владельца 23.11.2026): ядро видит только факт окна;
/// конкретный эндпоинт — адаптер сервера. Err — проба недоступна (сеть,
/// дрейф формы; off — это отсутствие пробы, None): гейт пропускает,
/// старая механика сталл-детекта живёт — проба улучшение, не зависимость.
#[async_trait]
pub trait QuotaProbe: Send + Sync {
    /// Провайдер подписки пробы (#2271 срез F): гейт применяет паузу
    /// только к строкам, чья модель этапа этого провайдера. Пусто —
    /// проба не привязана к провайдеру (фейки старых сцен).
    fn provider(&self) -> &str {
        ""
    }

    async fn probe(&self) -> UsecaseResult<QuotaSnapshot>;
}

/// Нативные поля issue (сессии/ветка/PR/приоритет/тип): fm-зеркало снесено.
#[async_trait]
pub trait IssueFieldStore: Send + Sync {
    /// Значения полей задачи (непустые).
    async fn load(&self, number: u64) -> UsecaseResult<std::collections::HashMap<String, String>>;
    /// Батч-запись: Some — значение, None — очистка.
    async fn store(&self, number: u64, patch: &[(&str, Option<String>)]) -> UsecaseResult<()>;
}

/// Дайджест задачи для семантического индекса (юзер-стори: «найти решённое
/// раньше по вики/задачам/опыту»).
#[derive(Debug, Clone)]
pub struct IssueDigest {
    pub number: u64,
    pub title: String,
    pub body: String,
}

/// Комментарий задачи для семантического индекса (uwuwu#2367):
/// дословные решения живут в комментариях — поиск обязан их видеть.
#[derive(Debug, Clone)]
pub struct IssueCommentDigest {
    pub comment_id: i64,
    pub number: u64,
    pub actor_kind: String,
    pub actor_ref: Option<String>,
    /// День создания в UTC (YYYY-MM-DD) — часть шапки чанка.
    pub created_day: String,
    pub body: String,
}

/// Метка задачи для кэша дайджестов (uwuwu#3297): номер и `updated_at`
/// прочитанной версии в unix-микросекундах UTC (правка тела в той же
/// миллисекунде, что и предыдущая, замечается). Тела нет.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueStamp {
    pub number: u64,
    pub updated_at_us: i64,
}

/// Источник задач для индексации поиска (реализация — hub; memory-стенд — нет).
#[async_trait]
pub trait IssueIndexSource: Send + Sync {
    /// Последние задачи репо-хаба (новейшие первыми), до limit: только
    /// номер и `updated_at`, без тел (uwuwu#3297).
    async fn recent_issue_stamps(&self, limit: usize) -> UsecaseResult<Vec<IssueStamp>>;

    /// Дайджесты задач по номерам (`recent_issue_stamps` даёт кандидатов):
    /// тела читаются только тех задач, что изменились с прошлого тика
    /// (uwuwu#3297). Новейшие первыми, до limit.
    async fn recent_issues(&self, limit: usize, numbers: &[u64])
        -> UsecaseResult<Vec<IssueDigest>>;

    /// Непроиндексированные комментарии (слага ещё нет в индексе),
    /// новейшие первыми, до limit. Дефолт — пусто: старые консьюмеры
    /// (живой пробник, memory-путь) поведение не меняют.
    async fn pending_issue_comments(
        &self,
        _limit: usize,
    ) -> UsecaseResult<Vec<IssueCommentDigest>> {
        Ok(Vec::new())
    }
}

/// Метка дример-обработки сессии (#1306, инвариант 1:1 — ADR-005):
/// watermark вместо вечного маркера — revival (активность выше позиции)
/// снова делает сессию кандидатом.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DreamerMark {
    /// Прогон дримера покрывал активность сессии до этой метки (ms последнего
    /// события журнала на момент прогона; `time.updated` карточки не входит, #2961).
    UpTo(u64),
    /// Не источник опыта (боты): никогда не дримить.
    Forever,
}

/// Обратный резолв мастер-роли сессии (#2605): сначала привязка
/// проекта строки, иначе единственная роль по всем проектам;
/// две роли на одну сессию — неоднозначность, не угадайка.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MasterRoleLookup {
    Found(String),
    Ambiguous,
    NotFound,
}

/// Персистентное состояние тика (wakeup-дедуп, дример-инвариант).
pub trait TickStateStore: Send + Sync {
    /// Seen-курсор wake-пути принадлежит держателю: «строка × слот × сессия».
    /// Вердикт, доставленный автору в окне «пост → перевод», не должен
    /// съедать хвост слота следующей стадии. Метод обязателен: дефолтная
    /// делегация в row-wide курсор молча вернула бы сломанную семантику.
    fn last_comment_id_for(
        &self,
        board: &str,
        number: u64,
        slot: Slot,
        session: &str,
    ) -> Option<String>;
    fn set_last_comment_id_for(
        &self,
        board: &str,
        number: u64,
        slot: Slot,
        session: &str,
        id: &str,
    );
    /// Метка входа строки в статус (ms), зафиксированная тиком при смене
    /// статуса. Мягкий пинг требует хода держателя в этом раунде: активность
    /// старше входа означает, что держателю ещё ничего не доставлялось.
    /// Дефолт — нет метки: легаси и заглушки живут прежней семантикой.
    fn mark_status_entry(&self, _board: &str, _number: u64, _at_ms: u64) {}
    fn status_entry_ms(&self, _board: &str, _number: u64) -> Option<u64> {
        None
    }
    /// Последний статус строки, виденный тиком: переход стадии = новый
    /// раунд для свежеглазых слотов (ревью/тест — канон сессий).
    fn last_seen_status(&self, board: &str, number: u64) -> Option<Status>;
    fn set_last_seen_status(&self, board: &str, number: u64, status: Status);
    /// Метка дример-обработки: None — сессия ещё не дримлена.
    fn dreamer_mark(&self, session: &str) -> Option<DreamerMark>;
    fn mark_dreamer(&self, session: &str, mark: DreamerMark);
    /// Связка «исходная → её дример-сессия» (инвариант 1:1 — ADR-005).
    fn dreamer_session(&self, source: &str) -> Option<String>;
    fn link_dreamer_session(&self, source: &str, dreamer: &str);
    /// Финал шага 10 посессионного рана (uwuwu#2826): (проверено, повторов
    /// без финала). Дефолт — проверено: заглушки и легаси без контура
    /// проверки живут прежней семантикой.
    fn dreamer_final(&self, _source: &str) -> (bool, u32) {
        (true, 0)
    }
    fn set_dreamer_final(&self, _source: &str, _checked: bool, _retries: u32) {}
    /// Гигиена: метки и линки сессий, которых нет в живом union-скане,
    /// сносятся по удержанию 30 суток (рост state ограничен, #1306, #2320):
    /// свежая мёртвая метка удерживается, Forever вне скана сносится сразу.
    fn prune_dreamer(&self, live: &std::collections::HashSet<String>, now_ms: u64);
    /// Seed посессионного пути выполнен: существующие сессии помечены
    /// без спавна (иначе деплой штормит ретро-бэклог, #2302/#2320).
    /// Дефолт false — фейки без контура дримера живут прежней семантикой.
    fn dreamer_sessions_seeded(&self) -> bool {
        false
    }
    fn mark_dreamer_sessions_seeded(&self) {}
    /// Анти-шторм: ms последнего спавна слота строки (cooldown).
    fn last_spawn_ms(&self, board: &str, number: u64, slot: Slot) -> Option<u64>;
    fn mark_spawn(&self, board: &str, number: u64, slot: Slot, at_ms: u64);
    /// Сталл-детект строки: (статус раунда, ms последнего пинга, счётчик).
    /// Смена статуса строки = новый раунд (счётчик с нуля).
    fn stall_ping(&self, board: &str, number: u64) -> Option<(uwuwu_domain::Status, u64, u32)>;
    fn mark_stall_ping(&self, board: &str, number: u64, status: uwuwu_domain::Status, at_ms: u64);
    /// Сброс раунда сталла на носителе: каунтер, переживший рестарт
    /// процесса, объявляется недействительным — следующий пинг начинает
    /// счёт с единицы (инцидент 18.11 #1281: локального сброса мало,
    /// mark_stall_ping инкрементит stale-каунтер).
    fn clear_stall(&self, board: &str, number: u64);
    /// Последняя подавляющая проба живого джоба строки (uwuwu#3009 срез 3):
    /// (сессия записи, ms тика пробы). Дефолт None — носители без памяти
    /// живут прежней механикой.
    fn live_job_seen(&self, _board: &str, _number: u64) -> Option<(String, u64)> {
        None
    }
    fn mark_live_job_seen(&self, _board: &str, _number: u64, _session: &str, _at_ms: u64) {}
    /// Потерянные доставки строки (#1288): (статус раунда, счётчик подряд).
    /// Смена статуса строки = новый раунд; успех доставки сбрасывает.
    fn lost_session(&self, board: &str, number: u64) -> Option<(Status, u32)>;
    fn mark_lost_session(&self, board: &str, number: u64, status: Status);
    fn clear_lost_session(&self, board: &str, number: u64);
    /// Объяснение классовой пары (#1933): владельцу уже отправлен
    /// комментарий-причина пары `Direct`+`FactTrack` — на этом эпизоде
    /// второй не пишется. Маркер снимается на любом тике, где строка вне
    /// активной стадии (в том числе после парковки): возврат строки с той
    /// же парой — новый эпизод и новое объяснение. Ключ — строка доски.
    fn class_conflict_explained(&self, board: &str, number: u64) -> bool;
    fn set_class_conflict_explained(&self, board: &str, number: u64, explained: bool);
    /// Маркер эпизода отказа автомерж-пробы (#2382): Some(ключ) — эпизод
    /// открыт и уже опубликован в задачу; Some("") — эпизод закрыт
    /// успешной пробой; None — маркера нет (легаси). Дефолт без носителя:
    /// легаси-ветка дедупа по ленте.
    fn automerge_probe_episode(&self, _board: &str, _number: u64) -> Option<String> {
        None
    }
    fn set_automerge_probe_episode(&self, _board: &str, _number: u64, _value: Option<String>) {}
    /// Маркер watcher красного master (uwuwu#2492): дефолт None —
    /// фейки без контура watcher живут прежней семантикой.
    fn master_ci_mark(&self, _board: &str, _repo: &str) -> Option<MasterCiMark> {
        None
    }
    fn set_master_ci_mark(&self, _board: &str, _repo: &str, _mark: Option<MasterCiMark>) {}
    /// Гейт повторного тестирования (#2526): HEAD ветки на момент fail
    /// тестера и число удержаний входа в Testing на том же HEAD.
    /// `Option<(head, holds)>`: None — fail-состояния нет (первый цикл
    /// или очищено pass-выходом/парковкой). Дефолт None/пусто — фейки
    /// без контура гейта живут прежней семантикой (fail-open).
    fn tester_fail_state(&self, _board: &str, _number: u64) -> Option<(String, u32)> {
        None
    }
    fn set_tester_fail_state(&self, _board: &str, _number: u64, _value: Option<(String, u32)>) {}
    /// Сброс кулдауна спавна слота: ячейка снята переходом — новый спавн
    /// раунда не ждёт кулдаун прошлого.
    fn clear_spawn_ms(&self, board: &str, number: u64, slot: Slot);
    /// Pending раунд-промпт мастер-сессии ревьювера (#1626): строка вошла
    /// в ревью-стадию с живой сессией — новый цикл доставляется в неё же
    /// (компакт + раунд-промпт) wakeup-путём; маркер переживает тик,
    /// пока пик/CUP/ход сессии держат доставку. Чистится доставкой
    /// (wakeup) и спавном свежей сессии (spawn_stage — промпт унесён).
    fn round_reentry_pending(&self, board: &str, number: u64) -> bool;
    fn set_round_reentry_pending(&self, board: &str, number: u64);
    fn clear_round_reentry_pending(&self, board: &str, number: u64);
    /// Компакция дева на границе Plan review → In Progress: presence записи
    /// = открытая доставка; (attempts, admitted) — отказы шагов и факт
    /// адмиссии до промпта. В отличие от общего маркера, снимается на любом
    /// другом статусном переходе и не переживает чужую стадию.
    fn dev_boundary(&self, board: &str, number: u64) -> Option<(u32, bool)>;
    fn set_dev_boundary(&self, board: &str, number: u64, value: Option<(u32, bool)>);
    /// Возврат дева из паузы Needs attention → In Progress (#2271 срез D):
    /// presence записи = открытая доставка промпта реализации без
    /// компакции; значение — счётчик отказов шагов (предел — как у границы).
    fn dev_resume(&self, board: &str, number: u64) -> Option<u32>;
    fn set_dev_resume(&self, board: &str, number: u64, value: Option<u32>);
    /// Attention-механика: счётчик повторных спавнов слота
    /// (статус на момент прошлого спавна, число повторов).
    fn spawn_loop(&self, board: &str, number: u64, slot: Slot) -> Option<(Status, u32)>;
    fn set_spawn_loop(&self, board: &str, number: u64, slot: Slot, status: Status, repeats: u32);
    /// Гашение преемпшеном (#1412): счётчик слота жертвы сбрасывается —
    /// возобновление после отобранного слота не «спавн без прогресса».
    fn clear_spawn_loop(&self, board: &str, number: u64, slot: Slot);
    /// Attention-механика: строка наблюдается в статусе, отличном от
    /// сохранённого у счётчиков её слотов — прошлые попытки спавна
    /// устарели (строка ушла в другую стадию и вернулась), сброс.
    /// Инцидент #1046 (15.11): счётчик (In Progress, 2) пережил путь
    /// IP→Design→Ревью плана→IP и эскалировал первый же спавн.
    fn reset_stale_spawn_loops(&self, board: &str, number: u64, current: Status);
    /// Цикл-гвард ревью-контура (#1311): счёт подряд request_changes
    /// (переходы ReviewResult→InProgress / ReviewPlan→Design) без
    /// approve. Персистентный, смены статуса внутри цикла не сбрасывают —
    /// в отличие от spawn_loop (слепота attention-гварда к циклу ревью).
    fn review_rounds(&self, board: &str, number: u64) -> u32;
    fn set_review_rounds(&self, board: &str, number: u64, rounds: u32);
    /// Отложенный вердикт последней статусной записи строки (#1837):
    /// write-path пишет его при успешной записи статуса и стирает на
    /// статусной записи без вердикта; тик потребляет и стирает на
    /// наблюдённом переходе. None — вердикта нет.
    fn review_verdict(&self, board: &str, number: u64) -> Option<ReviewVerdict>;
    /// None стирает отложенный вердикт.
    fn set_review_verdict(&self, board: &str, number: u64, verdict: Option<ReviewVerdict>);
    /// Реестр серверных постов (self-эхо-фильтр #1204): коммент опубликован
    /// агентом через MCP task_comment (не юзером и не фабрикой).
    /// #2789: метка посессионна — `Some(identity)` срезает только
    /// читателя с той же идентичностью; глобальная метка (identity
    /// None при записи) срезает любого читателя, как прежде.
    /// Читатель без идентичности (None) срезается лишь глобальными
    /// метками.
    fn own_comment(&self, id: &str, reader: Option<&str>) -> bool;
    fn mark_own_comment(&self, id: &str, posted_ms: u64, identity: Option<&str>);
    /// Вопросы агентов роли задачи (#2007): записи строки.
    /// Дефолты — in-memory заглушки тестов без контура вопросов; боевой
    /// store (StateStore) несёт записи в state.json.
    fn questions(
        &self,
        _board: &str,
        _number: u64,
    ) -> Vec<crate::tasks::questions::QuestionRecord> {
        Vec::new()
    }
    /// Записи всех строк, у которых есть незавершённая нога (вход прохода
    /// тика): открытый вопрос, неопубликованный исход или недоставленная
    /// обратная нога.
    fn open_questions(&self) -> Vec<(String, u64, crate::tasks::questions::QuestionRecord)> {
        Vec::new()
    }
    fn append_question(
        &self,
        _board: &str,
        _number: u64,
        _record: crate::tasks::questions::QuestionRecord,
    ) {
    }
    fn update_question(
        &self,
        _board: &str,
        _number: u64,
        _record: crate::tasks::questions::QuestionRecord,
    ) {
    }
    /// Правка записи под блокировкой store: чтение-изменение-запись
    /// одной операцией (#2007). Доставка идёт через await (пробы, промпт),
    /// и слепая перезапись клона перетёрла бы ответ, пришедший в окне.
    /// Возвращает итоговую запись; None — записи нет.
    /// Правка под блокировкой: замыкание возвращает отказ перехода, и
    /// тогда запись не трогается. Ok(None) — записи нет, Err — переход
    /// отвергнут (#2007).
    fn mutate_question(
        &self,
        board: &str,
        number: u64,
        qid: &str,
        f: QuestionMutator,
    ) -> Result<Option<crate::tasks::questions::QuestionRecord>, uwuwu_domain::TransitionError>
    {
        let mut records = self.questions(board, number);
        let Some(record) = records.iter_mut().find(|r| r.qid == qid) else {
            return Ok(None);
        };
        f(record)?;
        let updated = record.clone();
        self.update_question(board, number, updated.clone());
        Ok(Some(updated))
    }
    /// Возврат слота капа (неудачный пост): счёт пары уменьшается под
    /// блокировкой — параллельный вопрос не перетирается (#2007).
    fn release_question_cap(&self, board: &str, number: u64, role: &str, round: &str) {
        let used = self
            .question_cap(board, number, role)
            .filter(|(stored, _)| stored == round)
            .map(|(_, count)| count)
            .unwrap_or(0);
        self.set_question_cap(board, number, role, round, used.saturating_sub(1));
    }
    /// Атомарный вход капа пары (строка × роль): проверка и подъём счёта
    /// одной операцией. Some(остаток после вопроса) — принято, None —
    /// кап раунда исчерпан (#2007, Low-4).
    fn take_question_cap(
        &self,
        board: &str,
        number: u64,
        role: &str,
        round: &str,
        cap: u32,
    ) -> Option<u32> {
        let used = self
            .question_cap(board, number, role)
            .filter(|(stored, _)| stored == round)
            .map(|(_, count)| count)
            .unwrap_or(0);
        if used >= cap {
            return None;
        }
        self.set_question_cap(board, number, role, round, used + 1);
        Some(cap - used - 1)
    }
    /// Счётчик капа пары (строка × роль): (статус раунда, вопросов).
    fn question_cap(&self, _board: &str, _number: u64, _role: &str) -> Option<(String, u32)> {
        None
    }
    fn set_question_cap(
        &self,
        _board: &str,
        _number: u64,
        _role: &str,
        _status: &str,
        _count: u32,
    ) {
    }
    /// Следующий номер вопроса строки (`q-<n>`): счётчик живёт дольше
    /// записей и снимается только с уходом строки с досок.
    fn next_qid(&self, _board: &str, _number: u64) -> u64 {
        1
    }
    /// Коммент адресован роли (вопрос/ответ #2007): держателя стадии он
    /// не будит — читается карточкой.
    fn addressed_comment(&self, _board: &str, _number: u64, _id: &str) -> bool {
        false
    }
    fn mark_addressed_comment(&self, _board: &str, _number: u64, _id: &str) {}
    /// У спрашивающего есть незакрытая нога вопроса (по любой строке):
    /// пинг его строк подавлен, пока не доставлен ответ/исход. Ключ —
    /// сессия, не строка: сценарий инцидента — вопрос роли ЧУЖОЙ строки,
    /// и ожидание ответа не должно считаться тишиной его собственной строки.
    /// Широту ограничивает TTL и потолок вопросов (#2007, US-1, NFT-2).
    fn asker_awaits(&self, _session: &str) -> bool {
        false
    }
    /// Гигиена контура вопросов: записи закрытых вопросов старше TTL,
    /// счётчики/индекс — по уходу строки с досок (live = «board:number»).
    fn prune_questions(&self, _live: &std::collections::HashSet<String>) {}
    /// Мастер-привязка роли проекта (#1634, форма роль x проект общая
    /// с #1607): (session, model_raw provider/id[#variant], checkout).
    fn master_binding(&self, role: &str, project: &str) -> Option<(String, String, String)>;
    /// Роль волны этой сессии обратным поиском по мастер-привязкам
    /// (#2605): проект строки в приоритете, единственная роль по
    /// всем проектам — иначе. Дефолт — не найдена (двойки без волн).
    fn master_role_of_session(&self, _session: &str, _project: Option<&str>) -> MasterRoleLookup {
        MasterRoleLookup::NotFound
    }
    /// Эта сессия — дример-сессия по отдельной привязке источника
    /// (#2605, Low-3 ревью плана): `dreamer_links` источник→дример.
    fn is_dreamer_session(&self, _session: &str) -> bool {
        false
    }
    fn set_master_binding(
        &self,
        role: &str,
        project: &str,
        session: &str,
        model_raw: &str,
        checkout: &str,
    );
    /// Метка последней адмиссии компакта мастер-привязки (коулдаун
    /// переживает рестарт; 0 - не было).
    fn master_compact_ms(&self, role: &str, project: &str) -> u64;
    fn set_master_compact_ms(&self, role: &str, project: &str, ms: u64);
    /// Снять мастер-привязку роли проекта (uwuwu#3258: сессия пары умерла).
    /// Дефолт — no-op (двойки без пар).
    fn clear_master_binding(&self, _role: &str, _project: &str) {}
    /// Открытый батч мастер-пары проекта (uwuwu#3258). Дефолт — нет.
    fn fast_pair_batch(&self, _project: &str) -> Option<crate::ports_fast_pair::FastBatch> {
        None
    }
    fn set_fast_pair_batch(
        &self,
        _project: &str,
        _batch: Option<crate::ports_fast_pair::FastBatch>,
    ) {
    }
    /// Гигиена привязок (Low-1 ревью #1634): снести записи роли, чьи
    /// проекты ушли из конфига. Возвращает true, если что-то снесено.
    fn prune_master_role(
        &self,
        role: &str,
        live_projects: &std::collections::HashSet<String>,
    ) -> bool;
    fn save(&self) -> UsecaseResult<()>;
}

/// Метка задачного рана дримера (#1956, заказ владельца 10.12.2026):
/// один Done-цикл строки = один ран. `pos` — позиция закрытия, покрытая
/// раном (closed_at цикла; носитель дату не сообщил — время метки);
/// повторное закрытие с большей позицией (переоткрыли и закрыли снова) —
/// новый ран. `dreamer` — носитель рана: инвариант 1:1 (ADR-005) даёт
/// wakeup вместо второго спавна на том же цикле.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskDream {
    pub pos: u64,
    pub dreamer: Option<String>,
    /// Ран запущен (промпт доставлен), но финал шага 10 носителя ещё не
    /// сверен (uwuwu#2826). Легаси-метки без поля — false: ретро-проверки
    /// старых прогонов нет, pending ставит только новый ран.
    pub final_pending: bool,
    /// Повторные wakeup из-за отсутствия финала шага 10 (кап — в дример-юните).
    pub no_final_retries: u32,
}

/// Персистентное состояние задачного рана дримера (#1956): метки Done-
/// циклов по строкам досок и seed-миграция первого запуска.
///
/// Seed обязателен: без него первый тик новой версии увидел бы все уже
/// закрытые строки доски разом и устроил шторм ретро-ранов (каждая
/// метка — дорогой дример-ход по пакету сессий). Seed помечает такие
/// строки пройденными без спавна; ставится только при полном зрении
/// всех досок.
pub trait TaskDreamerStore: Send + Sync {
    /// Seed-миграция выполнена (старые Done-строки помечены без рана).
    fn seeded(&self) -> bool;
    fn mark_seeded(&self);
    /// Метка рана строки «{board}#{number}»: None — строка ещё не дримилась.
    fn task_dream(&self, row: &str) -> Option<TaskDream>;
    /// Продвинуть позицию метки (факт доставленного рана). Существующий
    /// линк носителя сохраняется; смена позиции открывает новый цикл:
    /// `final_pending` взводится, счётчик повторов без финала сбрасывается
    /// (uwuwu#2826).
    fn mark_task_dream(&self, row: &str, pos: u64);
    /// Финал рана сверен (или недоступен fail-open): pending снят (#2826).
    fn resolve_task_final(&self, row: &str);
    /// Финала нет: счётчик повторов +1, возвращает новое значение;
    /// pending остаётся до следующего вердикта (#2826).
    fn bump_task_no_final_retry(&self, row: &str) -> u32;
    /// Связать строку с носителем рана (пишется ДО промпта: окно
    /// «create ok / prompt упал» не плодит сирот на следующем тике).
    fn link_task_dreamer(&self, row: &str, dreamer: &str);
    /// Гигиена: метки строк вне живого списка досок старше горизонта
    /// сносятся (рост state ограничен живыми строками и окном).
    fn prune_task_dreams(&self, live_rows: &std::collections::HashSet<String>, now_ms: u64);
}
