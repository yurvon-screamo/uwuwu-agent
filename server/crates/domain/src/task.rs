//! Агрегат Task: строка доски + сессии стадий + переходы статусов.
//! Чистый домен: ноль зависимостей. Инварианты канона — здесь и в тестах.

use crate::task_type::TaskType;

/// Статусы канона досок uwuwu. Analys/Review Analys — стадия аналитики
/// (входящий поток, замена триажа #1135). Empty — строка без статуса
/// (легаси-черновик владельца: конвейер не трогает).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Draft,
    Analys,
    ReviewAnalys,
    Todo,
    Design,
    ReviewPlan,
    InProgress,
    ReviewResult,
    Testing,
    /// Ревью тестового кода (#1413): после pass тестировщика с
    /// тестовыми коммитами — независимый взгляд на тест-дельту,
    /// которую код-ревью не видело (компромисс ADR-066).
    ReviewTesting,
    UserReview,
    Done,
    NeedsAttention,
    Wait,
    Deleted,
    Empty,
}

impl Status {
    /// Слот стадии по статусу: общий резолв для задачи и для других
    /// носителей (например, статуса на момент вопроса спрашивающего).
    pub fn stage_slot(self) -> Option<Slot> {
        match self {
            Self::Design => Some(Slot::Design),
            Self::ReviewPlan => Some(Slot::PlanReview),
            Self::InProgress => Some(Slot::Dev),
            Self::ReviewResult => Some(Slot::ResultReview),
            Self::Testing => Some(Slot::Test),
            Self::ReviewTesting => Some(Slot::TestReview),
            _ => None,
        }
    }

    /// LLM-тратящий статус: занимает слот CUP.
    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Design
                | Self::ReviewPlan
                | Self::InProgress
                | Self::ReviewResult
                | Self::Testing
                | Self::ReviewTesting
        )
    }

    /// Терминальные: конвейер больше не трогает (Deleted — мягкое удаление).
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Done | Self::Deleted)
    }

    /// Канон переходов (AGENTS.md «статусы кто ставит» + пайп конвейера):
    /// рёбра пайплайна + Needs attention из любой рабочей стадии; Done —
    /// только через close владельца (не task_edit); Done/Deleted/Empty —
    /// без исходящих рёбер (реопен/легаси — владелец в UI, мимо MCP).
    /// Fast-track (#1135, развилка 6): Analys/Todo → In Progress —
    /// владелец тащит простые задачи сразу в работу. Драфт (#1922) входит
    /// в пайплайн только со словом владельца — см. can_transition_with_answer.
    pub fn can_transition(from: Self, to: Self) -> bool {
        use Status as S;
        if from == to {
            return true; // идемпотентная переустановка
        }
        // Возврат в Wait открыт из рабочих/финальных статусов: крон-мастер
        // после правок тела обязан вернуться в Wait (файр-гейт пускает только
        // из него; унификация кронов с задачами забыла это ребро — мастер
        // #384 застрял в In Progress, расписание умерло). Из Draft Wait не
        // ставится: черновики в Wait проводит триаж.
        let to_wait = matches!(to, S::Wait)
            && matches!(
                from,
                S::Todo
                    | S::Design
                    | S::ReviewPlan
                    | S::InProgress
                    | S::ReviewResult
                    | S::Testing
                    | S::ReviewTesting
                    | S::UserReview
                    | S::NeedsAttention
            );
        if to_wait {
            return true;
        }
        matches!(
            (from, to),
            (S::Draft, S::Deleted)
                | (
                    S::Analys,
                    S::ReviewAnalys | S::InProgress | S::NeedsAttention | S::Deleted
                )
                | (S::ReviewAnalys, S::Todo | S::Analys | S::NeedsAttention)
                | (S::Todo, S::Design | S::InProgress | S::Analys | S::Deleted)
                | (S::Wait, S::Todo | S::Design | S::InProgress | S::Analys)
                | (S::Design, S::ReviewPlan | S::InProgress | S::NeedsAttention)
                | (S::ReviewPlan, S::Design | S::InProgress | S::NeedsAttention)
                | (
                    S::InProgress,
                    S::ReviewPlan | S::ReviewResult | S::Testing | S::NeedsAttention
                )
                | (
                    S::ReviewResult,
                    S::InProgress | S::Testing | S::NeedsAttention
                )
                | (
                    S::Testing,
                    S::UserReview | S::ReviewTesting | S::InProgress | S::NeedsAttention
                )
                | (
                    // Ревью тестирования (#1413): вердикт тест-ревьювера —
                    // чисто в Review, находки назад тестировщику (пара
                    // счёта капа #1311), вопрос владельцу. Прод-код в
                    // In Progress не возвращается — fail-цикл тестировщика.
                    S::ReviewTesting,
                    S::UserReview | S::Testing | S::NeedsAttention
                )
                | (S::UserReview, S::InProgress | S::NeedsAttention)
                | (S::NeedsAttention, S::InProgress | S::Analys)
        )
    }

    /// Канон + direct-класс (#1357) + глубина пайпа (#2163, было
    /// fact_track #1631): In Progress → Review открыто строке с флагом
    /// direct (прямое поручение владельца — «сразу в ревью»);
    /// ReviewResult → Review — строке с укороченной глубиной
    /// (`lite`/`fast`: дизайн при lite остаётся, тест-контур минуется,
    /// код-ревью обязательно); тест-контур (In Progress → Testing,
    /// ReviewResult → Testing) укороченной глубине закрыт — тестер по
    /// ней не спавнится. Базовый `can_transition` и его пин-тесты не
    /// тронуты.
    pub fn can_transition_with(from: Self, to: Self, direct: bool, depth: Depth) -> bool {
        use Status as S;
        // Дизайн-стадий у direct/fast в маршруте нет (#2373): вход в
        // Design/ReviewPlan им запрещён каноном, а не только UI.
        // Идемпотентная переустановка (from == to) не блокируется.
        if from != to && (direct || depth == Depth::Fast) && matches!(to, S::Design | S::ReviewPlan)
        {
            return false;
        }
        if depth.is_short()
            && matches!(
                (from, to),
                (S::InProgress, S::Testing) | (S::ReviewResult, S::Testing)
            )
        {
            return false;
        }
        let direct_review = direct && from == S::InProgress && to == S::UserReview;
        let short_review = depth.is_short() && from == S::ReviewResult && to == S::UserReview;
        direct_review || short_review || Self::can_transition(from, to)
    }

    /// Стадии, из которых агент уходил в Needs attention с вопросом.
    /// Возврат по ответу владельца открыт только в них (#1619).
    pub fn can_resume_after_answer(to: Self) -> bool {
        use Status as S;
        matches!(
            to,
            S::Analys
                | S::ReviewAnalys
                | S::Design
                | S::ReviewPlan
                | S::InProgress
                | S::ReviewResult
                | S::Testing
                | S::ReviewTesting
                | S::UserReview
        )
    }

    /// Канон + факт ответа владельца (#1619): возврат из Needs attention
    /// в стадию-источник открыт только при непустом ответе. Базовый
    /// канон не расширяется — существующие пины остаются в силе.
    pub fn can_transition_with_answer(
        from: Self,
        to: Self,
        direct: bool,
        depth: Depth,
        owner_answer: Option<&str>,
    ) -> bool {
        let answered = owner_answer.is_some_and(|text| !text.trim().is_empty());
        // #1922: драфт агента лежит вне пайплайна; слово владельца —
        // единственный вход в Analys/Todo/ fast-track. Self-attested:
        // актеры MCP неразличимы, ответ — дословная цитата слова владельца.
        let draft_promotion = from == Self::Draft
            && answered
            && matches!(to, Self::Analys | Self::Todo | Self::InProgress);
        Self::can_transition_with(from, to, direct, depth)
            || draft_promotion
            || (from == Self::NeedsAttention && answered && Self::can_resume_after_answer(to))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Priority {
    High,
    Medium,
    Low,
    /// Не задан — ниже low в очереди CUP.
    #[default]
    Empty,
}

impl Priority {
    /// Порядок очереди: меньше — раньше.
    pub fn rank(self) -> u8 {
        match self {
            Self::High => 0,
            Self::Medium => 1,
            Self::Low => 2,
            Self::Empty => 3,
        }
    }
}

/// Сложность задачи (#1689): отдельная ось выбора модели. Не влияет на
/// очередь (CUP, peak) и не смешивается с приоритетом.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Complexity {
    High,
    #[default]
    Regular,
    Low,
}

/// Глубина пайпа строки (#2163): упорядоченное значение вместо булева
/// fact_track. `Full` — текущий пайп (Design, разработка, тестирование);
/// `Lite` — без тестирования (Design и разработка остаются); `Fast` —
/// только разработка (In Progress → Result review → Review), маршрут
/// без Design. Механически `Lite` и `Fast` одинаковы: закрывают
/// тест-контур и открывают выход из ревью результата в Review; разница —
/// маршрут (у `Fast` Design нет). Дефолт `Full` — пустая ячейка носителя
/// читается как Полный.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Depth {
    #[default]
    Full,
    Lite,
    Fast,
}

impl Depth {
    /// Укороченная глубина: тест-контур закрыт (Lite и Fast).
    pub fn is_short(self) -> bool {
        !matches!(self, Self::Full)
    }

    /// Легаси-мост чтения: булев флаг fact_track → глубина. on = Fast
    /// (единственное укороченное значение старого носителя), off = Full.
    pub fn from_fact_track(on: bool) -> Self {
        if on {
            Self::Fast
        } else {
            Self::Full
        }
    }
}

impl Complexity {
    /// Дельта уровня модели: высокая +1, низкая -1, общая без сдвига.
    /// Не путать с `ModelAlias::shift(delta)`, который возвращает алиас.
    pub fn tier_delta(self) -> i8 {
        match self {
            Self::High => 1,
            Self::Regular => 0,
            Self::Low => -1,
        }
    }
}

/// Слот сессии стадии (ячейки «Сессия dev/ревью/тест»).
///
/// Инвариант: новый вариант обязан попасть в `Slot::ALL`, затем в
/// канонические владельцы полей и пины `server/github/fields.rs`.
/// Компилятор укажет только на `emoji()` и разворот полей, не на список.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Slot {
    Design,
    Dev,
    PlanReview,
    ResultReview,
    Test,
    TestReview,
}

impl Slot {
    /// Все варианты — вход пина полноты разворота полей носителя.
    /// Носит только знания домена: имён полей здесь нет.
    pub const ALL: [Slot; 6] = [
        Slot::Design,
        Slot::Dev,
        Slot::PlanReview,
        Slot::ResultReview,
        Slot::Test,
        Slot::TestReview,
    ];

    /// Ревью-слоты — носители мастер-сессий ревьюверов (#1626, владелец
    /// 25.11.2026: «1 задача = 1 сессия на каждый этап ревью и между
    /// циклами мы их не меняем»): живая сессия ведёт все циклы задачи
    /// в пределах своей стадии. Три контура: план/код/тест-ревью —
    /// разные сессии (изоляция этапов дословно из постановки).
    pub fn is_review(self) -> bool {
        matches!(
            self,
            Self::PlanReview | Self::ResultReview | Self::TestReview
        )
    }

    /// Эмодзи-маркер стадии в тайтле спавн-сессии (задача #1212).
    /// Design/Dev == 🔨 осознанно: оба слота — дефолтная сессия
    /// исполнителя; равенство с Agent::Developer.emoji() связано тестом.
    pub fn emoji(self) -> &'static str {
        match self {
            Self::Design | Self::Dev => "🔨",
            Self::PlanReview => "🔍",
            Self::ResultReview => "🔬",
            Self::Test => "🧪",
            Self::TestReview => "🧫",
        }
    }
}

/// Нативные поля issue, типизированные и инкапсулированные:
/// домен владеет мутациями, инфра маппит имена → конструкторы.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskFields {
    /// Назначения сессий по слотам: отсутствие слота = назначения нет
    /// (явная пустота коллекции, не Option-поле).
    assignments: std::collections::BTreeMap<Slot, SessionRef>,
    /// Жизненный цикл VCS-артефактов: явные состояния вместо Option-полей.
    vcs: Vcs,
    /// Приоритет с носителя: гейт пика пропускает High в окно GLM
    /// (канон «high продолжают работать»; инцидент #1170 — приоритет
    /// не мапился вовсе, пик морозил даже high).
    priority: Priority,
    /// Сложность с носителя (#1689): сдвигает уровень модели этапа.
    /// Regular — валидное явное значение и дефолт для старых строк.
    complexity: Complexity,
    /// Флаг direct (#1357): прямое поручение владельца. Единственный
    /// прод-продюсер — загрузчик носителя (REST issue_field_values,
    /// честен на любой доске); Pv2-скан ненадёжен — колонка Direct не
    /// прилинкована ни к одной доске (#1616).
    direct: bool,
    /// Глубина пайпа строки (#2163): вместо булева флага fact_track.
    /// Едет тем же путём, что direct (#1933): REST-носитель каноничен,
    /// Pv2-скан — проекция того же issue-поля. Конвейер читает глубину
    /// классовой пары строки.
    depth: Depth,
    /// Стадия-источник при уходе в Needs attention (#2373): возврат по
    /// ответу владельца обязан вести ровно сюда. None — не в NA или
    /// легаси-строка до трекинга.
    prev_status: Option<Status>,
}

/// VCS-состояние задачи: без ветки → ветка → PR. Кодовый инвариант:
/// PullRequest не бывает без ветки (мутаторы требуют Branch-ячейку).
/// Безветочная PR-ячейка — Artifact: URL-артефакт по канону ADR-021
/// (вики/issue/чужой-вендор PR) — рендерится в fm без Branch (#1155).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Vcs {
    Local,
    Branch(BranchName),
    PullRequest {
        branch: BranchName,
        url: PrUrl,
    },
    /// PR-ячейка несёт URL без ветки кода (docs-only артефакт, чужой
    /// вендор) — fm рендерит pr, branch остаётся пустым.
    Artifact {
        url: PrUrl,
    },
}

impl Default for TaskFields {
    fn default() -> Self {
        Self {
            assignments: std::collections::BTreeMap::new(),
            vcs: Vcs::Local,
            priority: Priority::Empty,
            complexity: Complexity::Regular,
            direct: false,
            depth: Depth::Full,
            prev_status: None,
        }
    }
}

impl TaskFields {
    /// Полная сборка (загрузчик носителя).
    pub fn new(
        assignments: std::collections::BTreeMap<Slot, SessionRef>,
        vcs: Vcs,
        priority: Priority,
        direct: bool,
    ) -> Self {
        Self {
            assignments,
            vcs,
            priority,
            complexity: Complexity::Regular,
            direct,
            depth: Depth::Full,
            prev_status: None,
        }
    }

    /// Приоритет с носителя (гейт пика читает его).
    pub fn priority(&self) -> Priority {
        self.priority
    }

    /// Запись приоритета с носителя (как `set_complexity`: сигнатура `new`
    /// не растёт, редкое поле ставится отдельно; фейк обогащения #2225).
    pub fn set_priority(&mut self, priority: Priority) {
        self.priority = priority;
    }

    /// Сложность с носителя (сдвиг уровня модели, #1689).
    pub fn complexity(&self) -> Complexity {
        self.complexity
    }

    /// Запись сложности с носителя (мутации инкапсулирует сущность).
    pub fn set_complexity(&mut self, complexity: Complexity) {
        self.complexity = complexity;
    }

    /// Флаг direct с носителя (decide/гарды спавна читают его).
    pub fn direct(&self) -> bool {
        self.direct
    }

    /// Запись флага с носителя (мутации инкапсулирует сущность).
    pub fn set_direct(&mut self, direct: bool) {
        self.direct = direct;
    }

    /// Глубина пайпа с носителя (классовая пара строки, #2163).
    pub fn depth(&self) -> Depth {
        self.depth
    }

    /// Запись глубины с носителя (как `set_complexity`: сигнатура
    /// `new` не растёт, редкое поле ставится отдельно).
    pub fn set_depth(&mut self, depth: Depth) {
        self.depth = depth;
    }

    /// Стадия-источник ухода в Needs attention (#2373).
    pub fn prev_status(&self) -> Option<Status> {
        self.prev_status
    }

    /// Запись prev_status с носителя.
    pub fn set_prev_status(&mut self, prev_status: Option<Status>) {
        self.prev_status = prev_status;
    }

    /// Сессия слота (None — слот не назначен: явная пустота карты).
    pub fn session(&self, slot: Slot) -> Option<&SessionRef> {
        self.assignments.get(&slot)
    }

    pub fn vcs(&self) -> &Vcs {
        &self.vcs
    }

    /// Ветка, если есть.
    pub fn branch(&self) -> Option<&BranchName> {
        match &self.vcs {
            Vcs::Local | Vcs::Artifact { .. } => None,
            Vcs::Branch(b) => Some(b),
            Vcs::PullRequest { branch, .. } => Some(branch),
        }
    }

    /// PR, если есть (включая безветочный артефакт — fm рендерит оба вида).
    pub fn pr(&self) -> Option<&PrUrl> {
        match &self.vcs {
            Vcs::PullRequest { url, .. } | Vcs::Artifact { url } => Some(url),
            Vcs::Local | Vcs::Branch(_) => None,
        }
    }

    /// Автомерж-кандидат без статуса (#2352): включённый automerge +
    /// кодовый носитель (ветка/PR) + PR пуст или PR-формы. Одно условие
    /// на обе стороны — пробу демона (`automerge_ready`) и гард финишного
    /// перехода в Review: расхождение «демон пробует»/«гард пускает»
    /// исключено по построению.
    pub fn automerge_candidate(&self, automerge: bool) -> bool {
        automerge
            && matches!(self.vcs, Vcs::Branch(_) | Vcs::PullRequest { .. })
            && self.pr().map(PrUrl::is_pull).unwrap_or(true)
    }

    /// Мутатор: заявка сессии в слот (инфра-маппинг полей и спавны).
    pub fn set_session(&mut self, slot: Slot, session: SessionRef) {
        self.assignments.insert(slot, session);
    }

    /// Снятие сессии слота (раунд свежих глаз: ревью/тест не переживают
    /// смену стадии — канон сессий).
    pub fn clear_session(&mut self, slot: Slot) {
        self.assignments.remove(&slot);
    }

    /// Мутатор: заявка/смена ветки; открытый PR сохраняется (ветка задачи
    /// одна — канон); Artifact вытесняется веткой кода.
    pub fn set_branch(&mut self, name: BranchName) {
        self.vcs = match std::mem::replace(&mut self.vcs, Vcs::Local) {
            Vcs::PullRequest { url, .. } => Vcs::PullRequest { branch: name, url },
            _ => Vcs::Branch(name),
        };
    }

    /// Мутатор: безветочная PR-ячейка — URL-артефакт (канон ADR-021:
    /// «PR-ячейка заполняется всегда, включая docs-only»).
    pub fn set_artifact(&mut self, url: PrUrl) {
        self.vcs = Vcs::Artifact { url };
    }

    /// Мутатор: открытие PR (требуется ветка — канон: PR из ветки задачи).
    pub fn open_pr(&mut self, url: PrUrl) -> Result<(), &'static str> {
        match self.vcs.clone() {
            Vcs::Local | Vcs::Artifact { .. } => {
                Err("a PR without a branch: the Branch cell first")
            }
            Vcs::Branch(branch) => {
                self.vcs = Vcs::PullRequest { branch, url };
                Ok(())
            }
            Vcs::PullRequest { branch, .. } => {
                self.vcs = Vcs::PullRequest { branch, url };
                Ok(())
            }
        }
    }
}

/// Ссылка на сессию опенкода: обязана иметь префикс `ses_`
/// (инвариант исполнителя; мусорные id не становятся заявками).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRef(String);

impl SessionRef {
    /// Валидирующий парсер: `ses_…` или None.
    pub fn parse(id: &str) -> Option<Self> {
        let id = id.trim();
        (id.starts_with("ses_") && id.len() > 4).then(|| Self(id.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Имя ветки задачи: непустое, без пробелов и glob-символов
/// (git-ref-безопасность: `..`, `~`, `^`, `:`, `?`, `*`, `[` запрещены).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchName(String);

impl BranchName {
    pub fn parse(name: &str) -> Option<Self> {
        let name = name.trim();
        let has_bad_char = name.contains("..")
            || name
                .chars()
                .any(|c| matches!(c, ' ' | '~' | '^' | ':' | '?' | '*' | '[' | '\\'));
        let safe =
            !name.is_empty() && !has_bad_char && !name.starts_with('-') && !name.ends_with(".lock");
        safe.then(|| Self(name.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// URL PR: только http(s) (канон PR-ячейки — кликабельная ссылка).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrUrl(String);

impl PrUrl {
    pub fn parse(url: &str) -> Option<Self> {
        let url = url.trim();
        (url.starts_with("https://") || url.starts_with("http://")).then(|| Self(url.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Грубая PR-форма URL: хвост пути `/pull/<n>` или `/pulls/<n>`
    /// (GitHub/GHE и Gitea/Forgejo семейства), хвостовой `/` допустим,
    /// хост не важен. Домен отвечает только «это вообще PR-форма?»; вендор
    /// и строгость (literal github.com, чужие сущности по числовым
    /// сегментам) — адаптер в своём parse_pr_url (#1155). Query/fragment и
    /// нецифровой хвост — false: гейт не пускает то, что строгий слой
    /// отвергнет (#1286).
    pub fn is_pull(&self) -> bool {
        let Some((_, rest)) = self.0.split_once("://") else {
            return false;
        };
        let path = rest.trim_end_matches('/');
        let Some((head, tail)) = path.rsplit_once('/') else {
            return false;
        };
        if !head.ends_with("/pull") && !head.ends_with("/pulls") {
            return false;
        }
        !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit())
    }
}

/// Агрегат: срез строки доски, достаточный конвейеру.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    number: u64,
    title: String,
    status: Status,
    priority: Priority,
    /// Сложность строки (#1689): сдвигает алиас модели этапа, в очередь не входит.
    complexity: Complexity,
    automerge: bool,
    /// Прямое поручение владельца (#1357): строка рождается сразу в
    /// In Progress и финализируется агентом в Review, мимо фабричных
    /// стадий. По образцу automerge: пишется на носитель явно (create),
    /// читается из REST issue_field_values через enrichment тика —
    /// Pv2-колонка факультативна, скан доски без неё несёт false
    /// (дыра дубль-спавна #1616).
    direct: bool,
    /// Глубина пайпа (#2163): Full / Lite / Fast. Пишется на носитель
    /// явно (create или task_edit); в отличие от direct, меняется на
    /// живой строке. Укороченные значения (Lite, Fast) закрывают
    /// тест-контур; Fast ещё и идёт маршрутом без Design.
    depth: Depth,
    /// Тип задачи (нативный issue Type — единственный носитель, #1271):
    /// None — не задан (native-null строки, неизвестное имя, дефолт Task).
    kind: Option<TaskType>,
    /// Дата закрытия issue (unix ms): None — issue открыт либо носитель
    /// дату не сообщает. Клин холодного ящика (#1293) отбирает
    /// терминальные строки по возрасту закрытия.
    closed_at: Option<u64>,
    fields: TaskFields,
}

impl Task {
    pub fn new(number: u64, title: String, status: Status) -> Self {
        Self {
            number,
            title,
            status,
            priority: Priority::Empty,
            complexity: Complexity::Regular,
            automerge: false,
            direct: false,
            depth: Depth::Full,
            kind: None,
            closed_at: None,
            fields: TaskFields::default(),
        }
    }

    /// Переход статуса с каноном рёбер (см. Status::can_transition):
    /// запрещённый ребро — громкая ошибка, мутации нет. direct-строка
    /// (#1357) и глубина пайпа (#2163) несут собственные значения —
    /// гвард через can_transition_with.
    pub fn transition(&mut self, to: Status) -> Result<(), String> {
        if !Status::can_transition_with(self.status, to, self.direct, self.depth) {
            return Err(format!(
                "transition {:?} → {:?} outside the pipeline canon (see Status::can_transition)",
                self.status, to
            ));
        }
        self.status = to;
        Ok(())
    }

    /// Запись известного значения носителя мимо канона: write-through
    /// кэша доски после успешной мутации (#1235). Канон-гард лежит в
    /// usecase edit(); здесь значение только фиксируется — носитель
    /// уже принял его.
    pub fn override_status(&mut self, to: Status) {
        self.status = to;
    }

    pub fn number(&self) -> u64 {
        self.number
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn status(&self) -> Status {
        self.status
    }

    pub fn priority(&self) -> Priority {
        self.priority
    }

    /// Сложность задачи (#1689): ось выбора модели, не очереди.
    pub fn complexity(&self) -> Complexity {
        self.complexity
    }

    pub fn automerge(&self) -> bool {
        self.automerge
    }

    /// Флаг direct (create-only, #1357): строка прямого поручения.
    pub fn direct(&self) -> bool {
        self.direct
    }

    /// Глубина пайпа (#2163, правится task_edit): Full / Lite / Fast.
    pub fn depth(&self) -> Depth {
        self.depth
    }

    /// Стадия-источник ухода в Needs attention из полей носителя (#2373).
    pub fn prev_status(&self) -> Option<Status> {
        self.fields.prev_status
    }

    /// Тип задачи (нативный issue Type, #1271): None — не задан.
    pub fn kind(&self) -> Option<TaskType> {
        self.kind
    }

    /// Запись типа с носителя (parse issue Type) или через edit (#1271).
    pub fn set_kind(&mut self, kind: Option<TaskType>) {
        self.kind = kind;
    }

    pub fn branch(&self) -> Option<&BranchName> {
        self.fields.branch()
    }

    pub fn pr(&self) -> Option<&PrUrl> {
        self.fields.pr()
    }

    /// Управление приоритетом (владелец/триаж).
    pub fn set_priority(&mut self, p: Priority) {
        self.priority = p;
    }

    /// Запись сложности с носителя (снапшот/REST).
    pub fn set_complexity(&mut self, complexity: Complexity) {
        self.complexity = complexity;
    }

    /// Управление автомержем (владелец/триаж).
    pub fn set_automerge(&mut self, on: bool) {
        self.automerge = on;
    }

    /// Запись флага direct с носителя (parse колонки доски).
    pub fn set_direct(&mut self, on: bool) {
        self.direct = on;
    }

    /// Запись глубины с носителя (parse колонки доски/REST, #2163).
    pub fn set_depth(&mut self, depth: Depth) {
        self.depth = depth;
    }

    /// Дата закрытия issue (unix ms): None — открыт либо не сообщена.
    pub fn closed_at(&self) -> Option<u64> {
        self.closed_at
    }

    /// Запись даты закрытия с носителя (парсер снапшота).
    pub fn set_closed_at(&mut self, ms: u64) {
        self.closed_at = Some(ms);
    }

    /// Сброс даты закрытия (#2410): уход из Done чистит closed_at —
    /// инвариант «closed_at заполнено ⇔ статус Done» на носителе.
    pub fn clear_closed_at(&mut self) {
        self.closed_at = None;
    }

    /// Кандидат клина холодного ящика (#1293): строка терминальна
    /// (конвейер закончилась) и issue закрыт строго старше `age_days`
    /// суток. Дата закрытия = доказательство закрытого issue; строка
    /// без даты — пропуск, консервативно.
    pub fn is_sweep_candidate(&self, now_ms: u64, age_days: u32) -> bool {
        self.status.is_terminal() && self.closed_older_than(now_ms, age_days)
    }

    /// Кандидат env-gc (#1431): терминальная строка, чей env подлежит
    /// сносу — issue закрыт строго старше `age_hours` часов. В отличие
    /// от клина холодного ящика (сутки), порог сноса — часовой: решение
    /// владельца 27.11, env не должен висеть сутками после закрытия.
    /// Дата закрытия — доказательство, без даты — консервативный пропуск.
    pub fn is_env_gc_candidate(&self, now_ms: u64, age_hours: u32) -> bool {
        self.status.is_terminal() && self.closed_older_than_hours(now_ms, age_hours)
    }

    /// Issue закрыт строго старше `age_hours` часов; без даты — false.
    fn closed_older_than_hours(&self, now_ms: u64, age_hours: u32) -> bool {
        let Some(closed) = self.closed_at else {
            return false;
        };
        now_ms.saturating_sub(closed) > u64::from(age_hours) * 3_600_000
    }

    /// Issue закрыт строго старше `age_days` суток; без даты — false.
    fn closed_older_than(&self, now_ms: u64, age_days: u32) -> bool {
        let Some(closed) = self.closed_at else {
            return false;
        };
        now_ms.saturating_sub(closed) > u64::from(age_days) * 86_400_000
    }

    /// Заявка сессии (claim): терминальная строка не принимает заявок —
    /// конвейер закончился, спавн поверх Done — ошибка.
    /// Снятие сессии слота самой строкой (тик после clear_session доски —
    /// локальный клон зеркалит носитель).
    pub fn clear_slot_session(&mut self, slot: Slot) {
        self.fields.clear_session(slot);
    }

    pub fn claim(&mut self, slot: Slot, session: SessionRef) -> Result<(), String> {
        if self.status.is_terminal() {
            return Err(format!(
                "claim on a terminal row ({:?}) is forbidden",
                self.status
            ));
        }
        self.fields.set_session(slot, session);
        Ok(())
    }

    /// Сессия слота (None — не заявлена).
    pub fn session_of(&self, slot: Slot) -> Option<&str> {
        self.fields.session(slot).map(|s| s.as_str())
    }

    /// Слот стадии статуса: чья сессия ведёт строку сейчас.
    pub fn stage_slot(&self) -> Option<Slot> {
        self.status.stage_slot()
    }

    /// Стадии без сессии ждут спавна агента.
    pub fn stage_needs_spawn(&self) -> Option<Slot> {
        let slot = self.stage_slot()?;
        self.session_of(slot).is_none().then_some(slot)
    }

    /// Обогащение нативными полями (типизированы; лениво для кандидатов тика).
    pub fn apply_fields(&mut self, fields: TaskFields) {
        // приоритет — поле самой задачи; Empty на носителе = данных нет,
        // существующий приоритет (snapshot-колонка доски) не стирается:
        // перезапись Empty-ом сбрасывала high → пик морозил высокую строку
        if fields.priority != Priority::Empty {
            self.priority = fields.priority;
        }
        // сложность — безусловная перезапись (#1689): Regular — валидное
        // явное значение, совпадающее с дефолтом; мусор/пустое уже
        // схлопнуты на границе носителя. Без этого смена High→Regular
        // не доезжала бы через ленивый REST-путь.
        self.complexity = fields.complexity;
        // direct — безусловная перезапись (#1616): скановое значение
        // ненадёжно (колонка Direct не прилинкована ни к одной доске —
        // всегда false), REST-носитель каноничен; Pv2-колонка, если
        // когда-нибудь прилинкуют, — проекция того же issue-поля
        self.direct = fields.direct;
        // глубина — тем же правилом (#2163, ранее fact_track #1933):
        // пока значение жило только в снапшот-скане, на доске без колонки
        // конвейер слеп, а `task_edit` видел значение. Один канонический
        // путь — REST-обогащение.
        self.depth = fields.depth;
        self.fields = fields;
    }

    /// Автомерж-кандидат (#1232): Review + automerge + кодовый носитель
    /// (ветка/PR). Безветочная ячейка (Local и Artifact — docs-only
    /// артефакт/чужой-вендор URL, #1155) мержить нечего — строка ждёт
    /// владельца в Review, тик её не прощупывает. PR-ячейка с URL не
    /// PR-формы (wiki/issues/blob — docs-only с фабричной веткой, #1286)
    /// — тот же класс «нечего мержить»: гейт требует PR-формы, когда URL
    /// есть; без URL (ветка одна) кандидат остаётся — веточная проба,
    /// авторемонт UC-01 (PR ещё не создан).
    pub fn automerge_ready(&self) -> bool {
        self.status == Status::UserReview && self.fields.automerge_candidate(self.automerge)
    }
}

/// Расщепление компонованного markdown-тела на (постановка, итог) (#2373):
/// секция `## Итог` (до следующего заголовка H2 или конца) становится
/// полем result, остальное — постановкой. Без секции итог равен пустоте,
/// постановка — исходный текст как есть.
pub fn split_body(md: &str) -> (String, String) {
    let lines: Vec<&str> = md.lines().collect();
    let Some(start) = lines.iter().position(|l| l.trim_end() == "## Итог") else {
        return (md.to_string(), String::new());
    };
    let mut end = lines.len();
    for (i, l) in lines.iter().enumerate().skip(start + 1) {
        if l.starts_with("## ") {
            end = i;
            break;
        }
    }
    let result = lines[start + 1..end].join("\n").trim().to_string();
    let mut rest: Vec<&str> = Vec::with_capacity(lines.len());
    rest.extend_from_slice(&lines[..start]);
    rest.extend_from_slice(&lines[end..]);
    let mut statement = rest.join("\n");
    if md.ends_with('\n') && !statement.is_empty() {
        statement.push('\n');
    }
    (statement.trim_start_matches('\n').to_string(), result)
}

/// Компоновка тела из полей (#2373): итог первой секцией (канон), затем
/// постановка. Пустой итог — тело как есть; пустая постановка — только итог.
pub fn compose_body(statement: &str, result: &str) -> String {
    let result = result.trim();
    if result.is_empty() {
        return statement.to_string();
    }
    let rest = statement.trim_start_matches('\n');
    if rest.trim().is_empty() {
        return format!("## Итог\n\n{result}\n");
    }
    format!("## Итог\n\n{result}\n\n{rest}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::Agent;

    fn task(status: Status) -> Task {
        Task::new(7, "t".into(), status)
    }

    /// Маркеры слотов попарно различимы, кроме осознанной пары
    /// Design/Dev (оба 🔨); связка слотов с ролями — ассертом равенства
    /// (критерий различимости #1212).
    #[test]
    fn slot_emojis_distinct_and_linked_to_agents() {
        let emojis: [&str; 6] = [
            Slot::Design.emoji(),
            Slot::Dev.emoji(),
            Slot::PlanReview.emoji(),
            Slot::ResultReview.emoji(),
            Slot::Test.emoji(),
            Slot::TestReview.emoji(),
        ];
        for i in 0..emojis.len() {
            for j in i + 1..emojis.len() {
                if i == 0 && j == 1 {
                    continue; // Design/Dev — осознанное совпадение
                }
                assert_ne!(emojis[i], emojis[j]);
            }
        }
        assert_eq!(emojis[0], emojis[1], "Design == Dev == 🔨");
        assert_eq!(emojis[1], Agent::Developer.emoji());
        assert_eq!(emojis[2], Agent::PlanReviewer.emoji());
        assert_eq!(emojis[3], Agent::CodeQualityReviewer.emoji());
        assert_eq!(emojis[4], Agent::Tester.emoji());
        assert_eq!(emojis[5], Agent::TestReviewer.emoji());
    }

    #[test]
    fn review_testing_stage_is_wired() {
        // #1413: статус → слот → спавн; is_active — CUP/пик
        let t = task(Status::ReviewTesting);
        assert_eq!(t.stage_slot(), Some(Slot::TestReview));
        assert_eq!(t.stage_needs_spawn(), Some(Slot::TestReview));
        assert!(
            Status::ReviewTesting.is_active(),
            "стадия LLM-тратящая — слот CUP и пик-гейт"
        );
        assert!(
            !Status::ReviewTesting.is_terminal(),
            "рабочая стадия, не терминал"
        );
    }

    #[test]
    fn claim_respects_terminal() {
        let mut t = Task::new(1, "t".into(), Status::Done);
        assert!(t
            .claim(Slot::Dev, SessionRef::parse("ses_a").unwrap())
            .is_err());
        let mut live = Task::new(1, "t".into(), Status::InProgress);
        assert!(live
            .claim(Slot::Dev, SessionRef::parse("ses_a").unwrap())
            .is_ok());
        assert_eq!(live.session_of(Slot::Dev), Some("ses_a"));
    }

    #[test]
    fn stage_slot_maps_status() {
        let mut t = task(Status::ReviewPlan);
        assert_eq!(t.stage_slot(), Some(Slot::PlanReview));
        assert_eq!(t.stage_needs_spawn(), Some(Slot::PlanReview));
        t.claim(
            Slot::PlanReview,
            SessionRef::parse("ses_1").expect("валидная ссылка"),
        )
        .expect("claim рабочей стадии");
        assert_eq!(t.stage_needs_spawn(), None, "заявлена сессия — спавна нет");
        assert_eq!(t.session_of(Slot::PlanReview), Some("ses_1"));
    }

    #[test]
    fn claim_respects_slot_dedup() {
        let mut t = Task::new(2, "t".into(), Status::InProgress);
        t.claim(Slot::Dev, SessionRef::parse("ses_a").unwrap())
            .unwrap();
        t.claim(Slot::Dev, SessionRef::parse("ses_a").unwrap())
            .unwrap();
        assert_eq!(
            t.session_of(Slot::Dev),
            Some("ses_a"),
            "повторный claim той же сессии не плодит"
        );
    }

    #[test]
    fn value_objects_reject_garbage() {
        assert!(SessionRef::parse("мусор").is_none());
        assert!(SessionRef::parse("ses_").is_none());
        assert!(SessionRef::parse("ses_ok").is_some());
        assert!(BranchName::parse("").is_none());
        assert!(BranchName::parse("пробел в имени").is_none());
        assert!(BranchName::parse("work/task-1").is_some());
        assert!(PrUrl::parse("ftp://x").is_none());
        assert!(PrUrl::parse("https://github.com/x/pull/1").is_some());
    }

    #[test]
    fn is_pull_coarse_form() {
        // #1286: грубая форма — хвост пути /pull/<n>, хост не важен
        let pull = |url: &str| PrUrl::parse(url).unwrap().is_pull();
        assert!(pull("https://github.com/o/r/pull/7"));
        assert!(
            pull("https://github.com/o/r/pull/7/"),
            "трейлинг-слэш не рвёт форму"
        );
        assert!(pull("https://ghe.corp/o/r/pull/7"), "хост не важен");
        // артефакт-URL (wiki/issues/blob) — не PR-форма
        assert!(!pull("https://github.com/o/r/wiki/a"));
        assert!(!pull("https://github.com/o/r/issues/1279"));
        assert!(!pull("https://github.com/o/r/blob/main/docs/x.md"));
        // #1269: Gitea /pulls/<n> — вторая грубая форма (Gitea/Forgejo
        // семейство): гейт пускает, вендор-разбор — в адаптере
        assert!(
            pull("https://git.example.invalid/o/r/pulls/7"),
            "#1269: Gitea-форма"
        );
        // мусорные хвосты: строгий слой их отвергнет — гейт не пускает
        assert!(!pull("https://github.com/o/r/pull/"), "пустой номер");
        assert!(!pull("https://github.com/o/r/pull/abc"), "нецифровой номер");
        assert!(!pull("https://github.com/o/r/pull/7#x"), "fragment");
        assert!(!pull("https://github.com/o/r/pull"), "без номера");
    }

    #[test]
    fn vcs_lifecycle_explicit() {
        let mut f = TaskFields::default();
        assert!(matches!(f.vcs(), &Vcs::Local), "нет ветки — Local");
        assert!(f.pr().is_none());
        // PR без ветки — ошибка домена
        assert!(f.open_pr(PrUrl::parse("https://x/1").unwrap()).is_err());
        f.set_branch(BranchName::parse("work/task-1").unwrap());
        assert!(matches!(f.vcs(), &Vcs::Branch(_)));
        f.open_pr(PrUrl::parse("https://x/1").unwrap()).unwrap();
        match f.vcs() {
            Vcs::PullRequest { branch, url } => {
                assert_eq!(branch.as_str(), "work/task-1");
                assert_eq!(url.as_str(), "https://x/1");
            }
            other => panic!("PR ожидался, got {other:?}"),
        }
        // смена ветки сохраняет PR
        f.set_branch(BranchName::parse("work/task-1b").unwrap());
        assert!(f.pr().is_some());
        assert_eq!(f.branch().map(|b| b.as_str()), Some("work/task-1b"));
    }

    #[test]
    fn artifact_url_renders_pr_without_branch() {
        // #1155: безветочная PR-ячейка — Artifact, fm рендерит pr, branch пуст
        let mut f = TaskFields::default();
        f.set_artifact(PrUrl::parse("https://github.com/x/y/blob/main/docs/a.md").unwrap());
        assert!(matches!(f.vcs(), Vcs::Artifact { .. }));
        assert_eq!(
            f.pr().map(|u| u.as_str()),
            Some("https://github.com/x/y/blob/main/docs/a.md")
        );
        assert!(f.branch().is_none());
    }

    #[test]
    fn open_pr_from_artifact_requires_branch() {
        // инвариант кодового цикла: PR без ветки — ошибка и из Artifact
        let mut f = TaskFields::default();
        f.set_artifact(PrUrl::parse("https://x/1").unwrap());
        assert!(f.open_pr(PrUrl::parse("https://x/2").unwrap()).is_err());
    }

    #[test]
    fn set_branch_displaces_artifact() {
        let mut f = TaskFields::default();
        f.set_artifact(PrUrl::parse("https://x/1").unwrap());
        f.set_branch(BranchName::parse("work/task-1").unwrap());
        assert!(
            matches!(f.vcs(), Vcs::Branch(_)),
            "ветка вытесняет артефакт"
        );
        assert!(f.pr().is_none());
        f.open_pr(PrUrl::parse("https://x/2").unwrap()).unwrap();
        assert!(matches!(f.vcs(), Vcs::PullRequest { .. }));
    }

    #[test]
    fn set_artifact_replaces_url() {
        let mut f = TaskFields::default();
        f.set_artifact(PrUrl::parse("https://x/1").unwrap());
        f.set_artifact(PrUrl::parse("https://x/2").unwrap());
        assert_eq!(f.pr().map(|u| u.as_str()), Some("https://x/2"));
    }

    #[test]
    fn automerge_candidate_without_status_matches_ready_condition() {
        // #2352 срез 1: кандидат демона без статуса — одно условие на
        // обе стороны (демон пробует ⇔ гард финиша видит тот же состав).
        let branch_only = {
            let mut f = TaskFields::default();
            f.set_branch(BranchName::parse("work/task-1").unwrap());
            f
        };
        let pull_request = {
            let mut f = branch_only.clone();
            f.open_pr(PrUrl::parse("https://github.com/o/r/pull/7").unwrap())
                .unwrap();
            f
        };
        let branch_wiki_url = {
            let mut f = branch_only.clone();
            f.open_pr(PrUrl::parse("https://github.com/o/r/wiki/a").unwrap())
                .unwrap();
            f
        };
        let artifact = {
            let mut f = TaskFields::default();
            f.set_artifact(PrUrl::parse("https://github.com/o/r/wiki/a").unwrap());
            f
        };
        // веточная проба без PR — кандидат (UC-01), гейт PR-формы (#1286)
        // режет не-PR URL, безветочный носитель не кандидат
        assert!(branch_only.automerge_candidate(true));
        assert!(!branch_only.automerge_candidate(false));
        assert!(pull_request.automerge_candidate(true));
        assert!(!branch_wiki_url.automerge_candidate(true));
        assert!(!artifact.automerge_candidate(true));
        assert!(!TaskFields::default().automerge_candidate(true));
        // automerge_ready — тот же предикат плюс статус Review
        let mut ready = task(Status::UserReview);
        ready.set_automerge(true);
        ready.apply_fields(branch_only.clone());
        assert!(ready.automerge_ready());
        let mut not_review = task(Status::Testing);
        not_review.set_automerge(true);
        not_review.apply_fields(branch_only);
        assert!(!not_review.automerge_ready());
    }

    #[test]
    fn status_transitions_canon() {
        use Status as S;
        // рёбра пайпа
        for (from, to) in [
            (S::Draft, S::Deleted),
            (S::Todo, S::Design),
            (S::Todo, S::InProgress),
            (S::Todo, S::Deleted),
            (S::Design, S::ReviewPlan),
            (S::Design, S::InProgress),
            (S::Design, S::NeedsAttention),
            (S::ReviewPlan, S::Design),
            (S::ReviewPlan, S::InProgress),
            (S::InProgress, S::ReviewPlan),
            (S::InProgress, S::ReviewResult),
            // прямая отправка на тест (#1349): дев-агент из In Progress
            (S::InProgress, S::Testing),
            (S::ReviewResult, S::Testing),
            (S::ReviewResult, S::InProgress),
            (S::Testing, S::UserReview),
            (S::Testing, S::InProgress),
            // ревью тестирования (#1413): pass с тест-коммитами и вердикты
            (S::Testing, S::ReviewTesting),
            (S::ReviewTesting, S::UserReview),
            (S::ReviewTesting, S::Testing),
            (S::ReviewTesting, S::NeedsAttention),
            (S::UserReview, S::InProgress),
            (S::NeedsAttention, S::InProgress),
            // аналитика (#1135): вход потока и цикл с ревью
            (S::Analys, S::ReviewAnalys),
            (S::Analys, S::NeedsAttention),
            (S::Analys, S::Deleted),
            (S::ReviewAnalys, S::Todo),
            (S::ReviewAnalys, S::Analys),
            (S::ReviewAnalys, S::NeedsAttention),
            (S::Todo, S::Analys),
            (S::Wait, S::Analys),
            (S::NeedsAttention, S::Analys),
            // fast-track (развилка 6): Analys/Todo → In Progress
            (S::Analys, S::InProgress),
        ] {
            assert!(
                S::can_transition(from, to),
                "{from:?} → {to:?} должно быть разрешено"
            );
        }
        // запреты
        assert!(!S::can_transition(S::Done, S::InProgress));
        assert!(
            !S::can_transition(S::UserReview, S::Done),
            "Done — только close владельца"
        );
        assert!(!S::can_transition(S::InProgress, S::Todo));
        assert!(
            !S::can_transition(S::ReviewTesting, S::InProgress),
            "тест-ревьювер прод-код не правит — fail-цикл тестировщика"
        );
        assert!(
            !S::can_transition(S::ReviewTesting, S::ReviewResult),
            "назад в код-ревью тест-дельта не ходит"
        );
        assert!(
            !S::can_transition(S::Empty, S::Todo),
            "легаси — владельцу в UI"
        );
        assert!(
            !S::can_transition(S::InProgress, S::Deleted),
            "в работе — не удаляют"
        );
        // аналитика: цикл замкнут, мимо ревью в пайп не пройти
        assert!(
            !S::can_transition(S::Analys, S::Todo),
            "Todo — вердикт ревьювера"
        );
        assert!(
            !S::can_transition(S::Analys, S::Design),
            "Design — через Todo (мяч владельца)"
        );
        assert!(
            !S::can_transition(S::Draft, S::ReviewAnalys),
            "Review Analys ставит только аналитик"
        );
        assert!(
            !S::can_transition(S::ReviewAnalys, S::InProgress),
            "fast-track — из очереди и Todo, не из ревью аналитики"
        );
        // Needs attention — из любой рабочей стадии
        for from in [
            S::Design,
            S::ReviewPlan,
            S::InProgress,
            S::ReviewResult,
            S::Testing,
            S::UserReview,
        ] {
            assert!(
                S::can_transition(from, S::NeedsAttention),
                "{from:?} → Needs attention"
            );
        }
        // мутация с каноном
        let mut t = Task::new(9, "t".into(), S::InProgress);
        assert!(t.transition(S::ReviewResult).is_ok());
        assert!(t.transition(S::Done).is_err());
        assert_eq!(
            t.status(),
            S::ReviewResult,
            "запрещённый переход не мутировал"
        );
    }

    #[test]
    fn owner_answer_opens_source_stage_from_needs_attention() {
        use Status as S;
        // Новые рёбра: без ответа закрыты, с ответом открыты (#1619).
        for source in [
            S::ReviewAnalys,
            S::Design,
            S::ReviewPlan,
            S::ReviewResult,
            S::Testing,
            S::ReviewTesting,
            S::UserReview,
        ] {
            assert!(
                S::can_resume_after_answer(source),
                "{source:?} — источник вопроса"
            );
            assert!(
                !S::can_transition(S::NeedsAttention, source),
                "базовый канон без ответа не расширен: {source:?}"
            );
            assert!(
                !S::can_transition_with_answer(S::NeedsAttention, source, false, Depth::Full, None),
                "нет ответа — снятие NA закрыто: {source:?}"
            );
            assert!(
                !S::can_transition_with_answer(
                    S::NeedsAttention,
                    source,
                    false,
                    Depth::Full,
                    Some("   ")
                ),
                "пробелы не считаются ответом: {source:?}"
            );
            assert!(
                S::can_transition_with_answer(
                    S::NeedsAttention,
                    source,
                    false,
                    Depth::Full,
                    Some("владелец: делай так")
                ),
                "ответ открывает возврат в {source:?}"
            );
        }
        // Прежние рёбра работают без ответа.
        for target in [S::InProgress, S::Analys] {
            assert!(
                S::can_transition_with_answer(S::NeedsAttention, target, false, Depth::Full, None),
                "{target:?} — прежнее ребро"
            );
        }
        // Стадии вне белого списка не открываются даже с ответом.
        for closed in [S::Draft, S::Todo, S::Done, S::Deleted, S::Empty] {
            assert!(
                !S::can_resume_after_answer(closed),
                "{closed:?} не источник вопроса"
            );
            assert!(
                !S::can_transition_with_answer(
                    S::NeedsAttention,
                    closed,
                    false,
                    Depth::Full,
                    Some("ответ")
                ),
                "{closed:?} не открыт даже с ответом"
            );
        }
        assert!(!S::can_resume_after_answer(S::Wait), "Wait — не вопрос");
    }

    #[test]
    fn owner_word_promotes_draft_into_pipeline() {
        use Status as S;
        for target in [S::Analys, S::Todo, S::InProgress] {
            assert!(
                !S::can_transition(S::Draft, target),
                "без слова владельца драфт не входит в пайплайн: {target:?}"
            );
            assert!(
                !S::can_transition_with_answer(S::Draft, target, false, Depth::Full, None),
                "пустое слово владельца не открывает {target:?}"
            );
            assert!(
                !S::can_transition_with_answer(S::Draft, target, false, Depth::Full, Some("   "),),
                "пробелы не считаются словом владельца: {target:?}"
            );
            assert!(
                S::can_transition_with_answer(
                    S::Draft,
                    target,
                    false,
                    Depth::Full,
                    Some("владелец: подними"),
                ),
                "слово владельца открывает {target:?}"
            );
        }
        assert!(
            S::can_transition(S::Draft, S::Deleted),
            "снос драфта не требует подъёма"
        );
        assert!(
            !S::can_transition(S::Draft, S::Wait),
            "Draft → Wait по-прежнему вне канона"
        );
    }

    #[test]
    fn draft_has_no_stage_slot_or_cup_slot() {
        let draft = Task::new(11, "черновик агента".into(), Status::Draft);
        assert_eq!(draft.stage_slot(), None, "у драфта нет сессионного слота");
        assert_eq!(
            draft.stage_needs_spawn(),
            None,
            "фабрика не спавнит по драфту"
        );
        assert!(!draft.status().is_active(), "драфт не держит слот CUP");
    }

    #[test]
    fn direct_review_edge_is_flag_gated() {
        use Status as S;
        // direct-ребро (#1357): In Progress → Review только с флагом
        assert!(
            S::can_transition_with(S::InProgress, S::UserReview, true, Depth::Full),
            "direct-строка финализируется агентом сам"
        );
        assert!(
            !S::can_transition_with(S::InProgress, S::UserReview, false, Depth::Full),
            "без флага — «Ревью результата» обязателен (канон)"
        );
        // флаг не открывает лишнего: остальные прямые — по канону
        assert!(!S::can_transition_with(
            S::InProgress,
            S::Done,
            true,
            Depth::Full
        ));
        assert!(!S::can_transition_with(
            S::Analys,
            S::UserReview,
            true,
            Depth::Full
        ));
        // мутация на агрегате: флаг default false, сеттер пишет
        let mut t = Task::new(7, "direct-строка".into(), S::InProgress);
        assert!(!t.direct(), "по умолчанию строка не direct");
        assert!(t.transition(S::UserReview).is_err());
        t.set_direct(true);
        assert!(t.transition(S::UserReview).is_ok());
        assert_eq!(t.status(), S::UserReview);
    }

    #[test]
    fn depth_edges() {
        use Status as S;
        // #2163: три глубины. Full — канон; Lite и Fast — укороченный
        // тест-контур; Fast маршрутом без Design.
        // позитив: approve Ревью результата ведёт сразу в Review у обеих
        // укороченных глубин
        for depth in [Depth::Lite, Depth::Fast] {
            assert!(
                S::can_transition_with(S::ReviewResult, S::UserReview, false, depth),
                "{depth:?}: строка после код-ревью — сразу на приёмку"
            );
            assert!(
                S::can_transition_with(S::ReviewResult, S::NeedsAttention, false, depth),
                "{depth:?}: ребро вопроса владельца достижимо"
            );
            // негативы: тест-контур укороченной глубине закрыт
            assert!(
                !S::can_transition_with(S::InProgress, S::Testing, false, depth),
                "{depth:?}: прямая отправка на тест запрещена — тестер не спавнится"
            );
            assert!(
                !S::can_transition_with(S::ReviewResult, S::Testing, false, depth),
                "{depth:?}: вердикт approve уводит в Review, не в Testing"
            );
            // флаг не открывает лишнего
            assert!(!S::can_transition_with(
                S::InProgress,
                S::Done,
                false,
                depth
            ));
            assert!(!S::can_transition_with(
                S::Analys,
                S::UserReview,
                false,
                depth
            ));
            assert!(
                !S::can_transition_with(S::InProgress, S::UserReview, false, depth),
                "{depth:?}: прыжок в Review мимо код-ревью закрыт"
            );
            // request_changes — как в каноне
            assert!(S::can_transition_with(
                S::ReviewResult,
                S::InProgress,
                false,
                depth
            ));
        }
        // Full — канон побайтово: выход из ревью результата только через
        // Тестирование, тест-контур открыт
        assert!(S::can_transition_with(
            S::InProgress,
            S::Testing,
            false,
            Depth::Full
        ));
        assert!(S::can_transition_with(
            S::ReviewResult,
            S::Testing,
            false,
            Depth::Full
        ));
        assert!(
            !S::can_transition_with(S::ReviewResult, S::UserReview, false, Depth::Full),
            "Полная строка идёт через Тестирование"
        );
        // мутация на агрегате: дефолт Full, сеттер пишет, гвард держит
        let mut t = Task::new(7, "полная строка".into(), S::InProgress);
        assert_eq!(t.depth(), Depth::Full, "дефолт глубины — Полный");
        assert!(t.transition(S::Testing).is_ok(), "Full — канон");
        let mut t = Task::new(8, "быстрая строка".into(), S::InProgress);
        t.set_depth(Depth::Fast);
        assert!(t.transition(S::Testing).is_err());
        assert_eq!(t.status(), S::InProgress, "запрет не мутировал");
        t.transition(S::ReviewResult).expect("канонный ход");
        assert!(t.transition(S::UserReview).is_ok());
        assert_eq!(t.status(), S::UserReview);
        // #2373: дизайн-стадий у direct/fast в маршруте нет — канон
        // запрещает вход в Design/ReviewPlan, у Lite дизайн остаётся.
        for (direct, depth) in [
            (false, Depth::Fast),
            (true, Depth::Full),
            (true, Depth::Lite),
        ] {
            for to in [S::Design, S::ReviewPlan] {
                assert!(
                    !S::can_transition_with(S::Todo, to, direct, depth),
                    "direct={direct} depth={depth:?}: вход в {to:?} запрещён"
                );
            }
        }
        assert!(
            S::can_transition_with(S::Todo, S::Design, false, Depth::Lite),
            "Lite: дизайн в маршруте"
        );
        assert!(
            S::can_transition_with(S::Design, S::Design, true, Depth::Fast),
            "идемпотентная переустановка не блокируется"
        );
        // легаси-мост: булев флаг = Fast, снятие флага = Full
        assert_eq!(Depth::from_fact_track(true), Depth::Fast);
        assert_eq!(Depth::from_fact_track(false), Depth::Full);
        assert!(Depth::Lite.is_short() && Depth::Fast.is_short() && !Depth::Full.is_short());
    }

    #[test]
    fn wait_return_edges() {
        use Status as S;
        // Крон-мастер после правок тела обязан вернуться в Wait (файр-гейт
        // пускает только из него) — ребро возврата открыто из рабочих и
        // финальных статусов (инцидент #384: мастер застрял в In Progress,
        // расписание умерло). Из Draft Wait не ставится — это рука триажа.
        for from in [
            S::Todo,
            S::Design,
            S::ReviewPlan,
            S::InProgress,
            S::ReviewResult,
            S::Testing,
            S::UserReview,
            S::NeedsAttention,
        ] {
            assert!(
                S::can_transition(from, S::Wait),
                "{from:?} → Wait обязана быть"
            );
        }
        assert!(
            !S::can_transition(S::Draft, S::Wait),
            "Draft → Wait — триаж"
        );
        assert!(S::can_transition(S::Wait, S::Wait), "идемпотентность");
    }

    #[test]
    fn apply_fields_replaces_whole() {
        let mut t = task(Status::ReviewResult);
        let mut assignments = std::collections::BTreeMap::new();
        assignments.insert(Slot::PlanReview, SessionRef::parse("ses_r").unwrap());
        let fields = TaskFields::new(
            assignments,
            Vcs::Branch(BranchName::parse("work/task-3").unwrap()),
            Priority::Empty,
            false,
        );
        t.apply_fields(fields);
        assert_eq!(t.session_of(Slot::PlanReview), Some("ses_r"));
        assert_eq!(t.branch().map(|b| b.as_str()), Some("work/task-3"));
        assert_eq!(t.priority(), Priority::Empty);
    }

    /// #2163 (ранее #1933): обогащение несёт глубину тем же правилом, что
    /// direct — безусловная перезапись. Иначе значение пары сбрасывалось
    /// бы на каждом тике, и гард пары видел бы строку без класса.
    #[test]
    fn apply_fields_carries_depth() {
        let mut t = task(Status::InProgress);
        assert_eq!(t.depth(), Depth::Full, "по умолчанию глубина Полный");
        let mut fields = TaskFields::default();
        fields.set_depth(Depth::Fast);
        t.apply_fields(fields);
        assert_eq!(t.depth(), Depth::Fast, "глубина приехала обогащением");
        t.apply_fields(TaskFields::default());
        assert_eq!(
            t.depth(),
            Depth::Full,
            "снятая на носителе глубина не держится в памяти"
        );
    }

    #[test]
    fn apply_fields_carries_priority() {
        // #1170: приоритет с носителя обязан доезжать до задачи — гейт пика
        // пропускает High в окно GLM (канон «high работают в пик»)
        let mut t = task(Status::ReviewResult);
        let fields = TaskFields::new(
            std::collections::BTreeMap::new(),
            Vcs::Local,
            Priority::High,
            false,
        );
        t.apply_fields(fields);
        assert_eq!(t.priority(), Priority::High);
    }

    #[test]
    fn apply_fields_keeps_priority_when_carrier_empty() {
        // Empty на носителе = данных нет: приоритет snapshot-колонки не
        // стирается (перезапись Empty-ом сбрасывала high → пик морозил
        // высокую строку — инцидент-семья #1200)
        let mut t = task(Status::ReviewResult);
        t.set_priority(Priority::High);
        t.apply_fields(TaskFields::new(
            std::collections::BTreeMap::new(),
            Vcs::Local,
            Priority::Empty,
            false,
        ));
        assert_eq!(t.priority(), Priority::High);
    }

    #[test]
    fn kind_defaults_to_none_and_set_kind_carries() {
        // #1271: тип — нативный issue Type; fresh-строка без типа (native
        // null, неизвестное имя, дефолт Task) читается None без ошибки
        let mut t = task(Status::Analys);
        assert_eq!(t.kind(), None);
        t.set_kind(Some(TaskType::Refactoring));
        assert_eq!(t.kind(), Some(TaskType::Refactoring));
        // снос значения носителем (PATCH type=null) — легальная мутация
        t.set_kind(None);
        assert_eq!(t.kind(), None);
    }

    const DAY_MS: u64 = 86_400_000;

    #[test]
    fn sweep_candidate_strictly_older_than_n_days() {
        // Граница «строго старше N суток» (#1293): ровно N суток — ещё нет,
        // N суток + миллисекунда — да
        let now = 1_800_000_000_000;
        let mut done = task(Status::Done);
        done.set_closed_at(now - 7 * DAY_MS);
        assert!(!done.is_sweep_candidate(now, 7), "ровно 7 суток — свежая");
        done.set_closed_at(now - (7 * DAY_MS + 1));
        assert!(
            done.is_sweep_candidate(now, 7),
            "чуть старше 7 суток — кандидат"
        );
    }

    #[test]
    fn sweep_candidate_requires_terminal_status_and_date() {
        let now = 1_800_000_000_000;
        let old = now - 30 * DAY_MS;
        // Активная/нетерминальная строка — не кандидат даже при закрытом issue
        let mut active = task(Status::UserReview);
        active.set_closed_at(old);
        assert!(!active.is_sweep_candidate(now, 7));
        // Терминальная без даты закрытия (древний Deleted, рассинхрон) — пропуск
        let deleted = task(Status::Deleted);
        assert!(!deleted.is_sweep_candidate(now, 7));
        // Терминальная с датой — кандидат
        let mut done = task(Status::Done);
        done.set_closed_at(old);
        assert!(done.is_sweep_candidate(now, 7));
        // Deleted с датой — тоже (мягкое удаление уходит в архив так же)
        let mut soft = task(Status::Deleted);
        soft.set_closed_at(old);
        assert!(soft.is_sweep_candidate(now, 7));
    }

    #[test]
    fn env_gc_candidate_strictly_older_than_threshold() {
        // Граница боевого порога 1 ч = «строго больше 60 мин» (решение
        // владельца 27.11): 59 мин — нет, 61 мин — да
        let now = 1_800_000_000_000;
        let mut fresh = task(Status::Done);
        fresh.set_closed_at(now - 59 * 60_000);
        assert!(!fresh.is_env_gc_candidate(now, 1), "59 мин — свежая");
        let mut mature = task(Status::Done);
        mature.set_closed_at(now - 61 * 60_000);
        assert!(mature.is_env_gc_candidate(now, 1), "61 мин — кандидат");
    }

    #[test]
    fn apply_fields_carries_explicit_regular_complexity() {
        let mut high = task(Status::Design);
        let mut fields = TaskFields::default();
        fields.set_complexity(Complexity::High);
        high.apply_fields(fields);
        assert_eq!(high.complexity(), Complexity::High);
        // Регулярная сложность — явное значение, а не «нет данных»:
        // гард по образцу Priority::Empty проглотил бы смену High→Regular.
        let mut regular = TaskFields::default();
        regular.set_complexity(Complexity::Regular);
        high.apply_fields(regular);
        assert_eq!(high.complexity(), Complexity::Regular);
    }

    #[test]
    fn env_gc_candidate_requires_terminal_status_and_date() {
        let now = 1_800_000_000_000;
        let old = now - 10 * 86_400_000;
        // Активная строка с env — никогда не кандидат (fast-track вернётся
        // в тот же env), даже при закрытом issue давнем
        let mut active = task(Status::UserReview);
        active.set_closed_at(old);
        assert!(!active.is_env_gc_candidate(now, 1));
        // Без даты закрытия — консервативный пропуск
        let deleted = task(Status::Deleted);
        assert!(!deleted.is_env_gc_candidate(now, 1));
        // Терминальные с датой — кандидаты
        let mut done = task(Status::Done);
        done.set_closed_at(old);
        assert!(done.is_env_gc_candidate(now, 1));
        let mut soft = task(Status::Deleted);
        soft.set_closed_at(old);
        assert!(soft.is_env_gc_candidate(now, 1));
    }

    #[test]
    fn split_body_extracts_itog_section() {
        let md = "## Итог\n\nГотово.\n\n## Постановка\n\nТекст.\n";
        let (statement, result) = split_body(md);
        assert_eq!(result, "Готово.");
        assert_eq!(statement, "## Постановка\n\nТекст.\n");
    }

    #[test]
    fn split_body_without_itog_keeps_text() {
        let md = "## Постановка\n\nТолько постановка.\n";
        let (statement, result) = split_body(md);
        assert_eq!(statement, md);
        assert!(result.is_empty());
    }

    #[test]
    fn compose_body_roundtrips_split() {
        let md = "## Итог\n\nИтог строки.\n\n## Постановка\n\nШаг.\n\n## План\n\nПлан.\n";
        let (statement, result) = split_body(md);
        assert_eq!(compose_body(&statement, &result), md);
        assert_eq!(compose_body("только постановка", ""), "только постановка");
        assert_eq!(compose_body("", "только итог"), "## Итог\n\nтолько итог\n");
    }
}
