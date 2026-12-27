//! Задачный ран дримера (#1956, заказ владельца 10.12.2026): Done-строка
//! запускает один ран по задаче; посессионный путь остаётся сессиям вне
//! задач (кроны).

use super::*;
use crate::pipeline::dreamer::{DreamerBoard, DreamerUseCase, TaskDreamerDeps};
use crate::ports::{AssistantReply, Clock, SessionInfo, TaskDreamerStore};
use uwuwu_domain::UtcMinute;
use uwuwu_domain::{Status, Task};

const ENV_ROOT: &str = "/env";
const BOARD: &str = "B";

struct TaskDreamClock(u64);
impl Clock for TaskDreamClock {
    fn utc_minute(&self) -> UtcMinute {
        UtcMinute {
            minute_of_day: 100,
            weekday: 3,
        }
    }
    fn now_ms(&self) -> u64 {
        self.0
    }
}

fn dream_board() -> DreamerBoard {
    DreamerBoard {
        project: "p".into(),
        board: BOARD.into(),
        checkout: "/tmp/checkout".into(),
        env_root: ENV_ROOT.into(),
    }
}

fn task_uc(
    state: Arc<MemState>,
    sessions: Arc<FakeSessions>,
    rows: Vec<Task>,
) -> (DreamerUseCase, Arc<FakeBoard>) {
    task_uc_at(DREAM_NOW, state, sessions, rows)
}

fn task_uc_at(
    now: u64,
    state: Arc<MemState>,
    sessions: Arc<FakeSessions>,
    rows: Vec<Task>,
) -> (DreamerUseCase, Arc<FakeBoard>) {
    // Тестовый контур сеянный по умолчанию (#2320), как dreamer_uc.
    state.mark_dreamer_sessions_seeded();
    let board = Arc::new(FakeBoard {
        rows: rows.into(),
        log: Mutex::default(),
        comments: vec![],
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let u = DreamerUseCase {
        sessions: Arc::new(SessionRouter::uniform(sessions)),
        state: state.clone(),
        clock: Arc::new(TaskDreamClock(now)),
        models: Arc::new(crate::spawn_models::models_fixture()),
        checkout: "/tmp/checkout".into(),
        cup: 7,
        peak: PeakWindow::default(),
        tasks: Some(TaskDreamerDeps {
            board: board.clone(),
            boards: vec![dream_board()],
            state: state.clone(),
        }),
    };
    (u, board)
}

fn done_row(n: u64, closed_at: u64) -> Task {
    let mut t = Task::new(n, format!("задача {n}"), Status::Done);
    t.set_closed_at(closed_at);
    t
}

/// Сессия задачи: живёт в env строки, тайтл несёт номер.
fn env_session(id: &str, number: u64) -> SessionInfo {
    SessionInfo {
        id: id.into(),
        parent_id: None,
        title: format!("#{number} 🔨 задача"),
        agent: "developer".into(),
        directory: format!("{ENV_ROOT}/{number}/repo"),
        updated_ms: DREAM_NOW - 31 * 60_000,
        outcome: "succeeded".into(),
        total_tokens: 500,
        busy: false,
    }
}

/// Сессия вне задачи (крон): мастер-чекаут, тайтл без номера.
fn cron_session(id: &str) -> SessionInfo {
    SessionInfo {
        id: id.into(),
        parent_id: None,
        title: "⏰ крон · 10.12".into(),
        agent: String::new(),
        directory: "/tmp/checkout".into(),
        updated_ms: DREAM_NOW - 31 * 60_000,
        outcome: "succeeded".into(),
        total_tokens: 400,
        busy: false,
    }
}

/// Дочерний агент крона/чата: не самостоятельный источник (#2284).
fn child_session(id: &str) -> SessionInfo {
    SessionInfo {
        parent_id: Some("ses_cron".into()),
        title: "Аудит write-path и новых модулей".into(),
        agent: "general".into(),
        ..cron_session(id)
    }
}

/// Ручной чат владельца: остаётся посессионным источником (#2284).
fn chat_session(id: &str) -> SessionInfo {
    SessionInfo {
        title: "Запуск foilcap ai-toolbox на ноутбуке".into(),
        agent: "developer".into(),
        directory: "/tmp/true-wash".into(),
        ..cron_session(id)
    }
}

#[tokio::test]
async fn done_task_spawns_one_task_run_with_its_sessions() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    let sessions = Arc::new(FakeSessions::new());
    {
        let mut x = sessions.extra.lock().unwrap();
        x.push(env_session("ses_dev", 77));
        // вторая сессия задачи: локация не сообщена, номер из тайтла
        x.push(SessionInfo {
            title: "#77 🧪 тест".into(),
            directory: String::new(),
            ..env_session("ses_test", 77)
        });
        // чужая строка не попадает в пакет
        x.push(env_session("ses_other", 78));
    }
    let closed_at = DREAM_NOW - 60_000;
    let (u, _) = task_uc(
        state.clone(),
        sessions.clone(),
        vec![done_row(77, closed_at)],
    );

    assert_eq!(
        u.tick().await.unwrap(),
        1,
        "Done-строка запускает задачный ран"
    );
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "одно дрим-действие за тик");
    assert!(prompts[0].contains("Task run: task #77"), "{prompts:?}");
    assert!(
        prompts[0].contains("uwuwu_task_get {number: 77, project: \"p\"}"),
        "промпт называет строку: {prompts:?}"
    );
    assert!(
        prompts[0].contains("ses_dev") && prompts[0].contains("ses_test"),
        "пакет задачи целиком: {prompts:?}"
    );
    assert!(
        !prompts[0].contains("ses_other"),
        "чужая строка в пакет не идёт: {prompts:?}"
    );
    drop(prompts);
    let specs = sessions.specs.lock().unwrap();
    assert_eq!(specs.len(), 1);
    assert!(specs[0].title.contains("#77"), "{:?}", specs[0].title);
    drop(specs);
    assert_eq!(
        state.task_dream(&format!("{BOARD}#77")).map(|d| d.pos),
        Some(closed_at),
        "метка Done-цикла на месте"
    );
    assert_eq!(
        state.save_count(),
        1,
        "durability (#2320): save сразу после метки задачного рана в том же тике"
    );
}

#[tokio::test]
async fn same_done_cycle_is_not_dreamed_twice() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    let closed_at = DREAM_NOW - 60_000;
    state.mark_task_dream(&format!("{BOARD}#77"), closed_at);
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(env_session("ses_dev", 77));
    let (u, _) = task_uc(state, sessions.clone(), vec![done_row(77, closed_at)]);

    assert_eq!(u.tick().await.unwrap(), 0, "повтор тика не задваивает ран");
    assert!(sessions.prompts.lock().unwrap().is_empty());
    assert!(sessions.spawned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn reopened_task_wakes_its_dreamer() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    let row = format!("{BOARD}#77");
    let first = DREAM_NOW - 120_000;
    state.mark_task_dream(&row, first);
    state.link_task_dreamer(&row, "ses_dream");
    let sessions = Arc::new(FakeSessions::new());
    {
        let mut x = sessions.extra.lock().unwrap();
        x.push(env_session("ses_dev", 77));
        x.push(fake_session(
            "ses_dream",
            "dreamer",
            "succeeded",
            9_000,
            false,
        ));
    }
    let (u, _) = task_uc(state, sessions.clone(), vec![done_row(77, first + 1000)]);

    assert_eq!(u.tick().await.unwrap(), 1, "новое закрытие — новый цикл");
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].starts_with("ses_dream|"), "{prompts:?}");
    assert!(prompts[0].contains("Repeat task run"), "{prompts:?}");
    drop(prompts);
    assert!(
        sessions.spawned.lock().unwrap().is_empty(),
        "живой носитель: wakeup, не второй спавн"
    );
}

#[tokio::test]
async fn busy_session_defers_the_task_run() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(SessionInfo {
        busy: true,
        ..env_session("ses_dev", 77)
    });
    let (u, _) = task_uc(
        state.clone(),
        sessions.clone(),
        vec![done_row(77, DREAM_NOW - 60_000)],
    );

    assert_eq!(u.tick().await.unwrap(), 0, "ход в полёте — ран отложен");
    assert!(sessions.prompts.lock().unwrap().is_empty());
    assert_eq!(
        state.task_dream(&format!("{BOARD}#77")),
        None,
        "отложенный ран не ставит метку"
    );
}

#[tokio::test]
async fn cron_session_still_dreams_per_session() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(cron_session("ses_cron"));
    let (u, _) = task_uc(state, sessions.clone(), vec![]);

    assert_eq!(u.tick().await.unwrap(), 1, "крон остаётся посессионным");
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("Post-processing"), "{prompts:?}");
}

#[tokio::test]
async fn child_session_of_a_cron_is_not_dreamed() {
    // Слово владельца 10.12: «на дочек нахуй». Дочерний агент крона — не
    // отдельный 🌙-ран; его работа входит в родителя.
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(child_session("ses_child"));
    let (u, _) = task_uc(state, sessions.clone(), vec![]);

    assert_eq!(u.tick().await.unwrap(), 0);
    assert!(sessions.prompts.lock().unwrap().is_empty());
    assert!(sessions.spawned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn manual_chat_still_dreams_per_session() {
    // Ручной чат владельца не исключаем: у него нет родителя.
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(chat_session("ses_chat"));
    let (u, _) = task_uc(state, sessions.clone(), vec![]);

    assert_eq!(u.tick().await.unwrap(), 1, "ручной чат дримится как раньше");
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("ses_chat"), "{prompts:?}");
}

#[tokio::test]
async fn stage_session_is_not_dreamed_per_session() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(env_session("ses_dev", 77));
    // строка ещё в работе: задачного рана нет, посессионного тоже
    let (u, _) = task_uc(
        state,
        sessions.clone(),
        vec![Task::new(77, "задача 77".into(), Status::InProgress)],
    );

    assert_eq!(u.tick().await.unwrap(), 0);
    assert!(sessions.prompts.lock().unwrap().is_empty());
    assert!(sessions.spawned.lock().unwrap().is_empty());
}

#[tokio::test]
async fn first_tick_seeds_existing_done_rows_without_spawning() {
    let state = Arc::new(MemState(Mutex::default()));
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(env_session("ses_dev", 77));
    let closed_at = DREAM_NOW - 3_600_000;
    let (u, _) = task_uc(
        state.clone(),
        sessions.clone(),
        vec![done_row(77, closed_at)],
    );

    assert_eq!(u.tick().await.unwrap(), 0, "seed не спавнит ретро-раны");
    assert!(sessions.prompts.lock().unwrap().is_empty());
    assert!(state.seeded(), "seed зафиксирован");
    assert_eq!(
        state.task_dream(&format!("{BOARD}#77")).map(|d| d.pos),
        Some(closed_at),
        "старая Done-строка помечена пройденной"
    );
}

#[tokio::test]
async fn prune_drops_old_marks_of_rows_gone_from_the_board() {
    // Часы за горизонтом удержания: метка ушедшей строки обязана сноситься.
    let now = 40 * 24 * 3_600_000u64;
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    let stale = now - crate::pipeline::dreamer::TASK_DREAM_RETENTION_MS - 1000;
    state.mark_task_dream(&format!("{BOARD}#1"), stale);
    state.mark_task_dream(&format!("{BOARD}#2"), now - 1000);
    let sessions = Arc::new(FakeSessions::new());
    // строка 2 жива на доске (не Done), строка 1 ушла с доски давно
    let (u, _) = task_uc_at(
        now,
        state.clone(),
        sessions,
        vec![Task::new(2, "задача 2".into(), Status::InProgress)],
    );

    assert_eq!(u.tick().await.unwrap(), 0);
    assert!(
        state.task_dream(&format!("{BOARD}#1")).is_none(),
        "метка ушедшей строки старше горизонта снесена"
    );
    assert!(
        state.task_dream(&format!("{BOARD}#2")).is_some(),
        "метка живой строки на месте"
    );
}

// Срез B (#2271, #2234): running-компакция пакета помечена последним
// сообщением журнала, поэтому held_by_unfinished_turn её не видит
// (маркер компакции поверх финального ответа). Гард ставится в
// task_held и в посессионный гард кандидата.

#[tokio::test]
async fn running_compaction_defers_the_task_run() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(env_session("ses_dev", 77));
    *sessions.compaction_ms.lock().unwrap() = Some(DREAM_NOW - 5 * 60_000);
    let (u, _) = task_uc(
        state.clone(),
        sessions.clone(),
        vec![done_row(77, DREAM_NOW - 60_000)],
    );

    assert_eq!(
        u.tick().await.unwrap(),
        0,
        "running-компакция моложе горизонта — ран отложен"
    );
    assert!(sessions.spawned.lock().unwrap().is_empty());
    assert!(sessions.prompts.lock().unwrap().is_empty());
    assert_eq!(
        state.task_dream(&format!("{BOARD}#77")),
        None,
        "отложенный ран не ставит метку"
    );
}

#[tokio::test]
async fn stale_compaction_marker_does_not_defer_the_task_run() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(env_session("ses_dev", 77));
    // Маркер старше TURN_STALE_MS (6 ч): ход оборван, пакет берётся.
    *sessions.compaction_ms.lock().unwrap() = Some(DREAM_NOW - 7 * 3_600_000);
    let (u, _) = task_uc(
        state,
        sessions.clone(),
        vec![done_row(77, DREAM_NOW - 60_000)],
    );

    assert_eq!(u.tick().await.unwrap(), 1, "просроченный маркер не держит");
    assert_eq!(sessions.spawned.lock().unwrap().len(), 1);
}

/// Срез B граница горизонта (#2271): маркер ровно в возрасте
/// TURN_STALE_MS (6 ч) — уже не «моложе горизонта», ран идёт.
#[tokio::test]
async fn compaction_marker_at_stale_horizon_does_not_defer_the_task_run() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(env_session("ses_dev", 77));
    *sessions.compaction_ms.lock().unwrap() = Some(DREAM_NOW - 6 * 3_600_000);
    let (u, _) = task_uc(
        state,
        sessions.clone(),
        vec![done_row(77, DREAM_NOW - 60_000)],
    );

    assert_eq!(
        u.tick().await.unwrap(),
        1,
        "маркер возраста горизонта не держит"
    );
    assert_eq!(sessions.spawned.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn compaction_probe_failure_is_fail_open_for_the_task_run() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(env_session("ses_dev", 77));
    sessions.compaction_fails.store(true, Ordering::SeqCst);
    let (u, _) = task_uc(
        state,
        sessions.clone(),
        vec![done_row(77, DREAM_NOW - 60_000)],
    );

    assert_eq!(
        u.tick().await.unwrap(),
        1,
        "отказ пробы компакции — fail-open, как у соседних проб"
    );
    assert_eq!(sessions.spawned.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn running_compaction_defers_the_per_session_run() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    let sessions = Arc::new(FakeSessions::new());
    sessions
        .extra
        .lock()
        .unwrap()
        .push(cron_session("ses_cron"));
    *sessions.compaction_ms.lock().unwrap() = Some(DREAM_NOW - 5 * 60_000);
    let (u, _) = task_uc(state, sessions.clone(), vec![]);

    assert_eq!(
        u.tick().await.unwrap(),
        0,
        "посессионный путь: running-компакция откладывает прогон"
    );
    assert!(sessions.spawned.lock().unwrap().is_empty());
    assert!(sessions.prompts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn done_row_with_empty_package_still_spawns_task_run() {
    // #2286/#2320: Done-строка без атрибутированных сессий получает
    // задачный ран по карточке вместо тихого закрытия меткой.
    use crate::pipeline::degraded_list_support::{has_exact_field, trap_events};

    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    let sessions = Arc::new(FakeSessions::new());
    let closed_at = DREAM_NOW - 60_000;
    let (u, _) = task_uc(
        state.clone(),
        sessions.clone(),
        vec![done_row(77, closed_at)],
    );
    let (guard, records) = trap_events();
    assert_eq!(u.tick().await.unwrap(), 1, "пустой пакет не отменяет ран");
    drop(guard);
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("Task run: task #77"), "{prompts:?}");
    assert!(
        prompts[0].contains("uwuwu_task_get {number: 77, project: \"p\"}"),
        "работа по карточке: {prompts:?}"
    );
    assert!(
        prompts[0].contains("No attributed session dumps"),
        "клауза пустого пакета: {prompts:?}"
    );
    assert!(
        !prompts[0].contains("uwuwu_session_export"),
        "дампов нет: {prompts:?}"
    );
    drop(prompts);
    assert_eq!(
        state.task_dream(&format!("{BOARD}#77")).map(|d| d.pos),
        Some(closed_at),
        "метка Done-цикла стоит как у обычного рана"
    );
    let records = records.lock().unwrap();
    assert!(
        has_exact_field(&records, "event", "dreamer.task_spawned"),
        "ран виден в логе: {records:?}"
    );
    assert!(
        has_exact_field(&records, "sessions", "0"),
        "пустой пакет назван честно: {records:?}"
    );
    assert!(
        !records.iter().any(|r| r.contains("task_no_sessions")),
        "тихого закрытия больше нет: {records:?}"
    );
}

#[tokio::test]
async fn empty_package_repeat_prompt_carries_clause() {
    // #2320: повторный пробуждённый носитель с пустым пакетом несёт
    // ту же клаузу (task_repeat_prompt).
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    let row = format!("{BOARD}#77");
    let first = DREAM_NOW - 120_000;
    state.mark_task_dream(&row, first);
    state.link_task_dreamer(&row, "ses_dream");
    let sessions = Arc::new(FakeSessions::new());
    sessions.extra.lock().unwrap().push(fake_session(
        "ses_dream",
        "dreamer",
        "succeeded",
        9_000,
        false,
    ));
    let (u, _) = task_uc(state, sessions.clone(), vec![done_row(77, first + 1000)]);
    assert_eq!(u.tick().await.unwrap(), 1, "новое закрытие — repeat-ран");
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("Repeat task run"), "{prompts:?}");
    assert!(
        prompts[0].contains("No attributed session dumps"),
        "клауза в повторном промпте: {prompts:?}"
    );
}

// Финал шага 10 (uwuwu#2826): ход носителя без финальной строки — не
// успешный ран: warn + повтор с капом; строка на месте — как раньше.

fn settled_reply(text: &str) -> AssistantReply {
    AssistantReply {
        created_ms: DREAM_NOW - 1000,
        text: text.into(),
        finished: true,
        is_latest: true,
        finish: Some("stop".into()),
        model: None,
        error: None,
    }
}

#[test]
fn final_marker_pins_step10_lines() {
    use crate::pipeline::dreamer_final::has_final_marker;
    assert!(
        !has_final_marker("Received"),
        "«Received» — не финал шага 10"
    );
    assert!(!has_final_marker(""));
    assert!(!has_final_marker("записал опыт без двоеточия"));
    assert!(has_final_marker("записал: опыт «X»"));
    assert!(has_final_marker("Записал: опыт «X»"));
    assert!(has_final_marker("окружение: чисто"));
    assert!(has_final_marker("нечего взять"));
    assert!(has_final_marker("вики недоступна: креды"));
    assert!(has_final_marker("работа выполнена\nнечего взять"));
    assert!(!has_final_marker("я записал: маркер не в начале строки"));
}

#[tokio::test]
async fn task_run_without_final_line_is_retried_then_capped() {
    use crate::pipeline::degraded_list_support::{has_exact_field, trap_events};

    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    let sessions = Arc::new(FakeSessions::new());
    // Носитель завершает ход текстом «Received» — финала шага 10 нет.
    *sessions.assistant_reply.lock().unwrap() = Some(settled_reply("Received"));
    sessions
        .extra
        .lock()
        .unwrap()
        .push(env_session("ses_dev", 77));
    let closed_at = DREAM_NOW - 60_000;
    let (u, _) = task_uc(
        state.clone(),
        sessions.clone(),
        vec![done_row(77, closed_at)],
    );

    let (guard, records) = trap_events();
    assert_eq!(u.tick().await.unwrap(), 1, "первый ран по Done-строке");
    let row = format!("{BOARD}#77");
    assert!(
        state.task_dream(&row).is_some_and(|d| d.final_pending),
        "ран запущен — финал ожидает сверки"
    );
    assert_eq!(u.tick().await.unwrap(), 1, "без финала — повторный wakeup");
    assert_eq!(u.tick().await.unwrap(), 1, "второй повтор до капа");
    assert_eq!(u.tick().await.unwrap(), 0, "кап исчерпан — действий нет");
    assert_eq!(u.tick().await.unwrap(), 0, "дальше тики пусты");
    drop(guard);

    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 3, "первый ран + два повтора: {prompts:?}");
    assert!(
        prompts[1].contains("without the mandatory final line"),
        "повтор называет причину: {prompts:?}"
    );
    assert!(
        prompts[1].contains("Received"),
        "повтор цитирует последний ответ: {prompts:?}"
    );
    drop(prompts);
    let mark = state.task_dream(&row).expect("метка на месте");
    assert!(!mark.final_pending, "после капа pending снят");
    assert_eq!(mark.no_final_retries, 2, "два повтора израсходовано");
    let records = records.lock().unwrap();
    assert!(
        has_exact_field(&records, "event", "dreamer.no_final"),
        "warn повтора в логе: {records:?}"
    );
    assert!(
        has_exact_field(&records, "event", "dreamer.no_final_exhausted"),
        "warn исчерпания капа в логе: {records:?}"
    );
}

/// #3129: терминальный usage-отказ носителя не тратит ка четвёрки
/// повторов без финала и не резолвится внутри окна лимита — после
/// «сброса» (успешный финал) ран закрывается штатно с нулём повторов.
#[tokio::test]
async fn task_run_usage_failure_retries_without_burning_cap_3129() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    let sessions = Arc::new(FakeSessions::new());
    let stale =
        DREAM_NOW - crate::pipeline::rate_limit_recovery::RATE_LIMIT_FALLBACK_TTL_MS - 60_000;
    *sessions.assistant_reply.lock().unwrap() = Some(AssistantReply {
        created_ms: stale,
        text: String::new(),
        finished: true,
        is_latest: true,
        finish: Some("error".into()),
        model: None,
        error: Some(crate::ports::TurnError {
            kind: "provider.quota".into(),
            status: Some(429),
            message: "Usage limit reached for 5 hour {\"code\":\"1308\"}".into(),
        }),
    });
    sessions
        .extra
        .lock()
        .unwrap()
        .push(env_session("ses_dev", 77));
    let closed_at = DREAM_NOW - 60_000;
    let (u, _) = task_uc(
        state.clone(),
        sessions.clone(),
        vec![done_row(77, closed_at)],
    );

    assert_eq!(u.tick().await.unwrap(), 1, "первый ран по Done-строке");
    let row = format!("{BOARD}#77");
    assert_eq!(
        u.tick().await.unwrap(),
        1,
        "usage-провал старше TTL — повтор"
    );
    assert_eq!(u.tick().await.unwrap(), 1, "ещё один usage-повтор без капа");
    {
        let mark = state.task_dream(&row).expect("метка на месте");
        assert!(mark.final_pending, "pending жив внутри окна лимита");
        assert_eq!(
            mark.no_final_retries, 0,
            "usage-повторы ка четвёрки не тратят"
        );
    }
    assert_eq!(
        sessions.prompts.lock().unwrap().len(),
        3,
        "ран + два usage-повтора: {:?}",
        sessions.prompts.lock().unwrap()
    );

    *sessions.assistant_reply.lock().unwrap() = Some(settled_reply("нечего взять"));
    assert_eq!(
        u.tick().await.unwrap(),
        0,
        "финал после сброса — действий нет"
    );
    let mark = state.task_dream(&row).expect("метка на месте");
    assert!(!mark.final_pending, "pending снят финалом");
    assert_eq!(mark.no_final_retries, 0, "кап так и не потрачен");
}

/// #3156: упавший ЧУЖОЙ исполнитель (redmi в проде) не блокирует
/// задачный ран доски живого устройства. Прежний глобальный гейт
/// неполного скана откладывал task_pass каждый тик вечно: метки
/// Done-строк не ставились, env-gc держал env по held_dream, swept=0.
#[tokio::test]
async fn task_run_proceeds_when_other_executor_down_3156() {
    use crate::pipeline::degraded_list_support::RecordingGw;

    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    state.mark_dreamer_sessions_seeded();
    let sessions = Arc::new(FakeSessions::new());
    *sessions.assistant_reply.lock().unwrap() = Some(settled_reply("нечего взять"));
    sessions
        .extra
        .lock()
        .unwrap()
        .push(env_session("ses_dev", 77));
    let board = Arc::new(FakeBoard {
        rows: Mutex::new(vec![done_row(77, DREAM_NOW - 60_000)]),
        log: Mutex::default(),
        comments: vec![],
        fields_fails: AtomicBool::new(false),
        set_session_fails: false,
        set_pr_fails: AtomicBool::new(false),
        clear_session_fails: AtomicBool::new(false),
        status_fails: AtomicBool::new(false),
        comments_fails: AtomicBool::new(false),
        comment_fails: AtomicBool::new(false),
    });
    let router = SessionRouter::new(
        "node-a",
        sessions.clone(),
        vec![("redmi".into(), RecordingGw::new(true, vec![]))],
        std::collections::HashMap::new(),
    );
    let u = DreamerUseCase {
        sessions: Arc::new(router),
        state: state.clone(),
        clock: Arc::new(TaskDreamClock(DREAM_NOW)),
        models: Arc::new(crate::spawn_models::models_fixture()),
        checkout: "/tmp/checkout".into(),
        cup: 7,
        peak: PeakWindow::default(),
        tasks: Some(TaskDreamerDeps {
            board: board.clone(),
            boards: vec![dream_board()],
            state: state.clone(),
        }),
    };

    assert_eq!(
        u.tick().await.unwrap(),
        1,
        "задачный ран идёт при падении чужого исполнителя"
    );
    assert_eq!(
        sessions.prompts.lock().unwrap().len(),
        1,
        "промпт носителя доставлен: {:?}",
        sessions.prompts.lock().unwrap()
    );
    let mark = state
        .task_dream(&format!("{BOARD}#77"))
        .expect("метка задачного рана поставлена");
    assert!(mark.final_pending, "ран запущен, финал ожидает сверки");
}

#[tokio::test]
async fn task_run_with_final_line_is_not_retried() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    let sessions = Arc::new(FakeSessions::new());
    *sessions.assistant_reply.lock().unwrap() = Some(settled_reply("нечего взять"));
    sessions
        .extra
        .lock()
        .unwrap()
        .push(env_session("ses_dev", 77));
    let closed_at = DREAM_NOW - 60_000;
    let (u, _) = task_uc(
        state.clone(),
        sessions.clone(),
        vec![done_row(77, closed_at)],
    );

    assert_eq!(u.tick().await.unwrap(), 1, "первый ран");
    assert_eq!(u.tick().await.unwrap(), 0, "финал на месте — повтора нет");
    assert_eq!(u.tick().await.unwrap(), 0);
    let prompts = sessions.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1, "один промпт за все тики: {prompts:?}");
    drop(prompts);
    let mark = state
        .task_dream(&format!("{BOARD}#77"))
        .expect("метка на месте");
    assert!(!mark.final_pending, "pending снят сверкой");
    assert_eq!(mark.no_final_retries, 0, "повторов не было");
}

#[tokio::test]
async fn session_run_without_final_line_is_retried() {
    let state = Arc::new(MemState(Mutex::default()));
    state.mark_seeded();
    let sessions = Arc::new(FakeSessions::new());
    *sessions.assistant_reply.lock().unwrap() = Some(settled_reply("Received"));
    sessions
        .extra
        .lock()
        .unwrap()
        .push(cron_session("ses_cron"));
    let (u, _) = task_uc(state.clone(), sessions.clone(), vec![]);

    assert_eq!(u.tick().await.unwrap(), 1, "посессионный ран");
    assert_eq!(
        state.dreamer_final("ses_cron"),
        (false, 0),
        "финал ожидает сверки"
    );
    assert_eq!(u.tick().await.unwrap(), 1, "без финала — повторный wakeup");
    let prompts = sessions.prompts.lock().unwrap().clone();
    assert_eq!(prompts.len(), 2, "ран + повтор: {prompts:?}");
    assert!(
        prompts[1].contains("without the mandatory final line") && prompts[1].contains("ses_cron"),
        "повтор называет сессию и причину: {prompts:?}"
    );

    // Повторный ход завершается штатной финальной строкой.
    *sessions.assistant_reply.lock().unwrap() = Some(settled_reply("нечего взять"));
    assert_eq!(u.tick().await.unwrap(), 0, "финал на месте — тик пуст");
    assert_eq!(
        state.dreamer_final("ses_cron"),
        (true, 1),
        "проверено после одного повтора"
    );
    assert_eq!(
        sessions.prompts.lock().unwrap().len(),
        2,
        "дальше промптов нет"
    );
}
