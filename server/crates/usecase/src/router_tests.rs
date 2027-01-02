//! Юнит-тесты роутера «проект → executor» на фейках гейтвея.

use crate::error::UsecaseResult;
use crate::ports::{AgentSessionGateway, AssistantReply, Liveness, SessionInfo, SessionSpec};
use crate::router::SessionRouter;
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// Фейк исполнителя: create_session метит id именем (доказательство
/// маршрута), list/export — настраиваемые сценарии.
struct FakeGw {
    name: &'static str,
    list: Option<Vec<SessionInfo>>,
    exports: HashMap<String, String>,
    /// Класс отказа экспорта отсутствующей сессии (#2496): Session —
    /// прежний; NotFound — typed dead-session; Transport — отказ связи.
    miss: MissKind,
    /// Число вызовов экспорта (#2562): пины ретрая держателя в веере
    /// утверждают счётчики, не только исход.
    calls: Arc<AtomicUsize>,
    /// Сколько предстоящих вызовов экспорта отдать транспортным
    /// отказом прежде штатной логики (#2562, скрипт флапа держателя).
    transport_fails_left: Arc<AtomicUsize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MissKind {
    Session,
    NotFound,
    Transport,
}

impl FakeGw {
    fn serving(name: &'static str, ids: &[&str]) -> Self {
        Self {
            name,
            list: Some(
                ids.iter()
                    .map(|id| SessionInfo {
                        id: (*id).to_string(),
                        parent_id: None,
                        title: String::new(),
                        agent: String::new(),
                        directory: String::new(),
                        updated_ms: 0,
                        outcome: String::new(),
                        total_tokens: 0,
                        busy: false,
                    })
                    .collect(),
            ),
            exports: ids
                .iter()
                .map(|id| ((*id).to_string(), format!("export-of-{id}")))
                .collect(),
            miss: MissKind::Session,
            calls: Arc::new(AtomicUsize::new(0)),
            transport_fails_left: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn failing(name: &'static str) -> Self {
        Self {
            name,
            list: None,
            exports: HashMap::new(),
            miss: MissKind::Session,
            calls: Arc::new(AtomicUsize::new(0)),
            transport_fails_left: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Живой список пуст, экспорт любого id — заданный класс отказа (#2496).
    fn missing(name: &'static str, miss: MissKind) -> Self {
        Self {
            name,
            list: Some(vec![]),
            exports: HashMap::new(),
            miss,
            calls: Arc::new(AtomicUsize::new(0)),
            transport_fails_left: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Держатель сессии, флапающий транспортом первые `fails` вызовов
    /// экспорта, затем отдающий штатное тело (#2562).
    fn flaky(name: &'static str, ids: &[&str], fails: usize) -> Self {
        let mut gw = Self::serving(name, ids);
        gw.transport_fails_left = Arc::new(AtomicUsize::new(fails));
        gw
    }
}

#[async_trait]
impl AgentSessionGateway for FakeGw {
    async fn create_session(&self, _spec: &SessionSpec) -> UsecaseResult<String> {
        Ok(format!("ses-on-{}", self.name))
    }
    async fn prompt(&self, _s: &str, _t: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn run_command(&self, _s: &str, _n: &str, _a: &str, _b: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn liveness(&self, _s: &str) -> Liveness {
        Liveness::Alive
    }
    async fn delete_session(&self, _s: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn last_activity_ms(&self, _s: &str) -> UsecaseResult<Option<u64>> {
        Ok(None)
    }
    async fn last_assistant_reply(&self, _s: &str) -> UsecaseResult<Option<AssistantReply>> {
        Ok(None)
    }
    async fn list_sessions(&self) -> UsecaseResult<Vec<SessionInfo>> {
        match &self.list {
            Some(list) => Ok(list.clone()),
            None => Err(crate::error::UsecaseError::Session(format!(
                "исполнитель {} недоступен",
                self.name
            ))),
        }
    }
    async fn export_session(&self, s: &str) -> UsecaseResult<String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self
            .transport_fails_left
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                if left > 0 {
                    Some(left - 1)
                } else {
                    None
                }
            })
            .is_ok()
        {
            return Err(crate::error::UsecaseError::ExecutorTransport(
                "error decoding response body".into(),
            ));
        }
        match self.exports.get(s).cloned() {
            Some(text) => Ok(text),
            None => Err(match self.miss {
                MissKind::Session => crate::error::UsecaseError::Session("нет сессии".into()),
                MissKind::NotFound => {
                    crate::error::UsecaseError::SessionNotFound(format!("export {s}: HTTP 404"))
                }
                MissKind::Transport => {
                    crate::error::UsecaseError::ExecutorTransport("соединение оборвано".into())
                }
            }),
        }
    }
}

fn gw(value: FakeGw) -> Arc<dyn AgentSessionGateway> {
    Arc::new(value)
}

#[tokio::test]
async fn project_routes_to_named_executor() {
    let router = SessionRouter::new(
        "node-a",
        gw(FakeGw::serving("node-a", &[])),
        vec![("node-b".into(), gw(FakeGw::serving("node-b", &[])))],
        HashMap::from([(
            "game-project".to_string(),
            gw(FakeGw::serving("node-b", &[])),
        )]),
    );
    let id = router
        .project("game-project")
        .create_session(&spec())
        .await
        .expect("спавн");
    assert_eq!(id, "ses-on-node-b", "проект уходит на свой исполнитель");
}

#[tokio::test]
async fn unknown_project_falls_back_to_default() {
    let router = SessionRouter::new(
        "node-a",
        gw(FakeGw::serving("node-a", &[])),
        vec![("node-b".into(), gw(FakeGw::serving("node-b", &[])))],
        HashMap::from([(
            "game-project".to_string(),
            gw(FakeGw::serving("node-b", &[])),
        )]),
    );
    let id = router
        .project("нет-такого")
        .create_session(&spec())
        .await
        .expect("спавн");
    assert_eq!(id, "ses-on-node-a");
}

#[tokio::test]
async fn reachable_union_merges_live_executors() {
    let router = SessionRouter::new(
        "node-a",
        gw(FakeGw::serving("node-a", &["ses-a"])),
        vec![("node-b".into(), gw(FakeGw::serving("node-b", &["ses-b"])))],
        HashMap::new(),
    );
    let (list, failed) = router.list_sessions_reachable().await;
    assert!(failed.is_empty(), "все живы — отказных нет");
    let mut ids: Vec<&str> = list.iter().map(|s| s.id.as_str()).collect();
    ids.sort();
    assert_eq!(ids, vec!["ses-a", "ses-b"]);
}

#[tokio::test]
async fn reachable_union_degrades_when_executor_down() {
    // Деградация по исполнителю (#1450): отказной не роняет скан — его
    // имя честно репортится, живой сохраняет полное зрение своего списка
    let router = SessionRouter::new(
        "node-a",
        gw(FakeGw::serving("node-a", &["ses-a"])),
        vec![("node-b".into(), gw(FakeGw::failing("node-b")))],
        HashMap::new(),
    );
    let (list, failed) = router.list_sessions_reachable().await;
    assert_eq!(failed, vec!["node-b".to_string()]);
    assert_eq!(
        list.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        vec!["ses-a"],
        "живой исполнитель не теряет зрение при чужом отказе"
    );
    assert_eq!(router.executors_total(), 2);
}

#[tokio::test]
async fn export_falls_over_to_other_executor() {
    let router = SessionRouter::new(
        "node-a",
        gw(FakeGw::serving("node-a", &["ses-a"])),
        vec![("node-b".into(), gw(FakeGw::serving("node-b", &["ses-b"])))],
        HashMap::new(),
    );
    let text = router
        .export_session_any("ses-b")
        .await
        .expect("fan-out находит сессию на втором исполнителе");
    assert_eq!(text, "export-of-ses-b");
}

#[tokio::test]
async fn export_fails_when_session_nowhere_found() {
    let router = SessionRouter::new(
        "node-a",
        gw(FakeGw::serving("node-a", &["ses-a"])),
        vec![("node-b".into(), gw(FakeGw::serving("node-b", &["ses-b"])))],
        HashMap::new(),
    );
    let err = router
        .export_session_any("ses_zzzzzzzz")
        .await
        .expect_err("нет нигде — Err перечисляет причины каждого исполнителя");
    let err = err.to_string();
    assert!(
        err.contains("«node-a»") && err.contains("«node-b»"),
        "{err}"
    );
}

/// #2496 срез 1 + Low ревью-раунда: весь веер ответил SessionNotFound —
/// typed возврат с прежним исполнительским агрегатом в тексте, а tracked-
/// вариант отдаёт имена снимка именно этого веера (вердикт не переснимает
/// роутер после lookup).
#[tokio::test]
async fn export_all_not_found_is_typed_session_not_found() {
    let router = two(
        FakeGw::missing("node-a", MissKind::NotFound),
        FakeGw::missing("node-b", MissKind::NotFound),
    );
    let (result, names) = router.export_session_any_tracked("ses_zzzzzzzz").await;
    let err = result.expect_err("all-404 — typed");
    assert!(
        matches!(err, crate::error::UsecaseError::SessionNotFound(_)),
        "{err:?}"
    );
    let text = err.to_string();
    assert!(
        text.contains("«node-a»") && text.contains("«node-b»"),
        "{text}"
    );
    assert_eq!(names, vec!["node-a".to_string(), "node-b".to_string()]);
    // Плоский API — та же семантика без tracked-кортежа.
    let err = router
        .export_session_any("ses_zzzzzzzz")
        .await
        .expect_err("all-404 — typed");
    assert!(
        matches!(err, crate::error::UsecaseError::SessionNotFound(_)),
        "{err:?}"
    );
}

/// #2496 Low-1: смешанный точный веер (404 + транспортный отказ) без
/// живых кандидатов префикса — прежний Session, НЕ typed: lookup и
/// вердикт по такому отказу выдумывались бы.
#[tokio::test]
async fn export_mixed_exact_fan_without_candidates_stays_session() {
    let router = two(
        FakeGw::missing("node-a", MissKind::NotFound),
        FakeGw::missing("node-b", MissKind::Transport),
    );
    let err = router
        .export_session_any("ses_zzzzzzzz")
        .await
        .expect_err("смешанный веер — отказ");
    assert!(
        matches!(err, crate::error::UsecaseError::Session(_)),
        "{err:?}"
    );
    let text = err.to_string();
    assert!(
        text.contains("«node-a»") && text.contains("«node-b»"),
        "{text}"
    );
}

/// #2496 Low-1: ноль исполнителей в снимке — прежний Session (пустой
/// веер вакуумно «весь not-found», вердикт из него выдумывать нельзя).
#[tokio::test]
async fn export_zero_executors_stays_session() {
    let source: Arc<dyn crate::ports::DeviceRouteSource> = Arc::new(FakeSource(Default::default()));
    let router = SessionRouter::dynamic(source, Arc::new(|_, _| gw(FakeGw::failing("stub"))));
    let err = router
        .export_session_any("ses_zzzzzzzz")
        .await
        .expect_err("ноль исполнителей — отказ");
    assert!(
        matches!(err, crate::error::UsecaseError::Session(_)),
        "{err:?}"
    );
}

/// #2496 срез 1: префикс разрешён в живой полный id (node-a держит его
/// в списке, экспорт — not-found), повторный веер по нему отказывает
/// с классом `b_miss` на node-b — общий вход двух пинов ниже.
async fn resolved_prefix_export_err(b_miss: MissKind) -> crate::error::UsecaseError {
    let mut a = FakeGw::serving("node-a", &["ses_aaaaaaaa111"]);
    a.exports.clear();
    a.miss = MissKind::NotFound;
    two(a, FakeGw::missing("node-b", b_miss))
        .export_session_any("ses_aaaaaaaa")
        .await
        .expect_err("повторный веер отказал")
}

/// #2496 срез 1: повторный веер по разрешённому id весь not-found —
/// typed с агрегатом полного id.
#[tokio::test]
async fn export_resolved_prefix_all_not_found_is_typed() {
    let err = resolved_prefix_export_err(MissKind::NotFound).await;
    assert!(
        matches!(err, crate::error::UsecaseError::SessionNotFound(_)),
        "{err:?}"
    );
    assert!(err.to_string().contains("ses_aaaaaaaa111"), "{err}");
}

/// #2496 срез 1: повторный веер по разрешённому id смешанный —
/// прежний Session с агрегатом полного id.
#[tokio::test]
async fn export_resolved_prefix_mixed_stays_session() {
    let err = resolved_prefix_export_err(MissKind::Transport).await;
    assert!(
        matches!(err, crate::error::UsecaseError::Session(_)),
        "{err:?}"
    );
    assert!(err.to_string().contains("ses_aaaaaaaa111"), "{err}");
}

/// #3019: отказной исполнитель и в веере, и в скане префикса — текст
/// несёт причины веера, а не только «prefix scan incomplete».
#[tokio::test]
async fn export_scan_failure_keeps_exact_fan_reasons() {
    let router = two(
        FakeGw::failing("node-a"),
        FakeGw::missing("node-b", MissKind::NotFound),
    );
    let err = router
        .export_session_any("ses_aaaaaaaa")
        .await
        .expect_err("веер и скан отказали")
        .to_string();
    assert!(
        err.contains("«node-a»") && err.contains("«node-b»"),
        "{err}"
    );
    assert!(err.contains("prefix scan"), "{err}");
    assert!(matches!(
        crate::router::with_scan_failure(
            crate::error::UsecaseError::SessionNotFound("fan".into()),
            crate::error::UsecaseError::Session("scan".into())
        ),
        crate::error::UsecaseError::Session(_)
    ));
}

fn two(a: FakeGw, b: FakeGw) -> SessionRouter {
    SessionRouter::new(
        a.name,
        gw(a),
        vec![(b.name.to_string(), gw(b))],
        HashMap::new(),
    )
}

#[tokio::test]
async fn export_resolves_unique_prefix() {
    let router = two(
        FakeGw::serving("node-a", &[]),
        FakeGw::serving("node-b", &["ses_aaaaaaaa111"]),
    );
    let by_prefix = router
        .export_session_any("ses_aaaaaaaa")
        .await
        .expect("уникальный префикс резолвится");
    assert_eq!(by_prefix, "export-of-ses_aaaaaaaa111");
    let by_full = router
        .export_session_any("ses_aaaaaaaa111")
        .await
        .expect("полный id как раньше");
    assert_eq!(by_full, by_prefix);
}

#[tokio::test]
async fn export_ambiguous_prefix_lists_candidates() {
    let router = two(
        FakeGw::serving("node-a", &["ses_aaaaaaaa111"]),
        FakeGw::serving("node-b", &["ses_aaaaaaaa222"]),
    );
    let err = router
        .export_session_any("ses_aaaaaaaa")
        .await
        .expect_err("неоднозначный префикс отказывает")
        .to_string();
    assert!(err.contains("ambiguous"), "{err}");
    assert!(err.contains("ses_aaaaaaaa111"), "{err}");
    assert!(err.contains("ses_aaaaaaaa222"), "{err}");
}

#[tokio::test]
async fn export_short_prefix_refused_without_scan() {
    let router = two(
        FakeGw::serving("node-a", &["ses_aaaaaaaa111"]),
        FakeGw::serving("node-b", &["ses_aaaaaaaa222"]),
    );
    for short in ["ses_", "ses_ab"] {
        let err = router
            .export_session_any(short)
            .await
            .expect_err("короткий префикс отказывается")
            .to_string();
        assert!(err.contains("prefix too short"), "{err}");
        assert!(!err.contains("ses_aaaaaaaa111"), "{err}");
        assert!(!err.contains("ses_aaaaaaaa222"), "{err}");
    }
}

#[tokio::test]
async fn export_prefix_dedups_across_executors() {
    let router = two(
        FakeGw::serving("node-a", &["ses_aaaaaaaa111"]),
        FakeGw::serving("node-b", &["ses_aaaaaaaa111"]),
    );
    let text = router
        .export_session_any("ses_aaaaaaaa")
        .await
        .expect("один кандидат после дедупа");
    assert_eq!(text, "export-of-ses_aaaaaaaa111");
}

#[tokio::test]
async fn export_prefix_incomplete_scan_refused() {
    let router = two(
        FakeGw::serving("node-a", &["ses_aaaaaaaa111"]),
        FakeGw::failing("node-b"),
    );
    let err = router
        .export_session_any("ses_aaaaaaaa")
        .await
        .expect_err("неполный скан не выбирает молча")
        .to_string();
    assert!(err.contains("node-b"), "{err}");
    assert!(err.contains("ses_aaaaaaaa111"), "{err}");
}

#[tokio::test]
async fn export_prefix_no_candidates_incomplete_scan_refused() {
    let router = two(FakeGw::serving("node-a", &[]), FakeGw::failing("node-b"));
    let err = router
        .export_session_any("ses_aaaaaaaa")
        .await
        .expect_err("ноль кандидатов при мёртвом исполнителе — отказ неполного скана")
        .to_string();
    assert!(err.contains("incomplete"), "{err}");
    assert!(err.contains("node-b"), "{err}");
    assert!(err.contains("(none)"), "{err}");
}

#[tokio::test]
async fn export_ambiguous_prefix_wins_over_incomplete_scan() {
    // Порядок веток: ambiguous (больше одного известного кандидата)
    // проверяется раньше неполноты скана — при перестановке проверок
    // этот пин упадёт на тексте ошибки.
    let router = SessionRouter::new(
        "node-a",
        gw(FakeGw::serving("node-a", &["ses_aaaaaaaa111"])),
        vec![
            (
                "node-b".to_string(),
                gw(FakeGw::serving("node-b", &["ses_aaaaaaaa222"])),
            ),
            ("node-c".to_string(), gw(FakeGw::failing("node-c"))),
        ],
        HashMap::new(),
    );
    let err = router
        .export_session_any("ses_aaaaaaaa")
        .await
        .expect_err("двое известных кандидатов — ambiguous, не incomplete")
        .to_string();
    assert!(err.contains("ambiguous"), "{err}");
    assert!(err.contains("ses_aaaaaaaa111"), "{err}");
    assert!(err.contains("ses_aaaaaaaa222"), "{err}");
    assert!(!err.contains("incomplete"), "{err}");
}

#[tokio::test]
async fn export_full_id_unchanged_when_list_down() {
    let mut a = FakeGw::serving("node-a", &["ses_aaaaaaaa111"]);
    a.list = None;
    let router = two(a, FakeGw::failing("node-b"));
    let text = router
        .export_session_any("ses_aaaaaaaa111")
        .await
        .expect("полный id идёт точным экспортом без скана");
    assert_eq!(text, "export-of-ses_aaaaaaaa111");
}

#[tokio::test]
async fn export_full_id_in_list_keeps_exact_error_on_incomplete_scan() {
    // Приоритет шага 5 над шагом 6: полный id найден в списке, точный
    // экспорт отказал, второй исполнитель недоступен списком — прежняя
    // ошибка точного веера, а не отказ про неполный скан.
    let mut a = FakeGw::serving("node-a", &["ses_aaaaaaaa111"]);
    a.exports.clear();
    let router = two(a, FakeGw::failing("node-b"));
    let err = router
        .export_session_any("ses_aaaaaaaa111")
        .await
        .expect_err("точный веер отказал — его ошибка и возвращается")
        .to_string();
    assert!(
        err.contains("«node-a»") && err.contains("«node-b»"),
        "{err}"
    );
    assert!(!err.contains("incomplete"), "{err}");
}

#[tokio::test]
async fn export_prefix_seven_chars_refused_at_boundary() {
    // Граница порога снизу (#2429, tester): ровно 8 символов после ses_
    // резолвится (export_resolves_unique_prefix), 7 — отказ без скана,
    // ни один id не утекает в ошибку.
    let router = two(
        FakeGw::serving("node-a", &["ses_aaaaaaa111"]),
        FakeGw::serving("node-b", &[]),
    );
    let err = router
        .export_session_any("ses_aaaaaaa")
        .await
        .expect_err("7 символов после ses_ — ниже порога")
        .to_string();
    assert!(err.contains("prefix too short"), "{err}");
    assert!(!err.contains("ses_aaaaaaa111"), "{err}");
}

#[tokio::test]
async fn export_prefix_length_counts_chars_not_bytes() {
    // Единица порога — chars (#2429, tester): 7 multibyte-символов
    // (14 байт) ниже порога, хотя байтами длина уже больше 8.
    let full = "ses_\u{00e4}\u{00e4}\u{00e4}\u{00e4}\u{00e4}\u{00e4}\u{00e4}111";
    let prefix = "ses_\u{00e4}\u{00e4}\u{00e4}\u{00e4}\u{00e4}\u{00e4}\u{00e4}";
    let router = two(
        FakeGw::serving("node-a", &[full]),
        FakeGw::serving("node-b", &[]),
    );
    let err = router
        .export_session_any(prefix)
        .await
        .expect_err("7 символов после ses_ в единицах chars — отказ")
        .to_string();
    assert!(err.contains("prefix too short"), "{err}");
    assert!(!err.contains(full), "{err}");
}

#[tokio::test]
async fn export_resolved_full_id_export_failure_is_named() {
    // Гонка скан→экспорт (#2429, tester): единственный кандидат найден,
    // но повторный экспорт по полному id отказывает везде — Err называет
    // полный id и причины по исполнителям, а не префикс и не ambiguous.
    let mut a = FakeGw::serving("node-a", &["ses_aaaaaaaa111"]);
    a.exports.clear();
    let router = two(a, FakeGw::serving("node-b", &[]));
    let err = router
        .export_session_any("ses_aaaaaaaa")
        .await
        .expect_err("повторный экспорт отказал — гонка видна, не маскируется")
        .to_string();
    assert!(err.contains("ses_aaaaaaaa111"), "{err}");
    assert!(
        err.contains("«node-a»") && err.contains("«node-b»"),
        "{err}"
    );
    assert!(
        !err.contains("ambiguous") && !err.contains("incomplete"),
        "{err}"
    );
}

#[tokio::test]
async fn export_without_ses_prefix_never_resolves() {
    // Префиксная ветка живёт только под ses_ (#2429, tester): вход без
    // префикса, совпадающий с живым id в списке, прежней ошибкой точного
    // веера отказывает и в скан-резолв не уходит.
    let router = two(
        FakeGw::serving("node-a", &["nope-12345678x"]),
        FakeGw::serving("node-b", &[]),
    );
    let err = router
        .export_session_any("nope-12345678")
        .await
        .expect_err("без ses_ префиксного резолва нет")
        .to_string();
    assert!(
        err.contains("«node-a»") && err.contains("«node-b»"),
        "{err}"
    );
    assert!(!err.contains("export-of-"), "{err}");
    assert!(!err.contains("ambiguous"), "{err}");
}

/// Фейковый источник маршрутов реестра (#2475): содержимое правится
/// между refresh — роутер обязан перечитать снимок без пересоздания.
struct FakeSource(std::sync::Mutex<Vec<crate::ports::DeviceRoute>>);

#[async_trait::async_trait]
impl crate::ports::DeviceRouteSource for FakeSource {
    async fn device_routes(&self) -> UsecaseResult<Vec<crate::ports::DeviceRoute>> {
        Ok(self.0.lock().expect("fake source").clone())
    }
}

fn route(
    name: &str,
    url: &str,
    is_default: bool,
    enabled: bool,
    projects: &[&str],
) -> crate::ports::DeviceRoute {
    crate::ports::DeviceRoute {
        name: name.to_string(),
        url: url.to_string(),
        is_default,
        enabled,
        projects: projects.iter().map(|p| p.to_string()).collect(),
    }
}

fn dynamic_router(
    routes: Vec<crate::ports::DeviceRoute>,
    factory_calls: Arc<std::sync::atomic::AtomicUsize>,
) -> (SessionRouter, Arc<FakeSource>) {
    let source = Arc::new(FakeSource(std::sync::Mutex::new(routes)));
    let factory: crate::router::GatewayFactory =
        Arc::new(move |name: &str, _url: &str| -> crate::router::Gateway {
            factory_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let label: &'static str = match name {
                "node-a" => "node-a",
                _ => "node-b",
            };
            gw(FakeGw::serving(label, &[]))
        });
    (SessionRouter::dynamic(source.clone(), factory), source)
}

#[tokio::test]
async fn dynamic_router_routes_by_registry_and_reuses_gateway_until_url_changes() {
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (router, source) = dynamic_router(
        vec![
            route("node-a", "http://a", true, true, &[]),
            route("node-b", "http://b", false, true, &["game-project"]),
        ],
        calls.clone(),
    );
    router.refresh().await.expect("refresh");
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(router.project_executor_name("game-project"), "node-b");
    assert_eq!(router.project_executor_name("uwuwu"), "node-a");
    let id = router
        .project("game-project")
        .create_session(&spec())
        .await
        .expect("spawn на привязанное устройство");
    assert_eq!(id, "ses-on-node-b");

    // Тот же url — гейтвеи переиспользуются (фабрика молчит).
    router.refresh().await.expect("refresh без изменений");
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);

    // Смена url — гейтвей node-b пересобирается, node-a не тронут.
    {
        let mut routes = source.0.lock().expect("fake source");
        routes[1].url = "http://b2".to_string();
    }
    router.refresh().await.expect("refresh со сменой url");
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 3);
}

#[tokio::test]
async fn dynamic_router_bound_disabled_device_fails_loudly_without_fallback() {
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (router, source) = dynamic_router(
        vec![
            route("node-a", "http://a", true, true, &[]),
            route("node-b", "http://b", false, true, &["game-project"]),
        ],
        calls,
    );
    router.refresh().await.expect("refresh");
    {
        let mut routes = source.0.lock().expect("fake source");
        routes[1].enabled = false;
    }
    router
        .refresh()
        .await
        .expect("refresh с выключенным устройством");
    assert_eq!(router.project_executor_name("game-project"), "node-b");
    let err = router
        .project("game-project")
        .create_session(&spec())
        .await
        .expect_err("привязанный проект на выключенное устройство не спавнится");
    let text = err.to_string();
    assert!(
        text.contains("node-b") && text.contains("game-project"),
        "ошибка называет проект и устройство: {text}"
    );
    // Дефолт при этом жив.
    let id = router
        .project("uwuwu")
        .create_session(&spec())
        .await
        .expect("дефолт работает");
    assert_eq!(id, "ses-on-node-a");
}

/// Нет usable-дефолта (#2475 ревью): непривязанный проект получает
/// громкую заглушку, а не молча первое устройство; привязанный — жив.
#[tokio::test]
async fn dynamic_router_without_usable_default_fails_loudly() {
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (router, _source) = dynamic_router(
        vec![
            route("node-a", "http://a", false, true, &[]),
            route("node-b", "http://b", true, true, &["game-project"]),
        ],
        calls,
    );
    router.refresh().await.expect("refresh");
    // node-b — дефолт и включён: сначала снимаем его доступность через
    // второй refresh с пустым url дефолта в свежем роутере ниже.
    let id = router
        .project("uwuwu")
        .create_session(&spec())
        .await
        .expect("дефолт node-b работает");
    assert_eq!(id, "ses-on-node-b");

    let calls2 = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (router2, _s2) = dynamic_router(
        vec![
            route("node-a", "http://a", false, true, &[]),
            route("node-b", "", true, true, &["game-project"]),
        ],
        calls2,
    );
    router2.refresh().await.expect("refresh без usable-дефолта");
    let err = router2
        .project("uwuwu")
        .create_session(&spec())
        .await
        .expect_err("без дефолта непривязанный проект не спавнится молча");
    assert!(
        err.to_string().contains("по умолчанию"),
        "ошибка называет причину: {err}"
    );
    // Привязанный к недоступному (без url) устройству — именованная заглушка.
    let err2 = router2
        .project("game-project")
        .create_session(&spec())
        .await
        .expect_err("привязанный проект без адреса не спавнится");
    assert!(err2.to_string().contains("node-b"), "{err2}");
}

/// #2562 пин (а): держатель флапает транспортом один раз — веер
/// повторяет к нему же и успешен; второй исполнитель не нужен.
#[tokio::test]
async fn export_retries_holder_once_on_transport_then_succeeds() {
    let a = FakeGw::flaky("node-a", &["ses_aaaaaaaa111"], 1);
    let a_calls = a.calls.clone();
    let b = FakeGw::missing("node-b", MissKind::NotFound);
    let b_calls = b.calls.clone();
    let text = two(a, b)
        .export_session_any("ses_aaaaaaaa111")
        .await
        .expect("транспортный флап держателя переживается повтором");
    assert_eq!(text, "export-of-ses_aaaaaaaa111");
    assert_eq!(a_calls.load(Ordering::SeqCst), 2);
    assert_eq!(b_calls.load(Ordering::SeqCst), 0);
}

/// #2562 пин (б): держатель транспортно мёртв, второй — 404. Бюджет
/// исчерпан (3 попытки держателя), смешанный веер — прежний Session,
/// не typed session_gone.
#[tokio::test]
async fn export_transport_exhaustion_stays_session_not_typed() {
    let a = FakeGw::flaky("node-a", &["ses_aaaaaaaa111"], 99);
    let a_calls = a.calls.clone();
    let b = FakeGw::missing("node-b", MissKind::NotFound);
    let b_calls = b.calls.clone();
    let err = two(a, b)
        .export_session_any("ses_aaaaaaaa111")
        .await
        .expect_err("все транспортные попытки держателя мертвы — отказ");
    assert!(
        matches!(err, crate::error::UsecaseError::Session(_)),
        "{err:?}"
    );
    assert_eq!(a_calls.load(Ordering::SeqCst), 3, "кап бюджета — 3 попытки");
    assert_eq!(b_calls.load(Ordering::SeqCst), 1);
}

/// Пара отсутствующих исполнителей одного класса отказа (#2562):
/// ошибка веера и счётчики вызовов обоих.
async fn export_missing_pair(miss: MissKind) -> (crate::error::UsecaseError, usize, usize) {
    let a = FakeGw::missing("node-a", miss);
    let a_calls = a.calls.clone();
    let b = FakeGw::missing("node-b", miss);
    let b_calls = b.calls.clone();
    let err = two(a, b)
        .export_session_any("ses_zzzzzzzz")
        .await
        .expect_err("веер отсутствующих — отказ");
    (
        err,
        a_calls.load(Ordering::SeqCst),
        b_calls.load(Ordering::SeqCst),
    )
}

/// #2562 пин (в) + NFT-1: весь веер NotFound — typed, и ни одного
/// ретрая: держателя нет, повторять некого.
#[tokio::test]
async fn export_all_not_found_makes_no_retry_calls() {
    let (err, a_calls, b_calls) = export_missing_pair(MissKind::NotFound).await;
    assert!(
        matches!(err, crate::error::UsecaseError::SessionNotFound(_)),
        "{err:?}"
    );
    assert_eq!((a_calls, b_calls), (1, 1));
}

/// #2562 пин (г): не-транспортный отказ (Session) ретрая не получает —
/// бюджет счётчика транспортных отказов он не тратит и не ждёт.
#[tokio::test]
async fn export_session_error_is_not_retried() {
    let (err, a_calls, b_calls) = export_missing_pair(MissKind::Session).await;
    assert!(
        matches!(err, crate::error::UsecaseError::Session(_)),
        "{err:?}"
    );
    assert_eq!((a_calls, b_calls), (1, 1));
}

/// #2562 пин (д): транспортный отказ не первого исполнителя — повтор
/// идёт к нему же, после штатного 404 первого.
#[tokio::test]
async fn export_retries_second_executor_on_its_transport() {
    let a = FakeGw::missing("node-a", MissKind::NotFound);
    let a_calls = a.calls.clone();
    let b = FakeGw::flaky("node-b", &["ses_bbbbbbbb222"], 1);
    let b_calls = b.calls.clone();
    let text = two(a, b)
        .export_session_any("ses_bbbbbbbb222")
        .await
        .expect("второй держатель флапает один раз и отдаёт тело");
    assert_eq!(text, "export-of-ses_bbbbbbbb222");
    assert_eq!(a_calls.load(Ordering::SeqCst), 1);
    assert_eq!(b_calls.load(Ordering::SeqCst), 2);
}

/// #2562 пин (е): граница бюджета — успех на третьей попытке
/// (третья транспортная неудача капом не становится, пока не случилась).
#[tokio::test]
async fn export_succeeds_on_third_attempt_at_budget_boundary() {
    let a = FakeGw::flaky("node-a", &["ses_aaaaaaaa111"], 2);
    let a_calls = a.calls.clone();
    let text = two(a, FakeGw::missing("node-b", MissKind::NotFound))
        .export_session_any("ses_aaaaaaaa111")
        .await
        .expect("успех на третьей попытке в бюджете");
    assert_eq!(text, "export-of-ses_aaaaaaaa111");
    assert_eq!(a_calls.load(Ordering::SeqCst), 3);
}

/// #2562 пин (ж): исчерпавший бюджет в точном веере держатель в
/// префиксном веере повторно не вызывается; его финальная транспортная
/// ошибка входит в агрегат повторного веера, и исход остаётся
/// громким Session, а не typed session_gone.
#[tokio::test]
async fn export_prefix_fan_reuses_exhausted_holder_final_error() {
    let mut a = FakeGw::flaky("node-a", &["ses_aaaaaaaa111"], 99);
    a.exports.clear();
    let a_calls = a.calls.clone();
    let b = FakeGw::missing("node-b", MissKind::NotFound);
    let b_calls = b.calls.clone();
    let err = two(a, b)
        .export_session_any("ses_aaaaaaaa")
        .await
        .expect_err("префиксный веер смешан — громкий отказ");
    assert!(
        matches!(err, crate::error::UsecaseError::Session(_)),
        "{err:?}"
    );
    let text = err.to_string();
    assert!(
        text.contains("ses_aaaaaaaa111") && text.contains("«node-a»"),
        "{text}"
    );
    assert_eq!(
        a_calls.load(Ordering::SeqCst),
        3,
        "исчерпанный держатель в префиксном веере не дёргается"
    );
    assert_eq!(
        b_calls.load(Ordering::SeqCst),
        2,
        "точный + префиксный веер"
    );
}

fn spec() -> SessionSpec {
    SessionSpec {
        directory: String::new(),
        title: "тест".into(),
        agent: uwuwu_domain::AgentSlot::Default,
        custom_agent: None,
        model: uwuwu_domain::ModelRef::new("zai-coding-plan", "glm-5.4"),
        variant: None,
        bootstrap: false,
    }
}
