//! Гард канона edit(): свежий current с носителя, не со снапшотом (#1235).
//! Составной баг инцидента #1211: гард, сверяющийся со стэйл-снапшотом,
//! пропускал нелегальную перезапись как легальную — волна брала строку из
//! стэйл-пачки и переписывала реальный In Progress ребром Analys → Review
//! Analys. Здесь гард обязан читать row_status (носитель).

use crate::error::UsecaseResult;
use crate::ports::{
    Clock, CommentRef, DreamerMark, FmMutator, IssueFieldStore, IssueView, TaskBoardRepo,
    TickStateStore,
};
use crate::tasks::write::{EditReceipt, TaskPatch, TaskWriteUseCase, TaskWriter};
use async_trait::async_trait;
use std::sync::{Arc, Mutex};
use uwuwu_domain::{
    BranchName, Depth, PrUrl, ReviewVerdict, Slot, Status, Task, TaskFields, UtcMinute,
};

/// Фейк с расщеплённой правдой: снапшот (read_board) против носителя
/// (row_status/set_status) — воспроизведение составного бага #1235.
struct StaleBoard {
    snapshot: Vec<Task>,
    carrier: Vec<Task>,
    /// Кеш-вид статуса (wt/индексный, может отставать от носителя):
    /// row_status читает его, fresh_row_status (#1437) — носитель.
    cached: Vec<Task>,
    /// Журнал записей set_status: (number, status) — «мутации нет»-пины.
    writes: Mutex<Vec<(u64, Status)>>,
    /// Счётчик fresh-ридов: пин квоты «один точечный GraphQL-рид
    /// на вызов edit» (Low дельта-раунда #1615 — двойной рид на
    /// идемпотентной отказной ветке).
    fresh_reads: Mutex<usize>,
    /// Транспортный отказ fresh-рида: пин fail-closed на отказной
    /// ветке канон-гарда (#1615 — fresh-сверка перед отказом).
    fresh_err: bool,
}

impl StaleBoard {
    fn task(number: u64, status: Status) -> Task {
        Task::new(number, format!("строка {number}"), status)
    }

    fn writes(&self) -> Vec<(u64, Status)> {
        self.writes.lock().unwrap().clone()
    }

    fn fresh_reads(&self) -> usize {
        *self.fresh_reads.lock().unwrap()
    }
}

#[async_trait]
impl TaskBoardRepo for StaleBoard {
    async fn read_board(&self, _board: &str) -> UsecaseResult<Vec<Task>> {
        Ok(self.snapshot.clone())
    }

    async fn set_status(
        &self,
        _b: &str,
        n: u64,
        s: Status,
    ) -> UsecaseResult<crate::ports::StatusDelivery> {
        self.writes.lock().unwrap().push((n, s));
        Ok(crate::ports::StatusDelivery::Confirmed {
            actual: crate::naming::status_name(s).to_string(),
        })
    }

    async fn row_status(&self, _b: &str, n: u64) -> UsecaseResult<Option<Status>> {
        Ok(self
            .cached
            .iter()
            .find(|t| t.number() == n)
            .map(|t| t.status()))
    }

    async fn fresh_row_status(&self, _b: &str, n: u64) -> UsecaseResult<Option<Status>> {
        // #1437: свежее чтение носителя мимо кеш-вида — материал
        // идемпотентного гарда edit() и отказной ветки канон-гарда
        // #1615 (Low код-ревью conflict-kickoff: комментарий у́же кода).
        *self.fresh_reads.lock().unwrap() += 1;
        if self.fresh_err {
            return Err(crate::error::UsecaseError::Board(format!(
                "row #{n}: fresh carrier read failed (fixture transport)"
            )));
        }
        Ok(self
            .carrier
            .iter()
            .find(|t| t.number() == n)
            .map(|t| t.status()))
    }
    async fn row_exists(&self, _b: &str, n: u64) -> UsecaseResult<bool> {
        Ok(self.carrier.iter().any(|t| t.number() == n))
    }

    async fn set_session(&self, _: &str, _: u64, _: Slot, _: &str) -> UsecaseResult<()> {
        Ok(())
    }

    async fn set_branch(&self, _: &str, _: u64, _: &BranchName) -> UsecaseResult<()> {
        Ok(())
    }
    async fn set_pr(&self, _: &str, _: u64, _: &uwuwu_domain::PrUrl) -> UsecaseResult<()> {
        Ok(())
    }
    async fn set_board_cells(
        &self,
        _b: &str,
        _n: u64,
        _p: Option<&str>,
        _a: Option<bool>,
        _d: Option<bool>,
        _f: Option<&str>,
        _c: Option<&str>,
    ) -> UsecaseResult<()> {
        Ok(())
    }

    async fn clear_session(&self, _: &str, _: u64, _: Slot) -> UsecaseResult<()> {
        Ok(())
    }

    async fn post_comment(&self, _: u64, _: &str) -> UsecaseResult<crate::ports::PostedComment> {
        Ok(crate::ports::PostedComment::default())
    }

    async fn close_issue(&self, _: u64) -> UsecaseResult<()> {
        Ok(())
    }

    async fn latest_comments(&self, _: u64) -> UsecaseResult<Vec<CommentRef>> {
        Ok(vec![])
    }

    async fn read_issue(&self, _b: &str, n: u64) -> UsecaseResult<IssueView> {
        // #2352: контрольное чтение (#1331) видит носитель — носитель
        // фейка обязан нести пост-записные значения составных пинов
        // гарда Review; пустой носитель — прежняя фабрика Todo.
        let task = self
            .carrier
            .iter()
            .find(|t| t.number() == n)
            .cloned()
            .unwrap_or_else(|| Self::task(n, Status::Todo));
        Ok(IssueView {
            task,
            body: String::new(),
            statement: String::new(),
            result: String::new(),
            comments: vec![],
            comments_total: None,
        })
    }

    async fn issue_fields(&self, _: u64) -> UsecaseResult<TaskFields> {
        Ok(TaskFields::default())
    }

    async fn create_issue(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        _: Option<&str>,
    ) -> UsecaseResult<u64> {
        Ok(1)
    }
    async fn set_issue_type(&self, _: u64, _: &str) -> UsecaseResult<()> {
        Ok(())
    }

    async fn rename_issue(&self, _: u64, _: &str) -> UsecaseResult<()> {
        Ok(())
    }

    async fn patch_cells(&self, _: u64, _: FmMutator) -> UsecaseResult<()> {
        Ok(())
    }

    async fn close_issue_ext(&self, _: u64, _: bool) -> UsecaseResult<()> {
        Ok(())
    }
    async fn archive_row(&self, _: &str, _: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn issues_with_title(&self, _: &str) -> UsecaseResult<Vec<u64>> {
        Ok(Vec::new())
    }

    async fn replace_body(&self, _: u64, _: &str) -> UsecaseResult<()> {
        Ok(())
    }
}

/// Носитель полон (Приоритет + Automerge): гейт полноты #1280 не мешает
/// этим тестам — они про гарда канона переходов (#1235). Поведение самого
/// гейта (пустые/мусорные поля) — матрица analys_exit_gate_tests.
struct FilledFields;

#[async_trait]
impl IssueFieldStore for FilledFields {
    async fn load(&self, _: u64) -> UsecaseResult<std::collections::HashMap<String, String>> {
        Ok(std::collections::HashMap::from([
            (crate::naming::F_PRIORITY.to_string(), "medium".to_string()),
            (crate::naming::F_AUTOMERGE.to_string(), "on".to_string()),
            (
                "PR".to_string(),
                "https://github.com/a/c/pull/11".to_string(),
            ),
        ]))
    }

    async fn store(&self, _: u64, _: &[(&str, Option<String>)]) -> UsecaseResult<()> {
        Ok(())
    }
}

/// fact_track-строка (#1631): носитель несёт FactTrack=on — гард
/// открывает ребро ReviewResult → Review и закрывает входы в
/// тест-контур только этой строке.
struct FactTrackFields;

#[async_trait]
impl IssueFieldStore for FactTrackFields {
    async fn load(&self, _: u64) -> UsecaseResult<std::collections::HashMap<String, String>> {
        Ok(std::collections::HashMap::from([
            (crate::naming::F_PRIORITY.to_string(), "medium".to_string()),
            (crate::naming::F_AUTOMERGE.to_string(), "on".to_string()),
            (
                "PR".to_string(),
                "https://github.com/a/c/pull/11".to_string(),
            ),
            (crate::naming::F_FACT_TRACK.to_string(), "on".to_string()),
        ]))
    }

    async fn store(&self, _: u64, _: &[(&str, Option<String>)]) -> UsecaseResult<()> {
        Ok(())
    }
}

/// lite-строка (#2163): носитель несёт Depth=lite — гейт #2279 обязан
/// закрывать ребро ReviewResult → Review симметрично fast-строке
/// (тесты разработчика пинят только FactTrack-носитель = Fast).
struct LiteFields;

#[async_trait]
impl IssueFieldStore for LiteFields {
    async fn load(&self, _: u64) -> UsecaseResult<std::collections::HashMap<String, String>> {
        Ok(std::collections::HashMap::from([
            (crate::naming::F_PRIORITY.to_string(), "medium".to_string()),
            (crate::naming::F_AUTOMERGE.to_string(), "on".to_string()),
            (
                "PR".to_string(),
                "https://github.com/a/c/pull/11".to_string(),
            ),
            (crate::naming::F_DEPTH.to_string(), "lite".to_string()),
        ]))
    }

    async fn store(&self, _: u64, _: &[(&str, Option<String>)]) -> UsecaseResult<()> {
        Ok(())
    }
}

/// direct-строка (#1357): носитель несёт Direct=on — гард открывает
/// ребро In Progress → Review только этой строке.
struct DirectFields;

#[async_trait]
impl IssueFieldStore for DirectFields {
    async fn load(&self, _: u64) -> UsecaseResult<std::collections::HashMap<String, String>> {
        Ok(std::collections::HashMap::from([
            (crate::naming::F_PRIORITY.to_string(), "medium".to_string()),
            (crate::naming::F_AUTOMERGE.to_string(), "off".to_string()),
            (crate::naming::F_DIRECT.to_string(), "on".to_string()),
        ]))
    }

    async fn store(&self, _: u64, _: &[(&str, Option<String>)]) -> UsecaseResult<()> {
        Ok(())
    }
}

/// Носитель без триаж-полей (Приоритет и Automerge пусты): пин гейта
/// полноты #1280 на свежем current — «волна выпустила строку с пустым
/// триажем» ловится, только если гейт видит свежий носитель, а не
/// кеш-вид (Common ревью тестов #1615).
struct EmptyFields;

#[async_trait]
impl IssueFieldStore for EmptyFields {
    async fn load(&self, _: u64) -> UsecaseResult<std::collections::HashMap<String, String>> {
        Ok(std::collections::HashMap::new())
    }

    async fn store(&self, _: u64, _: &[(&str, Option<String>)]) -> UsecaseResult<()> {
        Ok(())
    }
}

struct FixedClock;

impl Clock for FixedClock {
    fn utc_minute(&self) -> UtcMinute {
        UtcMinute {
            minute_of_day: 100,
            weekday: 3,
        }
    }

    fn now_ms(&self) -> u64 {
        0
    }
}

/// edit() пишет и стирает отложенный вердикт (#1837) — state фиксирует
/// запись вердикта; прочее — мёртвые заглушки под конструкцию.
#[derive(Default)]
struct VerdictRecordingState(Mutex<Option<uwuwu_domain::ReviewVerdict>>);

impl TickStateStore for VerdictRecordingState {
    fn last_comment_id_for(&self, _: &str, _: u64, _: Slot, _: &str) -> Option<String> {
        None
    }

    fn set_last_comment_id_for(&self, _: &str, _: u64, _: Slot, _: &str, _: &str) {}

    fn last_seen_status(&self, _: &str, _: u64) -> Option<Status> {
        None
    }

    fn set_last_seen_status(&self, _: &str, _: u64, _: Status) {}

    fn dreamer_mark(&self, _: &str) -> Option<DreamerMark> {
        None
    }

    fn mark_dreamer(&self, _: &str, _: DreamerMark) {}

    fn dreamer_session(&self, _: &str) -> Option<String> {
        None
    }

    fn link_dreamer_session(&self, _: &str, _: &str) {}

    fn prune_dreamer(&self, _: &std::collections::HashSet<String>, _now_ms: u64) {}

    fn last_spawn_ms(&self, _: &str, _: u64, _: Slot) -> Option<u64> {
        None
    }

    fn mark_spawn(&self, _: &str, _: u64, _: Slot, _: u64) {}

    fn stall_ping(&self, _: &str, _: u64) -> Option<(Status, u64, u32)> {
        None
    }

    fn mark_stall_ping(&self, _: &str, _: u64, _: Status, _: u64) {}
    fn clear_stall(&self, _: &str, _: u64) {}
    fn lost_session(&self, _: &str, _: u64) -> Option<(Status, u32)> {
        None
    }
    fn mark_lost_session(&self, _: &str, _: u64, _: Status) {}
    fn clear_lost_session(&self, _: &str, _: u64) {}
    fn class_conflict_explained(&self, _: &str, _: u64) -> bool {
        false
    }
    fn set_class_conflict_explained(&self, _: &str, _: u64, _: bool) {}

    fn clear_spawn_ms(&self, _: &str, _: u64, _: Slot) {}
    fn round_reentry_pending(&self, _: &str, _: u64) -> bool {
        false
    }
    fn set_round_reentry_pending(&self, _: &str, _: u64) {}
    fn clear_round_reentry_pending(&self, _: &str, _: u64) {}
    fn dev_boundary(&self, _: &str, _: u64) -> Option<(u32, bool)> {
        None
    }
    fn set_dev_boundary(&self, _: &str, _: u64, _: Option<(u32, bool)>) {}
    fn dev_resume(&self, _: &str, _: u64) -> Option<u32> {
        None
    }
    fn set_dev_resume(&self, _: &str, _: u64, _: Option<u32>) {}

    fn last_analys_ms(&self, _: &str, _: u64) -> Option<u64> {
        None
    }

    fn mark_analys_spawn(&self, _: &str, _: u64, _: u64) {}

    fn last_analys_review_ms(&self, _: &str, _: u64) -> Option<u64> {
        None
    }

    fn mark_analys_review_spawn(&self, _: &str, _: u64, _: u64) {}

    fn analys_loop(&self, _: &str, _: u64) -> Option<(Status, u32)> {
        None
    }

    fn set_analys_loop(&self, _: &str, _: u64, _: Status, _: u32) {}

    fn clear_analys_loop(&self, _: &str, _: u64) {}

    fn analys_review_loop(&self, _: &str, _: u64) -> Option<(Status, u32)> {
        None
    }

    fn set_analys_review_loop(&self, _: &str, _: u64, _: Status, _: u32) {}

    fn clear_analys_review_loop(&self, _: &str, _: u64) {}

    fn prune_analys_guards(&self, _: &std::collections::HashSet<String>) {}

    fn spawn_loop(&self, _: &str, _: u64, _: Slot) -> Option<(Status, u32)> {
        None
    }

    fn set_spawn_loop(&self, _: &str, _: u64, _: Slot, _: Status, _: u32) {}
    fn clear_spawn_loop(&self, _: &str, _: u64, _: Slot) {}

    fn reset_stale_spawn_loops(&self, _: &str, _: u64, _: Status) {}

    fn review_rounds(&self, _: &str, _: u64) -> u32 {
        0
    }

    fn set_review_rounds(&self, _: &str, _: u64, _: u32) {}

    fn review_verdict(&self, _: &str, _: u64) -> Option<uwuwu_domain::ReviewVerdict> {
        *self.0.lock().unwrap()
    }

    fn set_review_verdict(&self, _: &str, _: u64, verdict: Option<uwuwu_domain::ReviewVerdict>) {
        *self.0.lock().unwrap() = verdict;
    }

    fn own_comment(&self, _: &str, _: Option<&str>) -> bool {
        false
    }

    fn mark_own_comment(&self, _: &str, _: u64, _: Option<&str>) {}

    fn master_binding(&self, _: &str, _: &str) -> Option<(String, String, String)> {
        None
    }

    fn set_master_binding(&self, _: &str, _: &str, _: &str, _: &str, _: &str) {}

    fn master_compact_ms(&self, _: &str, _: &str) -> u64 {
        0
    }

    fn set_master_compact_ms(&self, _: &str, _: &str, _: u64) {}

    fn prune_master_role(&self, _: &str, _: &std::collections::HashSet<String>) -> bool {
        false
    }

    fn save(&self) -> UsecaseResult<()> {
        Ok(())
    }
}

fn writer(board: Arc<StaleBoard>) -> TaskWriteUseCase {
    writer_with(board, Arc::new(FilledFields))
}

/// Транспортный отказ fresh-рида — громкий fail-closed (контракт
/// #1235/#1236): ошибка транспорта доходит до вызывающего, не винит
/// носитель «строкой нет на доске», мутации нет, рид один. Возвращает
/// текст отказа — веткам с особой маской (канон-отказ на отказной
/// ветке #1615) добавить свой ассерт. Общий хелпер трёх транспортных
/// пинов (qlty similar-code дельты #1615).
async fn assert_fresh_transport_fail_closed(
    board: &Arc<StaleBoard>,
    number: u64,
    status: Status,
    context: &str,
) -> String {
    let err = edit_status(board, number, status).await.expect_err(context);
    let text = err.to_string();
    assert!(
        text.contains("fresh carrier read failed"),
        "транспортная ошибка дошла до агента, не проглочена: {text}"
    );
    assert!(
        !text.contains("is not on board"),
        "сбой транспорта не винит носитель «строкой нет на доске»: {text}"
    );
    assert!(
        board.writes().is_empty(),
        "мутации не должно быть: {:?}",
        board.writes()
    );
    assert_eq!(board.fresh_reads(), 1);
    text
}

fn writer_with(board: Arc<StaleBoard>, fields: Arc<dyn IssueFieldStore>) -> TaskWriteUseCase {
    TaskWriteUseCase {
        board,
        fields,
        boards: vec![("uwuwu".into(), "B".into())],
        clock: Arc::new(FixedClock),
        state: Arc::new(VerdictRecordingState::default()),
    }
}

async fn edit_status(board: &Arc<StaleBoard>, number: u64, status: Status) -> UsecaseResult<()> {
    writer(board.clone())
        .edit(
            "uwuwu",
            number,
            TaskPatch {
                status: Some(status),
                ..Default::default()
            },
        )
        .await
        .map(|_| ())
}

/// Фикстура строки 11 с расщеплённой правдой (qlty similar-code дельты
/// #1615): (снапшот, носитель, кеш-вид — None = строки нет в лагающем
/// REST-листе), флаг транспортного отказа.
fn board(
    snapshot: Status,
    carrier: Status,
    cached: Option<Status>,
    fresh_err: bool,
) -> Arc<StaleBoard> {
    Arc::new(StaleBoard {
        snapshot: vec![StaleBoard::task(11, snapshot)],
        carrier: vec![StaleBoard::task(11, carrier)],
        cached: cached
            .map(|s| vec![StaleBoard::task(11, s)])
            .unwrap_or_default(),
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err,
    })
}

/// edit(status, owner_answer) с квитанцией: пины #2325 судят именно
/// `owner_answer_ignored` в квитанции юзкейса, а не только факт записи.
async fn edit_status_answer(
    board: &Arc<StaleBoard>,
    status: Status,
    answer: Option<&str>,
) -> UsecaseResult<EditReceipt> {
    writer(board.clone())
        .edit(
            "uwuwu",
            11,
            TaskPatch {
                status: Some(status),
                owner_answer: answer.map(str::to_string),
                ..Default::default()
            },
        )
        .await
}

/// edit(status) с произвольным носителем полей — direct/Empty-пины
/// дельты #1615.
async fn edit_status_with(
    board: &Arc<StaleBoard>,
    fields: Arc<dyn IssueFieldStore>,
    status: Status,
) -> UsecaseResult<()> {
    writer_with(board.clone(), fields)
        .edit(
            "uwuwu",
            11,
            TaskPatch {
                status: Some(status),
                ..Default::default()
            },
        )
        .await
        .map(|_| ())
}

#[tokio::test]
async fn guard_reads_fresh_carrier_not_stale_snapshot() {
    // Снапшот отстаёт: строка реально в In Progress (approve ревьювера),
    // стэйл-вид доски всё ещё показывает Analys — как в #1211.
    let board = Arc::new(StaleBoard {
        snapshot: vec![StaleBoard::task(11, Status::Analys)],
        carrier: vec![StaleBoard::task(11, Status::InProgress)],
        cached: vec![StaleBoard::task(11, Status::InProgress)],
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err: false,
    });
    // Агент волны: task_edit(Review Analys). На свежем носителе ребро
    // In Progress → Review Analys вне канона — громкий отказ, мутации нет.
    let res = edit_status(&board, 11, Status::ReviewAnalys).await;
    assert!(
        res.is_err(),
        "нелегальная перезапись по стэйл-снапшоту должна быть громким отказом"
    );
    assert!(
        board.writes().is_empty(),
        "мутации не должно быть: {:?}",
        board.writes()
    );
}

#[tokio::test]
async fn legal_transition_on_fresh_status_writes() {
    let board = Arc::new(StaleBoard {
        snapshot: vec![StaleBoard::task(11, Status::Analys)],
        carrier: vec![StaleBoard::task(11, Status::Analys)],
        cached: vec![StaleBoard::task(11, Status::Analys)],
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err: false,
    });
    edit_status(&board, 11, Status::ReviewAnalys)
        .await
        .expect("ребро Analys → Review Analys легально");
    assert_eq!(board.writes(), vec![(11, Status::ReviewAnalys)]);
}

#[tokio::test]
async fn dev_sends_to_testing_from_in_progress() {
    // Прямая отправка на тест (#1349): дев-агент из In Progress ставит
    // «Тестирование» — легальное ребро канона, гард пропускает, запись
    // происходит; до #1349 гард резал ребро отказом «вне канона».
    let board = Arc::new(StaleBoard {
        snapshot: vec![StaleBoard::task(11, Status::InProgress)],
        carrier: vec![StaleBoard::task(11, Status::InProgress)],
        cached: vec![StaleBoard::task(11, Status::InProgress)],
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err: false,
    });
    edit_status(&board, 11, Status::Testing)
        .await
        .expect("ребро In Progress → Testing легально (прямая отправка на тест)");
    assert_eq!(board.writes(), vec![(11, Status::Testing)]);
}

#[tokio::test]
async fn direct_row_finishes_to_review() {
    // #1357: direct-строка финализируется агентом сам — In Progress →
    // Review с флагом Direct=on на носителе; мутация происходит.
    let board = Arc::new(StaleBoard {
        snapshot: vec![StaleBoard::task(11, Status::InProgress)],
        carrier: vec![StaleBoard::task(11, Status::InProgress)],
        cached: vec![StaleBoard::task(11, Status::InProgress)],
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err: false,
    });
    writer_with(board.clone(), Arc::new(DirectFields))
        .edit(
            "uwuwu",
            11,
            TaskPatch {
                status: Some(Status::UserReview),
                ..Default::default()
            },
        )
        .await
        .expect("direct-ребро In Progress → Review открыто флагом");
    assert_eq!(board.writes(), vec![(11, Status::UserReview)]);
}

#[tokio::test]
async fn ordinary_row_cannot_skip_to_review() {
    // Без флага direct ребро In Progress → Review вне канона — «Ревью
    // результата»/«Тестирование» обязательны (регресс-пин канона).
    let board = Arc::new(StaleBoard {
        snapshot: vec![StaleBoard::task(11, Status::InProgress)],
        carrier: vec![StaleBoard::task(11, Status::InProgress)],
        cached: vec![StaleBoard::task(11, Status::InProgress)],
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err: false,
    });
    let res = writer_with(board.clone(), Arc::new(FilledFields))
        .edit(
            "uwuwu",
            11,
            TaskPatch {
                status: Some(Status::UserReview),
                ..Default::default()
            },
        )
        .await;
    assert!(res.is_err(), "без direct-флага ребро закрыто");
    assert!(
        board.writes().is_empty(),
        "мутации не должно быть: {:?}",
        board.writes()
    );
}

#[tokio::test]
async fn fact_track_row_finishes_to_review() {
    // #1631: fact_track-строка после код-ревью идёт сразу на приёмку —
    // ReviewResult → Review с флагом FactTrack=on на носителе.
    let board = Arc::new(StaleBoard {
        snapshot: vec![StaleBoard::task(11, Status::ReviewResult)],
        carrier: vec![StaleBoard::task(11, Status::ReviewResult)],
        cached: vec![StaleBoard::task(11, Status::ReviewResult)],
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err: false,
    });
    writer_with(board.clone(), Arc::new(FactTrackFields))
        .edit(
            "uwuwu",
            11,
            TaskPatch {
                status: Some(Status::UserReview),
                verdict: Some(ReviewVerdict::Approve),
                ..Default::default()
            },
        )
        .await
        .expect("fact_track-ребро ReviewResult → Review открыто флагом и вердиктом (#2279)");
    assert_eq!(board.writes(), vec![(11, Status::UserReview)]);
}

#[tokio::test]
async fn fact_track_testing_refusal_names_the_recipe_per_edge() {
    // #1933: у fact_track-строки тест-контур закрыт, и отказ называет
    // рецепт своего ребра — иначе агент пробует то же ребро снова.
    let cases = [
        (
            Status::ReviewResult,
            "clean approve goes to Review (Result review → Review)",
        ),
        (
            Status::InProgress,
            "the next stage is Result review; the jump to Review is direct-only",
        ),
    ];
    for (from, recipe) in cases {
        let board = Arc::new(StaleBoard {
            snapshot: vec![StaleBoard::task(11, from)],
            carrier: vec![StaleBoard::task(11, from)],
            cached: vec![StaleBoard::task(11, from)],
            writes: Mutex::new(vec![]),
            fresh_reads: Mutex::new(0),
            fresh_err: false,
        });
        let err = writer_with(board.clone(), Arc::new(FactTrackFields))
            .edit(
                "uwuwu",
                11,
                TaskPatch {
                    status: Some(Status::Testing),
                    ..Default::default()
                },
            )
            .await
            .expect_err("тест-контур закрыт флагом");
        let text = err.to_string();
        assert!(
            text.contains(recipe),
            "отказ {from:?} несёт рецепт ребра: {text}"
        );
    }
    // Обычная строка подсказку про укороченную глубину не получает.
    let board = Arc::new(StaleBoard {
        snapshot: vec![StaleBoard::task(11, Status::ReviewResult)],
        carrier: vec![StaleBoard::task(11, Status::ReviewResult)],
        cached: vec![StaleBoard::task(11, Status::ReviewResult)],
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err: false,
    });
    let err = writer_with(board, Arc::new(EmptyFields))
        .edit(
            "uwuwu",
            11,
            TaskPatch {
                status: Some(Status::UserReview),
                ..Default::default()
            },
        )
        .await
        .expect_err("ReviewResult → Review без флага закрыт");
    assert!(
        !err.to_string().contains("lite/fast row"),
        "обычная строка рецепта не получает: {err}"
    );
}

#[tokio::test]
async fn fact_track_row_cannot_enter_testing() {
    // #1631, негативы: тест-контур fact_track-строке закрыт — гард
    // режет и прямую отправку, и вердиктный вход; мутации нет.
    for from in [Status::InProgress, Status::ReviewResult] {
        let board = Arc::new(StaleBoard {
            snapshot: vec![StaleBoard::task(11, from)],
            carrier: vec![StaleBoard::task(11, from)],
            cached: vec![StaleBoard::task(11, from)],
            writes: Mutex::new(vec![]),
            fresh_reads: Mutex::new(0),
            fresh_err: false,
        });
        let res = writer_with(board.clone(), Arc::new(FactTrackFields))
            .edit(
                "uwuwu",
                11,
                TaskPatch {
                    status: Some(Status::Testing),
                    ..Default::default()
                },
            )
            .await;
        assert!(res.is_err(), "{from:?} → Testing закрыто флагом");
        assert!(
            board.writes().is_empty(),
            "мутации не должно быть: {:?}",
            board.writes()
        );
    }
}

#[tokio::test]
async fn ordinary_row_still_enters_testing() {
    // Без флага запреты #1631 не действуют — канон UC-01 побайтово:
    // обычная строка из ReviewResult уходит в Testing.
    let board = Arc::new(StaleBoard {
        snapshot: vec![StaleBoard::task(11, Status::ReviewResult)],
        carrier: vec![StaleBoard::task(11, Status::ReviewResult)],
        cached: vec![StaleBoard::task(11, Status::ReviewResult)],
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err: false,
    });
    writer_with(board.clone(), Arc::new(FilledFields))
        .edit(
            "uwuwu",
            11,
            TaskPatch {
                status: Some(Status::Testing),
                ..Default::default()
            },
        )
        .await
        .expect("без флага ReviewResult → Testing легально");
}

#[tokio::test]
async fn row_status_absent_is_fail_closed() {
    // Строку сняли с доски: снапшот ещё знает её, носитель — нет.
    let board = Arc::new(StaleBoard {
        snapshot: vec![StaleBoard::task(11, Status::Analys)],
        carrier: vec![],
        cached: vec![],
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err: false,
    });
    let err = edit_status(&board, 11, Status::InProgress)
        .await
        .expect_err("None — fail-closed отказ");
    assert!(
        err.to_string().contains("is not on board"),
        "текст отказа: {err}"
    );
    assert!(board.writes().is_empty());
}

#[tokio::test]
async fn unparseable_carrier_status_is_fail_closed() {
    let board = Arc::new(StaleBoard {
        snapshot: vec![StaleBoard::task(11, Status::Analys)],
        carrier: vec![StaleBoard::task(11, Status::Empty)],
        cached: vec![StaleBoard::task(11, Status::Empty)],
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err: false,
    });
    let err = edit_status(&board, 11, Status::ReviewAnalys)
        .await
        .expect_err("непарсящийся статус носителя — fail-closed отказ");
    assert!(
        err.to_string().contains("is unreadable"),
        "текст отказа: {err}"
    );
    assert!(board.writes().is_empty());
}

#[tokio::test]
async fn idempotent_same_status_still_writes() {
    // from == to — легальная идемпотентная переустановка, поведение сохранено.
    let board = Arc::new(StaleBoard {
        snapshot: vec![StaleBoard::task(11, Status::InProgress)],
        carrier: vec![StaleBoard::task(11, Status::InProgress)],
        cached: vec![StaleBoard::task(11, Status::InProgress)],
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err: false,
    });
    edit_status(&board, 11, Status::InProgress)
        .await
        .expect("идемпотентная переустановка легальна");
    assert_eq!(board.writes(), vec![(11, Status::InProgress)]);
}

#[tokio::test]
async fn stale_writer_idempotent_reinstall_is_rejected_by_fresh_carrier() {
    // #1437, симптом 2 (фантомный Design): кеш-вид (wt/индекс) показывает
    // «Design», носитель живёт «Needs attention». Стейл-писец (повтор
    // старого вердикта пробуждённой сессией) зовёт task_edit(Design) —
    // гард обязан свериться со свежим носителем и отвергнуть ребро
    // Needs attention → Design, а не пропустить «переустановку»
    // Design → Design.
    let board = Arc::new(StaleBoard {
        snapshot: vec![StaleBoard::task(11, Status::Design)],
        carrier: vec![StaleBoard::task(11, Status::NeedsAttention)],
        cached: vec![StaleBoard::task(11, Status::Design)],
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err: false,
    });
    let err = edit_status(&board, 11, Status::Design)
        .await
        .expect_err("стейл-писец отвергнут свежим чтением носителя");
    assert!(
        err.to_string().contains("outside the pipeline canon"),
        "текст отказа: {err}"
    );
    assert!(
        board.writes().is_empty(),
        "мутации не должно быть: {:?}",
        board.writes()
    );
    // Один fresh-рид на вызов (Low дельта-раунда #1615): идемпотентная
    // ветка уже вернула свежий носитель — отказ по нему без второго рида.
    assert_eq!(board.fresh_reads(), 1);
}

#[tokio::test]
async fn stale_idempotent_lag_read_passes_as_legal_edge() {
    // Легальный retry после своего write-through: кеш показывает цель,
    // свежий носитель (в read-лаге) — прежний статус. Ребро
    // прежний → цель легально, повтор применяется — retry-путь
    // идемпотентных вызовов сохранён.
    let board = Arc::new(StaleBoard {
        snapshot: vec![StaleBoard::task(11, Status::InProgress)],
        carrier: vec![StaleBoard::task(11, Status::InProgress)],
        cached: vec![StaleBoard::task(11, Status::ReviewResult)],
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err: false,
    });
    edit_status(&board, 11, Status::ReviewResult)
        .await
        .expect("ребро In Progress → Ревью результата легально по свежему носителю");
    assert_eq!(board.writes(), vec![(11, Status::ReviewResult)]);
}

#[tokio::test]
async fn stale_cache_rejection_verifies_fresh_carrier_passes_legal_edge() {
    // #1615 (инстанс #1612, 25.11): wt-окно щита #1346 истекло, кеш-вид
    // (REST items-индекс, read-лаг листа минутного масштаба) всё ещё
    // отдаёт до-записный «Analys», носитель живёт «Review Analys».
    // Легальное ребро Review Analys → Todo гард отвергал по кеш-виду —
    // «Analys → Todo вне канона» дважды (T0+312с и T0+354с), прошла
    // лишь третья попытка, вердикт ревьювера висел в воздухе (прод-лог
    // Railway, раунд 1 код-ревью). Отказная ветка обязана сверить current со свежим
    // носителем (точечный GraphQL-рид #1437) и провести ребро по
    // свежему значению — инвариант #1235 на канон-пути: чтение current
    // гарда = носителю при любом возрасте последней статусной записи.
    let board = Arc::new(StaleBoard {
        snapshot: vec![StaleBoard::task(11, Status::Analys)],
        carrier: vec![StaleBoard::task(11, Status::ReviewAnalys)],
        cached: vec![StaleBoard::task(11, Status::Analys)],
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err: false,
    });
    edit_status(&board, 11, Status::Todo).await.expect(
        "ребро Review Analys → Todo легально по свежему носителю — кеш-стейл не отказывает (#1615)",
    );
    assert_eq!(board.writes(), vec![(11, Status::Todo)]);
    // Один fresh-рид: отказная сверка, кеш-вид Analys расходится с целью
    assert_eq!(board.fresh_reads(), 1);
}

#[tokio::test]
async fn unreadable_cache_view_falls_back_to_fresh_carrier() {
    // Нечитаемый кеш-вид (Low дельта-раунда #1615): свежесозданной строки
    // нет в лагающем REST-листе — row_status отвечает None, носитель
    // (GraphQL) живёт Review Analys. Прежний отказ «row #N is not on
    // board (no status on the carrier)» винил честный носитель за кеш-
    // миссу; гард различает fresh-ридом и ведёт ребро по носителю.
    let board = Arc::new(StaleBoard {
        snapshot: vec![StaleBoard::task(11, Status::Analys)],
        carrier: vec![StaleBoard::task(11, Status::ReviewAnalys)],
        cached: vec![],
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err: false,
    });
    edit_status(&board, 11, Status::Todo).await.expect(
        "ребро Review Analys → Todo проходит при нечитаемом кеш-виде — fresh решает (#1615)",
    );
    assert_eq!(board.writes(), vec![(11, Status::Todo)]);
    assert_eq!(board.fresh_reads(), 1);
}

#[tokio::test]
async fn divergent_rejection_text_names_fresh_carrier_not_cache_view() {
    // Квадрант «кеш-вид и носитель расходятся, носитель тоже запрещает»
    // (Low дельта-раунда #1615): текст отказа обязан называть свежий
    // носитель (NeedsAttention), не кеш-вид (Draft); расхождение видно
    // в событии board.guard_rejected, мутации нет.
    let board = Arc::new(StaleBoard {
        snapshot: vec![StaleBoard::task(11, Status::Draft)],
        carrier: vec![StaleBoard::task(11, Status::NeedsAttention)],
        cached: vec![StaleBoard::task(11, Status::Draft)],
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err: false,
    });
    let err = edit_status(&board, 11, Status::Design)
        .await
        .expect_err("NeedsAttention → Design запрещён носителем и кеш-видом");
    let text = err.to_string();
    assert!(
        text.contains("NeedsAttention"),
        "текст отказа по свежему носителю: {text}"
    );
    assert!(
        !text.contains("Draft"),
        "кеш-видимое значение не попадает в текст отказа: {text}"
    );
    assert!(
        board.writes().is_empty(),
        "мутации не должно быть: {:?}",
        board.writes()
    );
    assert_eq!(board.fresh_reads(), 1);
}

#[tokio::test]
async fn rejection_stands_when_fresh_carrier_confirms_stale_cache() {
    // Обратная сторона #1615: fresh-сверка подтвердила кеш-вид — носитель
    // правда в Analys, ребро Analys → Todo вне канона, отказ честный
    // (текст по свежему значению), мутации нет. Пин против обратного
    // перегиба: отказная сверка не открывает незаконные рёбра.
    let board = Arc::new(StaleBoard {
        snapshot: vec![StaleBoard::task(11, Status::Analys)],
        carrier: vec![StaleBoard::task(11, Status::Analys)],
        cached: vec![StaleBoard::task(11, Status::Analys)],
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err: false,
    });
    let err = edit_status(&board, 11, Status::Todo)
        .await
        .expect_err("Analys → Todo вне канона — отказ по согласию кеш-вида и свежего носителя");
    assert!(
        err.to_string().contains("outside the pipeline canon"),
        "текст отказа: {err}"
    );
    assert!(
        board.writes().is_empty(),
        "мутации не должно быть: {:?}",
        board.writes()
    );
}

#[tokio::test]
async fn direct_edge_on_stale_cache_reads_flag_from_fresh_carrier() {
    // Common ревью тестов #1615: на ветке «кеш-вид отстал, свежий носитель
    // разрешает» direct-флаг добывается по свежему current, не по
    // кеш-виду. Кеш показывает Todo (ребро Todo → Review закрыто),
    // носитель живёт In Progress, строка direct (Direct=on): мутант
    // «флаг по кеш-виду» отвечает ложным отказом «In Progress → Review
    // вне канона» — регресс класса инстанса #1612 на ребре финализации
    // direct-задачи. Один fresh-рид на вызов.
    let board = board(Status::Todo, Status::InProgress, Some(Status::Todo), false);
    edit_status_with(&board, Arc::new(DirectFields), Status::UserReview)
        .await
        .expect(
            "direct-ребро In Progress → Review открыто по свежему носителю — кеш-стейл не отказывает",
        );
    assert_eq!(board.writes(), vec![(11, Status::UserReview)]);
    assert_eq!(board.fresh_reads(), 1);
}

#[tokio::test]
async fn fresh_current_feeds_analys_exit_gate_not_cache_view() {
    // Common ревью тестов #1615: edit() получает fresh current из
    // guard_canon — гейт полноты #1280 решает по нему. Кеш-вид отстал
    // (показывает Analys), носитель — Review Analys, триаж-поля на
    // носителе пусты: ребро Review Analys → Todo проходит, гейт «выход
    // из Analys» не срабатывает — строка на носителе уже не в Analys.
    // Мутант «вернуть кеш-вид» запускает гейт по кеш-виду и валит
    // легальный переход требованием «fill them in».
    let board = board(
        Status::Analys,
        Status::ReviewAnalys,
        Some(Status::Analys),
        false,
    );
    edit_status_with(&board, Arc::new(EmptyFields), Status::Todo)
        .await
        .expect("ребро Review Analys → Todo проходит — гейт полноты #1280 не смотрит в кеш-вид");
    assert_eq!(board.writes(), vec![(11, Status::Todo)]);
    assert_eq!(board.fresh_reads(), 1);
}

#[tokio::test]
async fn fresh_transport_failure_on_rejection_branch_fails_closed() {
    // Отказная ветка #1615 с упавшим транспортом: кеш-вид зовёт отказ,
    // fresh-сверка падает — edit обязан отказать ГРОМКО транспортной
    // ошибкой (контракт #1235/#1236: мутация либо применяется и видна
    // следующим чтением, либо громкая ошибка), не тихим пропуском и не
    // канон-отказом по непроверенному кеш-виду. Мутации нет.
    let board = board(
        Status::Analys,
        Status::ReviewAnalys,
        Some(Status::Analys),
        true,
    );
    let text = assert_fresh_transport_fail_closed(
        &board,
        11,
        Status::Todo,
        "транспортный отказ fresh-рида — громкий fail-closed отказ edit",
    )
    .await;
    assert!(
        !text.contains("outside the pipeline canon"),
        "канон-отказ по непроверенному кеш-виду маскирует сбой носителя: {text}"
    );
}

#[tokio::test]
async fn fresh_transport_failure_on_idempotent_branch_fails_closed() {
    // Low ревью тестов #1615: идемпотентная ветка guard_current
    // (cached == target) тоже платит fresh-рид (#1437) — транспортный
    // отказ доходит до вызывающего громкой ошибкой (fail-closed
    // #1235/#1236), не превращается в «row is not on board» (вина
    // честного носителя за сбой транспорта) и не маскируется кеш-видом.
    // Мутации нет.
    let board = board(
        Status::InProgress,
        Status::InProgress,
        Some(Status::InProgress),
        true,
    );
    assert_fresh_transport_fail_closed(
        &board,
        11,
        Status::InProgress,
        "транспортный отказ fresh-рида на идемпотентной ветке — громкий fail-closed",
    )
    .await;
}

#[tokio::test]
async fn fresh_transport_failure_on_unreadable_cache_branch_fails_closed() {
    // Low ревью тестов #1615: нечитаемый кеш-вид (строки нет в лагающем
    // REST-листе) уходит в fresh-рид — транспортный отказ и здесь громкий
    // (fail-closed #1235/#1236), не «row is not on board» по кеш-миссе.
    // Мутации нет.
    let board = board(Status::Analys, Status::ReviewAnalys, None, true);
    assert_fresh_transport_fail_closed(
        &board,
        11,
        Status::Todo,
        "транспортный отказ fresh-рида на нечитаемом кеш-виде — громкий fail-closed",
    )
    .await;
}

#[tokio::test]
async fn owner_word_edge_cached_legal_carrier_needs_attention_without_answer_rejected() {
    // #2325 пин 1 (обход): кеш-вид Todo по канону пускает Todo → Design,
    // носитель живёт Needs attention — ребро без ответа владельца
    // запрещено. Гард обязан свериться с носителем на owner-word цели
    // (вариант А) и отказать до мутации по свежему значению.
    let board = board(
        Status::Todo,
        Status::NeedsAttention,
        Some(Status::Todo),
        false,
    );
    let err = edit_status_answer(&board, Status::Design, None)
        .await
        .expect_err("Needs attention → Design без owner_answer запрещён");
    let text = err.to_string();
    assert!(
        text.contains("NeedsAttention"),
        "отказ назван по свежему носителю: {text}"
    );
    assert!(
        text.contains("requires owner_answer"),
        "отказ несёт рецепт слова владельца: {text}"
    );
    // #2788: отказ несёт канон релея — сервер постит слово, пре-поста нет.
    assert!(
        text.contains("the server itself posts the reply verbatim")
            && text.contains("do not post your own copy")
            && !text.contains("fixed in the body/thread first"),
        "отказ потерял канон релея: {text}"
    );
    assert!(
        board.writes().is_empty(),
        "мутации не должно быть: {:?}",
        board.writes()
    );
    assert_eq!(board.fresh_reads(), 1);
}

#[tokio::test]
async fn owner_word_edge_cached_legal_carrier_needs_attention_with_answer_accepted() {
    // #2325 пин 2 (ответ не теряется): тот же расходящийся вид, но ответ
    // владельца передан — переход проходит по свежему носителю, и
    // квитанция НЕ метит ответ ignored.
    let board = board(
        Status::Todo,
        Status::NeedsAttention,
        Some(Status::Todo),
        false,
    );
    let receipt = edit_status_answer(&board, Status::Design, Some("владелец: ок"))
        .await
        .expect("Needs attention → Design с ответом владельца легален");
    assert!(
        !receipt.owner_answer_ignored,
        "ответ использован ребром — ignored быть не должно"
    );
    assert_eq!(board.writes(), vec![(11, Status::Design)]);
    assert_eq!(board.fresh_reads(), 1);
}

#[tokio::test]
async fn owner_word_edge_reverse_stale_with_answer_keeps_legitimate_ignored() {
    // #2325 пин 3 (обратный стейл): кеш отстаёт в Needs attention,
    // носитель уже в Todo — ребро Todo → Design легально без ответа,
    // переданный ключ честно помечается ignored (легитимный ignored
    // вне owner-word ребра уцелел).
    let board = board(
        Status::NeedsAttention,
        Status::Todo,
        Some(Status::NeedsAttention),
        false,
    );
    let receipt = edit_status_answer(&board, Status::Design, Some("владелец: ок"))
        .await
        .expect("ребро Todo → Design легально по свежему носителю");
    assert!(
        receipt.owner_answer_ignored,
        "ребро не требовало слова — ignored легитимен"
    );
    assert_eq!(board.writes(), vec![(11, Status::Design)]);
    assert_eq!(board.fresh_reads(), 1);
}

#[tokio::test]
async fn owner_word_edge_reverse_stale_to_done_with_answer_rejected() {
    // #2325 пин 4 (обратный стейл в запрет): кеш в Needs attention
    // обещает возврат с ответом, носитель в Done — исходящих рёбер нет,
    // ответ не спасает. Отказ по носителю, мутации нет, один рид.
    let board = board(
        Status::NeedsAttention,
        Status::Done,
        Some(Status::NeedsAttention),
        false,
    );
    let err = edit_status_answer(&board, Status::Design, Some("владелец: ок"))
        .await
        .expect_err("Done → Design запрещён при любом ответе");
    assert!(
        err.to_string().contains("Done"),
        "отказ назван по свежему носителю: {err}"
    );
    assert!(
        board.writes().is_empty(),
        "мутации не должно быть: {:?}",
        board.writes()
    );
    assert_eq!(board.fresh_reads(), 1);
}

/// #2608 ревью Common 2: проводка carrier_classes на входе в Design —
/// носитель с глубиной Fast (легаси-флаг) или direct получает отказ
/// канона на status-only правке в Design; полная строка проходит.
/// Мутация design_entry=false красит этот пин (классы не читаются).
#[tokio::test]
async fn design_entry_refused_for_fast_and_direct_carriers_on_write_path() {
    for fields in [
        Arc::new(FactTrackFields) as Arc<dyn IssueFieldStore>,
        Arc::new(DirectFields) as Arc<dyn IssueFieldStore>,
    ] {
        let board = board(Status::Todo, Status::Todo, Some(Status::Todo), false);
        let err = writer_with(board.clone(), fields)
            .edit(
                "uwuwu",
                11,
                TaskPatch {
                    status: Some(Status::Design),
                    ..Default::default()
                },
            )
            .await
            .expect_err("вход в Design классу строки запрещён");
        assert!(
            err.to_string().contains("outside the pipeline canon"),
            "отказ канона: {err}"
        );
        assert!(
            board.writes().is_empty(),
            "мутации нет: {:?}",
            board.writes()
        );
    }
    let board = board(Status::Todo, Status::Todo, Some(Status::Todo), false);
    writer_with(board.clone(), Arc::new(FilledFields))
        .edit(
            "uwuwu",
            11,
            TaskPatch {
                status: Some(Status::Design),
                ..Default::default()
            },
        )
        .await
        .expect("полная строка в Design проходит");
    assert_eq!(board.writes(), vec![(11, Status::Design)]);
}

#[tokio::test]
async fn draft_promotion_edge_stale_cache_requires_answer() {
    // #2608: подъём драфта в Todo/InProgress отменён — Draft→Todo
    // запрещён всегда (с ответом и без), Draft→Analys — база без
    // слова владельца. Кеш показывает Review Analys, носитель Draft:
    // вердикт по свежему носителю, мутации при отказе нет.
    let rejected = board(
        Status::ReviewAnalys,
        Status::Draft,
        Some(Status::ReviewAnalys),
        false,
    );
    let err = edit_status_answer(&rejected, Status::Todo, Some("владелец: в пайп"))
        .await
        .expect_err("Draft → Todo запрещён при любом ответе (#2608)");
    let text = err.to_string();
    assert!(
        text.contains("Draft"),
        "отказ назван по свежему носителю: {text}"
    );
    assert!(rejected.writes().is_empty());
    assert_eq!(rejected.fresh_reads(), 1);

    let accepted = board(
        Status::ReviewAnalys,
        Status::Draft,
        Some(Status::ReviewAnalys),
        false,
    );
    edit_status_answer(&accepted, Status::Analys, None)
        .await
        .expect("Draft → Analys — база без слова владельца (#2608)");
    assert_eq!(accepted.writes(), vec![(11, Status::Analys)]);
    assert_eq!(accepted.fresh_reads(), 1);
}

#[tokio::test]
async fn fresh_transport_failure_on_owner_word_trigger_fails_closed() {
    // #2325 пин 6 (транспорт): owner-word цель Design без ответа платит
    // свежий рид до суждения — его сбой это громкая транспортная ошибка
    // (fail-closed), а не тихий пропуск по кеш-виду и не канон-отказ.
    let board = board(
        Status::Todo,
        Status::NeedsAttention,
        Some(Status::Todo),
        true,
    );
    let text = assert_fresh_transport_fail_closed(
        &board,
        11,
        Status::Design,
        "транспортный отказ свежего рида на owner-word триггере — громкий fail-closed",
    )
    .await;
    assert!(
        !text.contains("outside the pipeline canon"),
        "канон-отказ по непроверенному кеш-виду маскирует сбой транспорта: {text}"
    );
}

/// Квотный пин легального ребра по сошедшемуся кеш-виду (#1615, цена
/// варианта А #2325): счётчик свежих ридов — ровно `expected`. Цели
/// owner-word-способны (ReviewResult/UserReview) — гард платит один
/// точечный рид, иначе кеш-вердикт не отличает носитель Needs attention.
/// Ноль ридов уцелело только на целях вне owner-word множества
/// (Needs attention/Wait/Deleted без ответа) — пин 7 ниже. Кеш-вид и
/// носитель сходятся (wt-щит #1346 в силе), запись ровно одна.
async fn assert_cache_edge_fresh_reads(
    fields: Arc<dyn IssueFieldStore>,
    carrier: Status,
    target: Status,
    verdict: Option<ReviewVerdict>,
    expected: usize,
) -> Arc<StaleBoard> {
    let board = board(carrier, carrier, Some(carrier), false);
    writer_with(board.clone(), fields)
        .edit(
            "uwuwu",
            11,
            TaskPatch {
                status: Some(target),
                verdict,
                ..Default::default()
            },
        )
        .await
        .expect("легальное ребро по сошедшемуся виду проходит");
    assert_eq!(board.writes(), vec![(11, target)]);
    assert_eq!(
        board.fresh_reads(),
        expected,
        "число свежих ридов на легальном переходе"
    );
    board
}

#[tokio::test]
async fn ordinary_cache_edge_spends_one_fresh_read() {
    // Обычная строка, самый частый переход конвейера (дев сдал работу —
    // In Progress → Ревью результата): цель owner-word-способна, гард
    // платит ровно один fresh-рид (#2325 вариант А вместо нуля #1615).
    assert_cache_edge_fresh_reads(
        Arc::new(FilledFields),
        Status::InProgress,
        Status::ReviewResult,
        None,
        1,
    )
    .await;
}

#[tokio::test]
async fn direct_cache_edge_spends_one_fresh_read() {
    // direct-строка (#1357), финализация (In Progress → Review, ребро
    // открыто только флагом Direct=on): цель owner-word-способна —
    // ровно один fresh-рид, флаг читается по свежему current.
    assert_cache_edge_fresh_reads(
        Arc::new(DirectFields),
        Status::InProgress,
        Status::UserReview,
        None,
        1,
    )
    .await;
}

#[tokio::test]
async fn fact_track_cache_edge_spends_one_fresh_read() {
    // fact_track-строка (#1631), финализация (ReviewResult → Review,
    // ребро открыто только флагом FactTrack=on): зеркальный direct-пину —
    // ровно один fresh-рид на owner-word цели; гейт #2279 требует
    // verdict: approve в том же вызове.
    assert_cache_edge_fresh_reads(
        Arc::new(FactTrackFields),
        Status::ReviewResult,
        Status::UserReview,
        Some(ReviewVerdict::Approve),
        1,
    )
    .await;
}

/// Вердиктный гейт короткой глубины (#2279, профилактика #1998):
/// ребро ReviewResult → Review на lite/fast доменом открыто, но Review
/// ставит ревьюер результатом раунда — без `verdict: approve` в том же
/// вызове write-path отказывает на обеих ветках guard_current:
/// свежей (кеш-вид = target или отсутствует) и кеш-ветке, включая
/// stale-cache подветку со свежей сверкой. Мутации при отказе нет.
#[tokio::test]
async fn short_row_review_without_approve_is_refused_on_all_guard_branches() {
    // (носитель, кеш-вид): свежая ветка — кеша нет (None) и кеш = target;
    // кеш-ветка — кеш = ReviewResult; stale-cache — кеш отстаёт
    // (InProgress), носитель живёт ReviewResult.
    let branches: [(Status, Option<Status>); 4] = [
        (Status::ReviewResult, None),
        (Status::ReviewResult, Some(Status::UserReview)),
        (Status::ReviewResult, Some(Status::ReviewResult)),
        (Status::ReviewResult, Some(Status::InProgress)),
    ];
    for (carrier, cached) in branches {
        for verdict in [None, Some(ReviewVerdict::RequestChanges)] {
            let b = board(carrier, carrier, cached, false);
            let err = writer_with(b.clone(), Arc::new(FactTrackFields))
                .edit(
                    "uwuwu",
                    11,
                    TaskPatch {
                        status: Some(Status::UserReview),
                        verdict,
                        ..Default::default()
                    },
                )
                .await
                .expect_err("без approve короткая строка в Review не уходит (#2279)");
            let text = err.to_string();
            assert!(
                text.contains("requires verdict: approve"),
                "отказ называет рецепт (кеш {cached:?}, вердикт {verdict:?}): {text}"
            );
            assert!(
                b.writes().is_empty(),
                "мутации нет (кеш {cached:?}, вердикт {verdict:?}): {:?}",
                b.writes()
            );
        }
    }
}

/// Позитив гейта #2279: `verdict: approve` в том же вызове открывает
/// ребро на свежей и кеш-ветках (stale-cache сверка — с approve).
#[tokio::test]
async fn short_row_review_with_approve_passes_on_all_guard_branches() {
    let branches: [(Status, Option<Status>); 3] = [
        (Status::ReviewResult, None),
        (Status::ReviewResult, Some(Status::ReviewResult)),
        (Status::ReviewResult, Some(Status::InProgress)),
    ];
    for (carrier, cached) in branches {
        let b = board(carrier, carrier, cached, false);
        writer_with(b.clone(), Arc::new(FactTrackFields))
            .edit(
                "uwuwu",
                11,
                TaskPatch {
                    status: Some(Status::UserReview),
                    verdict: Some(ReviewVerdict::Approve),
                    ..Default::default()
                },
            )
            .await
            .expect("approve в том же вызове открывает ребро (#2279)");
        assert_eq!(
            b.writes(),
            vec![(11, Status::UserReview)],
            "запись ровно одна (кеш {cached:?})"
        );
    }
}

/// Тестер (#2319): гейт #2279 на lite-носителе — Gherkin тела задачи
/// называет обе короткие глубины («lite или fast»); пины разработчика
/// гоняют только FactTrack-носитель (Fast). Без approve — отказ с
/// рецептом и без мутации; с approve в том же вызове — одна запись.
#[tokio::test]
async fn lite_row_review_requires_approve_verdict_in_same_call() {
    // Arrange: lite-носитель в ReviewResult, свежая ветка гарда.
    let refused = board(Status::ReviewResult, Status::ReviewResult, None, false);
    let err = writer_with(refused.clone(), Arc::new(LiteFields))
        .edit(
            "uwuwu",
            11,
            TaskPatch {
                status: Some(Status::UserReview),
                ..Default::default()
            },
        )
        .await
        .expect_err("lite-строка без вердикта в Review не уходит (#2279)");
    assert!(
        err.to_string().contains("requires verdict: approve"),
        "отказ называет рецепт: {err}"
    );
    assert!(
        refused.writes().is_empty(),
        "мутации нет: {:?}",
        refused.writes()
    );

    // Act+Assert: approve в том же вызове открывает ребро ровно одной записью.
    let passed = board(Status::ReviewResult, Status::ReviewResult, None, false);
    writer_with(passed.clone(), Arc::new(LiteFields))
        .edit(
            "uwuwu",
            11,
            TaskPatch {
                status: Some(Status::UserReview),
                verdict: Some(ReviewVerdict::Approve),
                ..Default::default()
            },
        )
        .await
        .expect("approve в том же вызове открывает ребро (#2279)");
    assert_eq!(passed.writes(), vec![(11, Status::UserReview)]);
}

/// Тестер (#2319): эффективная глубина гейта — из патча, не только с
/// носителя. Полная строка в ReviewResult одним вызовом ставит
/// depth=lite и status=Review: домен ребро открывает по новой глубине,
/// гейт обязан отказать без approve (иначе смена глубины в том же
/// патче — обход гейта); позитив с approve пинит API-тест разработчика.
#[tokio::test]
async fn review_with_depth_switched_to_short_in_same_patch_requires_approve() {
    // Arrange: полная строка (FilledFields без Depth/FactTrack) в ReviewResult.
    let refused = board(Status::ReviewResult, Status::ReviewResult, None, false);
    let err = writer_with(refused.clone(), Arc::new(FilledFields))
        .edit(
            "uwuwu",
            11,
            TaskPatch {
                status: Some(Status::UserReview),
                depth: Some(Depth::Lite),
                ..Default::default()
            },
        )
        .await
        .expect_err("depth+status одним патчем без вердикта — отказ гейта (#2279)");
    assert!(
        err.to_string().contains("requires verdict: approve"),
        "отказ называет рецепт: {err}"
    );
    assert!(
        refused.writes().is_empty(),
        "мутации нет: {:?}",
        refused.writes()
    );
    // Позитив того же патча с approve живёт на API-слое
    // (`task_edit_fast_depth_with_review_status_uses_new_value`): здесь
    // фикстура полей не персистит depth-ячейку, и подтверждение записи
    // по носителю правомерно отказывает уже после гарда.
}

#[tokio::test]
async fn answered_trigger_on_non_owner_word_target_reads_fresh_carrier() {
    // #2325 Common ревью кода: дизъюнкт «ответ передан» триггера — не
    // следствие owner-word-способности цели, а самостоятельный вход
    // варианта А. Цель Needs attention owner-word-способной не является,
    // но ответ передан: носитель Done, кеш InProgress — переход по кешу
    // легален (InProgress → Needs attention), по носителю запрещён
    // (Done без исходящих рёбер). Мутант «триггер только по цели» этот
    // пин красит: принимает по кешу и пишет запись.
    let board = board(
        Status::InProgress,
        Status::Done,
        Some(Status::InProgress),
        false,
    );
    let err = edit_status_answer(&board, Status::NeedsAttention, Some("владелец: ок"))
        .await
        .expect_err("Done → Needs attention запрещён — суждение по свежему носителю");
    assert!(
        err.to_string().contains("Done"),
        "отказ назван по свежему носителю: {err}"
    );
    assert!(
        board.writes().is_empty(),
        "мутации не должно быть: {:?}",
        board.writes()
    );
    assert_eq!(board.fresh_reads(), 1);
}

#[tokio::test]
async fn fast_path_survives_on_needs_attention_target() {
    // #2325 пин 7 (быстрый путь уцелел): цель Needs attention слова
    // владельца не требует — сошедшийся кеш-вид решает без свежего рида.
    assert_cache_edge_fresh_reads(
        Arc::new(FilledFields),
        Status::InProgress,
        Status::NeedsAttention,
        None,
        0,
    )
    .await;
}

#[tokio::test]
async fn owner_word_trigger_covers_every_resume_target() {
    // #2325 пин тестера (полнота триггера): каждая цель множества
    // `can_resume_after_answer` плюс подъём в Todo платит ровно один
    // свежий рид на расходящемся кеше без ответа, даже когда кеш-вид
    // пускает ребро. Носитель Needs attention: с #2373 выход из NA
    // форсится писателем в стадию-источник и только с ответом —
    // без ответа закрыты все выходы, включая прежние базовые рёбра
    // в Analys/InProgress. Мутант «триггер только по Design» красит
    // таблицу счётчиком ридов (0 вместо 1) и записью по кешу.
    let cases: [(Status, Status, bool); 9] = [
        (Status::Todo, Status::Analys, false),
        (Status::Analys, Status::ReviewAnalys, false),
        (Status::Todo, Status::Design, false),
        (Status::Design, Status::ReviewPlan, false),
        (Status::Todo, Status::InProgress, false),
        (Status::InProgress, Status::ReviewResult, false),
        (Status::InProgress, Status::Testing, false),
        (Status::Testing, Status::ReviewTesting, false),
        (Status::Testing, Status::UserReview, true),
    ];
    for (cached, target, accepted) in cases {
        let board = board(cached, Status::NeedsAttention, Some(cached), false);
        let result = edit_status_answer(&board, target, None).await;
        assert_eq!(
            board.fresh_reads(),
            1,
            "цель {target:?}: ровно один свежий рид на owner-word триггере"
        );
        if accepted {
            result
                .unwrap_or_else(|err| panic!("цель {target:?}: ребро по носителю легально: {err}"));
            assert_eq!(board.writes(), vec![(11, target)], "цель {target:?}");
        } else {
            assert!(result.is_err(), "цель {target:?}: отказ по носителю");
            assert!(
                board.writes().is_empty(),
                "цель {target:?}: мутации не должно быть"
            );
        }
    }
}

#[tokio::test]
async fn whitespace_answer_does_not_trigger_fresh_read_on_plain_target() {
    // #2325 пин тестера (trim-семантика триггера): пробельный ответ —
    // не ответ: на цели вне owner-word множества быстрый путь кеша
    // решает без свежего рида, как при None. Кеш пускает
    // In Progress → Needs attention, носитель Done — прежний быстрый
    // путь #1615 пишет по кешу, ключ честно помечен ignored. Мутант
    // «триггер по любому Some без trim» уходит в свежее чтение и
    // отказывает по носителю Done — пин краснеет.
    let board = board(
        Status::InProgress,
        Status::Done,
        Some(Status::InProgress),
        false,
    );
    let receipt = edit_status_answer(&board, Status::NeedsAttention, Some("   "))
        .await
        .expect("пробельный ответ триггер не взводит — быстрый путь по кешу");
    assert!(
        receipt.owner_answer_ignored,
        "пробельный ответ ребром не использован"
    );
    assert_eq!(board.writes(), vec![(11, Status::NeedsAttention)]);
    assert_eq!(board.fresh_reads(), 0);
}

#[tokio::test]
async fn fast_path_survives_on_wait_and_deleted_targets() {
    // #2325 пин тестера (выжившие быстрого пути): цель Wait слова
    // владельца не требует — сошедшийся кеш-вид решает без свежего рида.
    // #2608: вход в Wait теперь только из Todo/Draft, а удаление без
    // причины запрещено — отказная ветка платит одну свежую сверку,
    // мутации нет.
    assert_cache_edge_fresh_reads(Arc::new(FilledFields), Status::Todo, Status::Wait, None, 0)
        .await;
    let board = board(Status::Todo, Status::Todo, Some(Status::Todo), false);
    let err = edit_status_answer(&board, Status::Deleted, None)
        .await
        .expect_err("удаление без причины запрещено (#2608)");
    assert!(
        err.to_string().contains("outside the pipeline canon"),
        "{err}"
    );
    assert!(board.writes().is_empty());
    assert_eq!(board.fresh_reads(), 1);
}

/// Фикстура вердикт-тестов (#1837): строка в Result review, state с
/// журналом вердикта — write-path пишет и стирает отложенный вердикт.
fn verdict_fixture() -> (
    Arc<StaleBoard>,
    Arc<VerdictRecordingState>,
    TaskWriteUseCase,
) {
    let board = Arc::new(StaleBoard {
        snapshot: vec![StaleBoard::task(11, Status::ReviewResult)],
        carrier: vec![StaleBoard::task(11, Status::ReviewResult)],
        cached: vec![StaleBoard::task(11, Status::ReviewResult)],
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err: false,
    });
    let state = Arc::new(VerdictRecordingState::default());
    let writer = TaskWriteUseCase {
        board: board.clone(),
        fields: Arc::new(FilledFields),
        boards: vec![("uwuwu".into(), "B".into())],
        clock: Arc::new(FixedClock),
        state: state.clone(),
    };
    (board, state, writer)
}

async fn edit_verdict_status(
    writer: &TaskWriteUseCase,
    status: Option<Status>,
    verdict: Option<ReviewVerdict>,
) -> UsecaseResult<()> {
    writer
        .edit(
            "uwuwu",
            11,
            TaskPatch {
                status,
                verdict,
                ..Default::default()
            },
        )
        .await
        .map(|_| ())
}

#[tokio::test]
async fn status_edit_with_verdict_parks_it_in_state() {
    // #1837: один вызов = переход + вердикт; write-path откладывает
    // вердикт сразу после успешной записи статуса.
    let (board, state, writer) = verdict_fixture();
    edit_verdict_status(
        &writer,
        Some(Status::InProgress),
        Some(ReviewVerdict::Approve),
    )
    .await
    .expect("ReviewResult → In Progress легален");
    assert_eq!(board.writes(), vec![(11, Status::InProgress)]);
    assert_eq!(
        state.0.lock().unwrap().clone(),
        Some(ReviewVerdict::Approve),
        "вердикт отложен в state вместе со статусной записью"
    );
}

#[tokio::test]
async fn status_edit_without_verdict_clears_the_pending_one() {
    // Инвариант (#1837): отложенный вердикт всегда описывает последнюю
    // статусную запись — возврат без вердикта (дев сдал работу, владелец
    // забрал строку) стирает approve до потребления тиком.
    let (board, state, writer) = verdict_fixture();
    edit_verdict_status(
        &writer,
        Some(Status::InProgress),
        Some(ReviewVerdict::Approve),
    )
    .await
    .expect("approve-переход легален");
    edit_verdict_status(&writer, Some(Status::ReviewResult), None)
        .await
        .expect("дев сдал работу — возврат в Result review");
    assert_eq!(
        board.writes(),
        vec![(11, Status::InProgress), (11, Status::ReviewResult)]
    );
    assert_eq!(
        state.0.lock().unwrap().clone(),
        None,
        "статусная запись без вердикта стирает отложенный approve"
    );
}

#[tokio::test]
async fn fresh_verdict_overwrites_the_stale_one() {
    let (_, state, writer) = verdict_fixture();
    edit_verdict_status(
        &writer,
        Some(Status::InProgress),
        Some(ReviewVerdict::RequestChanges),
    )
    .await
    .expect("request_changes-переход легален");
    edit_verdict_status(
        &writer,
        Some(Status::InProgress),
        Some(ReviewVerdict::Approve),
    )
    .await
    .expect("Low-only approve легален");
    assert_eq!(
        state.0.lock().unwrap().clone(),
        Some(ReviewVerdict::Approve),
        "перезапись: отложенный вердикт — от последней статусной записи"
    );
}

#[tokio::test]
async fn real_verdict_transition_does_not_mark_missing_transition() {
    let (_, _, writer) = verdict_fixture();
    let receipt = writer
        .edit(
            "uwuwu",
            11,
            TaskPatch {
                status: Some(Status::InProgress),
                verdict: Some(ReviewVerdict::Approve),
                ..Default::default()
            },
        )
        .await
        .expect("ReviewResult → In Progress легален");
    assert!(
        !receipt.verdict_without_transition,
        "обычный вердикт-переход не помечается как отсутствие перехода"
    );
}

#[tokio::test]
async fn no_op_status_edit_with_verdict_marks_missing_transition() {
    // #1967: ревьюер повторно шлёт approve на тот же статус — квитанция
    // обязана назвать отсутствие перехода, а не «updated».
    let (_, _, writer) = verdict_fixture();
    let receipt = writer
        .edit(
            "uwuwu",
            11,
            TaskPatch {
                status: Some(Status::ReviewResult),
                verdict: Some(ReviewVerdict::Approve),
                ..Default::default()
            },
        )
        .await
        .expect("повторная запись того же статуса легальна");
    assert!(
        receipt.verdict_without_transition,
        "вердикт без смены статуса помечен для честной квитанции"
    );
}

#[tokio::test]
async fn non_status_edit_leaves_the_pending_verdict() {
    let (_, state, writer) = verdict_fixture();
    edit_verdict_status(
        &writer,
        Some(Status::InProgress),
        Some(ReviewVerdict::Approve),
    )
    .await
    .expect("approve-переход легален");
    edit_verdict_status(&writer, None, None)
        .await
        .expect("правка без статуса (branch/pr/priority) легальна");
    assert_eq!(
        state.0.lock().unwrap().clone(),
        Some(ReviewVerdict::Approve),
        "статусной записи не было — инвариант не трогает вердикт"
    );
}

// ── direct-флаг на существующей строке (MCP task_edit) ──

fn in_progress_board() -> Arc<StaleBoard> {
    let row = StaleBoard::task(11, Status::InProgress);
    Arc::new(StaleBoard {
        snapshot: vec![row.clone()],
        carrier: vec![row.clone()],
        cached: vec![row],
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err: false,
    })
}

/// #2270 (п. 9, недостающий пин): комбинированный патч direct + не-полная
/// глубина одной правкой на чистой полной строке отказывает до записи
/// (guard_class_pair в мастере после PR 657).
#[tokio::test]
async fn combined_direct_and_short_depth_patch_refused_on_clean_row() {
    let board = in_progress_board();
    let err = writer_with(board.clone(), Arc::new(EmptyFields))
        .edit(
            "uwuwu",
            11,
            TaskPatch {
                direct: Some(true),
                depth: Some(uwuwu_domain::Depth::Lite),
                ..Default::default()
            },
        )
        .await
        .expect_err("direct + lite одной правкой — отказ");
    assert!(
        format!("{err}").contains("mutually exclusive"),
        "отказ называет пару: {err}"
    );
    assert!(board.writes().is_empty(), "до гарда мутаций нет");
}

#[tokio::test]
async fn direct_flag_edit_refused_on_fact_track_row() {
    let board = in_progress_board();
    let err = writer_with(board.clone(), Arc::new(FactTrackFields))
        .edit(
            "uwuwu",
            11,
            TaskPatch {
                direct: Some(true),
                ..Default::default()
            },
        )
        .await
        .expect_err("классы direct и fact_track взаимоисключающи");
    assert!(
        format!("{err}").contains("mutually exclusive"),
        "отказ называет причину: {err}"
    );
    assert!(board.writes().is_empty(), "до гарда мутаций нет");
}

// ── Гард перехода в Review для no-PR строк (#2352) ──

/// Сырые значения носителя без нормализации mockhub (она отдаёт только
/// on/off и разрыв легаси-значения `true` не поймает, Common раунда
/// ревью плана #2352).
struct RawFields {
    entries: Vec<(String, String)>,
    fail: bool,
}

impl RawFields {
    fn new(entries: &[(&str, &str)]) -> Self {
        Self {
            entries: entries
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
            fail: false,
        }
    }

    fn failing() -> Self {
        Self {
            entries: vec![],
            fail: true,
        }
    }
}

#[async_trait]
impl IssueFieldStore for RawFields {
    async fn load(&self, n: u64) -> UsecaseResult<std::collections::HashMap<String, String>> {
        if self.fail {
            return Err(crate::error::UsecaseError::Board(format!(
                "fields load #{n}: HTTP 500 (fixture transport)"
            )));
        }
        Ok(self.entries.iter().cloned().collect())
    }

    async fn store(&self, _: u64, _: &[(&str, Option<String>)]) -> UsecaseResult<()> {
        Ok(())
    }
}

fn testing_board() -> Arc<StaleBoard> {
    board(
        Status::Testing,
        Status::Testing,
        Some(Status::Testing),
        false,
    )
}

fn branch_no_pr_fields(automerge: &str) -> Arc<RawFields> {
    Arc::new(RawFields::new(&[
        ("Branch", "work/task-2352"),
        (crate::naming::F_AUTOMERGE, automerge),
    ]))
}

async fn edit_patch_with(
    board: &Arc<StaleBoard>,
    fields: Arc<dyn IssueFieldStore>,
    patch: TaskPatch,
) -> UsecaseResult<EditReceipt> {
    writer_with(board.clone(), fields)
        .edit("uwuwu", 11, patch)
        .await
}

fn review_patch() -> TaskPatch {
    TaskPatch {
        status: Some(Status::UserReview),
        ..Default::default()
    }
}

#[tokio::test]
async fn review_entry_refused_for_branch_without_pr_under_automerge() {
    // Ядро #2352: ветка есть, PR по постановке нет, automerge включён —
    // переход в Review отказывается с рецептом до любой записи; легаси-
    // значение carrier `true` судится как `on` (зеркало hub.rs:1076).
    for carrier_automerge in ["on", "true"] {
        let board = testing_board();
        let err = edit_patch_with(
            &board,
            branch_no_pr_fields(carrier_automerge),
            review_patch(),
        )
        .await
        .expect_err("no-PR строка под automerge в Review не пускается");
        let text = err.to_string();
        assert!(text.contains("#2352"), "отказ именует строку: {text}");
        assert!(
            text.contains("automerge: false"),
            "отказ несёт рецепт automerge: {text}"
        );
        assert!(
            text.contains("PR cell"),
            "отказ несёт рецепт PR-ячейки: {text}"
        );
        assert!(
            text.contains("wiki"),
            "отказ несёт рецепт docs-only wiki-URL: {text}"
        );
        assert!(
            board.writes().is_empty(),
            "отказ атомарен — ни статус, ни поля не записаны: {:?}",
            board.writes()
        );
    }
}

#[tokio::test]
async fn review_entry_allowed_configurations_pass() {
    // Обратная сторона таблицы #2352: демон такие строки не пробует —
    // гард обязан пропускать (automerge off; PR-форма; wiki-URL;
    // ветки нет при включённом automerge).
    let cases: Vec<Arc<RawFields>> = vec![
        branch_no_pr_fields("off"),
        Arc::new(RawFields::new(&[
            ("Branch", "work/task-2352"),
            ("PR", "https://github.com/o/r/pull/7"),
            (crate::naming::F_AUTOMERGE, "on"),
        ])),
        Arc::new(RawFields::new(&[
            ("Branch", "work/task-2352"),
            ("PR", "https://github.com/o/r/wiki/a"),
            (crate::naming::F_AUTOMERGE, "on"),
        ])),
    ];
    for fields in cases {
        let board = testing_board();
        edit_patch_with(&board, fields, review_patch())
            .await
            .expect("конфигурация вне ядра #2352 в Review проходит");
        assert_eq!(board.writes(), vec![(11, Status::UserReview)]);
    }
    // #2422: automerge включён, ветки и PR нет — теперь тоже отказ
    // (слово владельца: без явного PR в Review нельзя).
    let board = testing_board();
    let err = edit_patch_with(
        &board,
        Arc::new(RawFields::new(&[(crate::naming::F_AUTOMERGE, "on")])),
        review_patch(),
    )
    .await
    .expect_err("automerge без PR и ветки в Review не пускается (#2422)");
    assert!(err.to_string().contains("PR cell"), "{err}");
    assert!(
        board.writes().is_empty(),
        "отказ атомарен: {:?}",
        board.writes()
    );
}

#[tokio::test]
async fn review_entry_composite_patch_disabling_automerge_passes() {
    // Составной патч одним вызовом судится по effective-значениям:
    // осознанное `automerge: false` в том же вызове — легальный выход.
    let board = testing_board();
    let patch = TaskPatch {
        automerge: Some(false),
        ..review_patch()
    };
    edit_patch_with(&board, branch_no_pr_fields("on"), patch)
        .await
        .expect("составное отключение automerge пропускает переход");
    assert_eq!(board.writes(), vec![(11, Status::UserReview)]);
}

#[tokio::test]
async fn review_entry_composite_patch_filling_pr_passes() {
    // Составной патч с PR-URL в том же вызове закрывает ядро #2352.
    // Носитель фейка предсодержит пост-записный PR — контрольное
    // чтение верификации (#1331) видит его через read_issue.
    let url = "https://github.com/o/r/pull/7";
    let mut carrier_task = StaleBoard::task(11, Status::Testing);
    let mut fields = TaskFields::default();
    fields.set_branch(BranchName::parse("work/task-2352").unwrap());
    fields.open_pr(PrUrl::parse(url).unwrap()).unwrap();
    carrier_task.apply_fields(fields);
    carrier_task.set_automerge(true);
    let plain = StaleBoard::task(11, Status::Testing);
    let board = Arc::new(StaleBoard {
        snapshot: vec![plain.clone()],
        carrier: vec![carrier_task],
        cached: vec![plain],
        writes: Mutex::new(vec![]),
        fresh_reads: Mutex::new(0),
        fresh_err: false,
    });
    let patch = TaskPatch {
        pr: Some(url.to_string()),
        ..review_patch()
    };
    edit_patch_with(&board, branch_no_pr_fields("on"), patch)
        .await
        .expect("составное заполнение PR-ячейки пропускает переход");
    assert_eq!(board.writes(), vec![(11, Status::UserReview)]);
}

#[tokio::test]
async fn review_entry_composite_patch_adding_branch_refused() {
    // Effective-ветка из патча при пустой PR-ячейке и automerge on —
    // тот же отказ, ни статус, ни поля не записаны.
    let board = testing_board();
    let fields: Arc<RawFields> = Arc::new(RawFields::new(&[(crate::naming::F_AUTOMERGE, "on")]));
    let patch = TaskPatch {
        branch: Some("work/task-2352".to_string()),
        ..review_patch()
    };
    let err = edit_patch_with(&board, fields, patch)
        .await
        .expect_err("effective-ветка без PR под automerge отказываются");
    assert!(
        err.to_string().contains("#2352"),
        "отказ именует строку: {err}"
    );
    assert!(
        board.writes().is_empty(),
        "отказ атомарен: {:?}",
        board.writes()
    );
}

#[tokio::test]
async fn review_entry_idempotent_reinstall_not_judged() {
    // Строка уже стоит в Review — переустановка не переход, гард не
    // судит (легаси-остаток виден демону, не финишному гейту).
    let board = board(
        Status::UserReview,
        Status::UserReview,
        Some(Status::UserReview),
        false,
    );
    edit_patch_with(&board, branch_no_pr_fields("on"), review_patch())
        .await
        .expect("идемпотентное Review → Review не судится");
    assert_eq!(board.writes(), vec![(11, Status::UserReview)]);
}

#[tokio::test]
async fn review_entry_invalid_patch_pr_refused_with_field_phase_text() {
    // Непарсящийся патч-PR на переходе в Review — отказ формулировкой
    // полевой фазы («not an http(s) URL»), до записи статуса.
    let board = testing_board();
    let patch = TaskPatch {
        pr: Some("ftp://github.com/o/r/pull/7".to_string()),
        ..review_patch()
    };
    let err = edit_patch_with(&board, branch_no_pr_fields("on"), patch)
        .await
        .expect_err("мусорный PR патча отказываются на переходе в Review");
    let text = err.to_string();
    assert!(
        text.contains("is not an http(s) URL"),
        "текст полевой фазы: {text}"
    );
    assert!(board.writes().is_empty(), "до записи: {:?}", board.writes());
}

#[tokio::test]
async fn review_entry_unreadable_carrier_fields_fails_closed() {
    // Чтение носителя упало — fail-closed явной ошибкой чтения носителя,
    // НЕ рецептом про PR и не тихим пропуском.
    let board = testing_board();
    let err = edit_patch_with(&board, Arc::new(RawFields::failing()), review_patch())
        .await
        .expect_err("нечитаемый носитель — fail-closed отказ");
    let text = err.to_string();
    assert!(
        text.contains("review-entry fields unreadable"),
        "ошибка чтения названа честно: {text}"
    );
    assert!(
        !text.contains("#2352"),
        "транспорт не маскируется рецептом PR: {text}"
    );
    assert!(board.writes().is_empty(), "до записи: {:?}", board.writes());
}

#[tokio::test]
async fn review_entry_direct_edge_refused_for_branch_without_pr() {
    // Ребро direct (In Progress → Review): carrier_classes уже читал
    // поля — гард судит ту же карту, ветка без PR под automerge
    // отказываются и на этом ребре (#1357-конфигурация).
    let board = in_progress_board();
    let fields: Arc<RawFields> = Arc::new(RawFields::new(&[
        ("Branch", "work/task-2352"),
        (crate::naming::F_AUTOMERGE, "on"),
        (crate::naming::F_DIRECT, "on"),
    ]));
    let err = edit_patch_with(&board, fields, review_patch())
        .await
        .expect_err("direct-финиш no-PR строки под automerge отказывается");
    assert!(
        err.to_string().contains("#2352"),
        "отказ именует строку: {err}"
    );
    assert!(board.writes().is_empty(), "до записи: {:?}", board.writes());
}

#[tokio::test]
async fn review_entry_refused_when_carrier_branch_is_unparseable_and_no_pr() {
    // Ветка носителя непарсящаяся = её нет (как обогащение демона), но
    // с #2422 automerge без PR в Review не пускает в любом случае —
    // отказ по PR-ячейке, не по ветке.
    let board = testing_board();
    let fields: Arc<RawFields> = Arc::new(RawFields::new(&[
        ("Branch", "not a branch!!"),
        (crate::naming::F_AUTOMERGE, "on"),
    ]));
    let err = edit_patch_with(&board, fields, review_patch())
        .await
        .expect_err("automerge без PR отказывается и при мусорной ветке");
    assert!(err.to_string().contains("PR cell"), "{err}");
    assert!(
        board.writes().is_empty(),
        "отказ атомарен: {:?}",
        board.writes()
    );
}

#[tokio::test]
async fn review_entry_refused_when_carrier_pr_is_unparseable() {
    // Low ревью результата #2352: мусорный PR носителя при валидной
    // ветке трактуется как пустой PR — демон такого кандидата пробует
    // веточной пробой, гард обязан отказать тем же рецептом.
    let board = testing_board();
    let fields: Arc<RawFields> = Arc::new(RawFields::new(&[
        ("Branch", "work/task-2352"),
        ("PR", "ftp://github.com/o/r/pull/7"),
        (crate::naming::F_AUTOMERGE, "on"),
    ]));
    let err = edit_patch_with(&board, fields, review_patch())
        .await
        .expect_err("непарсящийся PR носителя = пустой PR — отказ ядра");
    assert!(
        err.to_string().contains("#2352"),
        "отказ именует строку: {err}"
    );
    assert!(board.writes().is_empty(), "до записи: {:?}", board.writes());
}

#[tokio::test]
async fn review_entry_invalid_patch_branch_refused_with_field_phase_text() {
    // Low ревью результата #2352: непарсящийся патч ветки на переходе в
    // Review — отказ формулировкой полевой фазы, симметрично патчу PR.
    let board = testing_board();
    let patch = TaskPatch {
        branch: Some("bad branch".to_string()),
        ..review_patch()
    };
    let err = edit_patch_with(&board, branch_no_pr_fields("on"), patch)
        .await
        .expect_err("мусорная ветка патча отказывается на переходе в Review");
    let text = err.to_string();
    assert!(
        text.contains("branch «bad branch» is invalid (spaces/glob characters)"),
        "текст полевой фазы: {text}"
    );
    assert!(board.writes().is_empty(), "до записи: {:?}", board.writes());
}

#[tokio::test]
async fn review_entry_refused_on_testing_review_edge() {
    // Ребро ReviewTesting → Review идёт тем же свежим путём канона —
    // пин Low ревью результата #2352 на второй финишной кромке.
    let board = board(
        Status::ReviewTesting,
        Status::ReviewTesting,
        Some(Status::ReviewTesting),
        false,
    );
    let err = edit_patch_with(&board, branch_no_pr_fields("on"), review_patch())
        .await
        .expect_err("no-PR строка под automerge с ReviewTesting отказывается");
    assert!(
        err.to_string().contains("#2352"),
        "отказ именует строку: {err}"
    );
    assert!(board.writes().is_empty(), "до записи: {:?}", board.writes());
}

/// Тестер #2352: составной патч одним вызовом с включением automerge —
/// effective-значение из патча сильнее носителя off: ветка без PR под
/// вновь включённым automerge в Review не пускается (таблица случаев).
#[tokio::test]
async fn review_entry_composite_patch_enabling_automerge_refused() {
    let board = testing_board();
    let patch = TaskPatch {
        automerge: Some(true),
        ..review_patch()
    };
    let err = edit_patch_with(&board, branch_no_pr_fields("off"), patch)
        .await
        .expect_err("включение automerge тем же вызовом не открывает петлю демона");
    assert!(
        err.to_string().contains("#2352"),
        "отказ именует строку: {err}"
    );
    assert!(board.writes().is_empty(), "до записи: {:?}", board.writes());
}

/// Тестер #2352: carrier automerge отсутствует — судится как off
/// (обогащение демона читает отсутствие так же), переход проходит.
#[tokio::test]
async fn review_entry_passes_when_carrier_automerge_absent() {
    let board = testing_board();
    let fields: Arc<RawFields> = Arc::new(RawFields::new(&[("Branch", "work/task-2352")]));
    edit_patch_with(&board, fields, review_patch())
        .await
        .expect("без ключа automerge строка вне ядра #2352 проходит");
    assert_eq!(board.writes(), vec![(11, Status::UserReview)]);
}

/// Тестер #2352: артефакт без ветки (PR-ячейка с wiki-URL, ветки нет) —
/// демон не кандидат (Vcs::Artifact, гейт PR-формы #1155/#1286), гард
/// пропускает под включённым automerge.
#[tokio::test]
async fn review_entry_passes_for_artifact_without_branch() {
    let board = testing_board();
    let fields: Arc<RawFields> = Arc::new(RawFields::new(&[
        ("PR", "https://github.com/o/r/wiki/a"),
        (crate::naming::F_AUTOMERGE, "on"),
    ]));
    edit_patch_with(&board, fields, review_patch())
        .await
        .expect("artifact-носитель демоном не пробуется — переход проходит");
    assert_eq!(board.writes(), vec![(11, Status::UserReview)]);
}

/// Тестер #2352: возврат из Needs attention в Review по owner_answer
/// идёт свежим путём канона — гард судит то же ядро с тем же рецептом
/// (актор не различается, особого пути владельцу нет).
#[tokio::test]
async fn review_entry_needs_attention_edge_refused_with_owner_answer() {
    let board = board(
        Status::NeedsAttention,
        Status::NeedsAttention,
        Some(Status::NeedsAttention),
        false,
    );
    let patch = TaskPatch {
        owner_answer: Some("владелец: ок".to_string()),
        ..review_patch()
    };
    let err = edit_patch_with(&board, branch_no_pr_fields("on"), patch)
        .await
        .expect_err("возврат из Needs attention в Review тем же ядром отказывается");
    assert!(
        err.to_string().contains("#2352"),
        "отказ именует строку: {err}"
    );
    assert!(board.writes().is_empty(), "до записи: {:?}", board.writes());
}

/// Тестер #2352: короткое ребро ReviewResult → Review с verdict approve
/// судит карту полей carrier_classes (depth lite + ветка без PR) —
/// гард отказывает тем же рецептом, reuse-карта не теряет ветку/automerge.
#[tokio::test]
async fn review_entry_short_edge_refused_for_branch_without_pr() {
    let board = board(
        Status::ReviewResult,
        Status::ReviewResult,
        Some(Status::ReviewResult),
        false,
    );
    let fields: Arc<RawFields> = Arc::new(RawFields::new(&[
        ("Branch", "work/task-2352"),
        (crate::naming::F_AUTOMERGE, "on"),
        (crate::naming::F_DEPTH, "lite"),
    ]));
    let patch = TaskPatch {
        verdict: Some(ReviewVerdict::Approve),
        ..review_patch()
    };
    let err = edit_patch_with(&board, fields, patch)
        .await
        .expect_err("короткое ребро с approve тем же ядром отказывается");
    assert!(
        err.to_string().contains("#2352"),
        "отказ именует строку: {err}"
    );
    assert!(board.writes().is_empty(), "до записи: {:?}", board.writes());
}
