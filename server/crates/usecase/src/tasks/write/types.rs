use crate::ports::StatusDelivery;
use uwuwu_domain::{Depth, ReviewVerdict, Status, TaskType};

/// Параметры создания задачи (канон create: Analys + дефолты, #1135).
#[derive(Debug, Clone, Default)]
pub struct NewTask {
    pub title: String,
    /// Постановка (#2373): вход и ход работы — весь текст задачи минус итог.
    pub statement: String,
    /// Итог (#2373): результат; пусто — секция ещё не написана.
    pub result: String,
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
    /// draft-класс (#1922, матрица #2608): черновик агента; строка
    /// рождается в Draft — вне пайплайна. Подъём только в Analys (база,
    /// кнопка владельца без owner_answer) или в Wait; Todo/In Progress
    /// из Draft закрыты при любом ответе. Create-only, immutable.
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
    /// запись прошла через confirm гарда сжатия полного пути (#2624):
    /// осознанное сокращение проведено мимо отказа.
    pub confirmed: bool,
}

/// Payload полной записи тела (#2624): тело + осознанное преодоление
/// гарда радикального сжатия полного пути — по образцу `SectionWrite`.
#[derive(Debug, Clone, Copy)]
pub struct BodyWrite<'a> {
    /// новое тело целиком; None — запись без контента (гард пустой
    /// записи), Some("") — осознанная очистка.
    pub body: Option<&'a str>,
    /// осознанное проведение радикального сжатия (#2624, плечо #1409).
    pub confirm: bool,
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
    /// FNV-1a 64 тела после записи (как записано на носителе).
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
