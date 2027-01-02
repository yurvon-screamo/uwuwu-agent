//! Пины тестировщика #2623 поверх срезов 1–2: сквозной сценарий
//! «CI завершился внутри wait-бюджета» (UC-1) и «переспрос после
//! transient-отказа получает вердикт — Err не закэширован» (NFT-1).
//! Пин разработчика покрывает всегда-Pending счётчиком вызовов и
//! одноразовый Err; переход состояния и восстановление после отказа
//! на проводе тула здесь — впервые.

use super::test_support::{blob_usecase, receipt_number, tool_hub, StubCronState, StubWiki};
use super::tools::ToolHub;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Фейк пробы с очередью исходов: попу_front, последний повторяется.
pub(super) struct SequencePrs {
    pub(super) calls: Arc<AtomicUsize>,
    pub(super) outcomes:
        std::sync::Mutex<Vec<uwuwu_usecase::UsecaseResult<uwuwu_usecase::PrProbe>>>,
}

#[async_trait::async_trait]
impl uwuwu_usecase::PrGateway for SequencePrs {
    async fn probe(
        &self,
        _repo: &str,
        _pr: Option<&str>,
        _branch: Option<&str>,
    ) -> uwuwu_usecase::UsecaseResult<uwuwu_usecase::PrProbe> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let mut outcomes = self.outcomes.lock().unwrap();
        if outcomes.len() > 1 {
            outcomes.remove(0)
        } else {
            outcomes.first().cloned().expect("очередь исходов не пуста")
        }
    }

    async fn merge(&self, _repo: &str, _pr: &str) -> uwuwu_usecase::UsecaseResult<()> {
        Ok(())
    }
}

fn pending() -> uwuwu_usecase::UsecaseResult<uwuwu_usecase::PrProbe> {
    Ok(uwuwu_usecase::PrProbe {
        state: uwuwu_usecase::PrState::Pending,
        url: None,
        head_sha: None,
    })
}

pub(super) fn open_green() -> uwuwu_usecase::UsecaseResult<uwuwu_usecase::PrProbe> {
    Ok(uwuwu_usecase::PrProbe {
        state: uwuwu_usecase::PrState::Open {
            mergeable: true,
            ci_green: true,
            ci_verified: true,
            base_fresh: true,
        },
        url: None,
        head_sha: None,
    })
}

pub(super) async fn call(tools: &ToolHub, name: &str, args: Value) -> Result<String, String> {
    let msg = json!({ "params": { "name": name, "arguments": args } });
    match tools.call(&msg).await {
        Ok(v) => Ok(v[0]["text"].as_str().unwrap_or_default().to_string()),
        Err(e) => Err(e),
    }
}

/// Хаб с заданным гейтом проб поверх фабрики test_support + одна строка.
pub(super) async fn hub_with_prs(prs: Arc<uwuwu_usecase::CachedPrGateway>) -> (Arc<ToolHub>, u64) {
    let (base, _mem) = tool_hub(
        Arc::new(StubWiki),
        blob_usecase(),
        Arc::new(StubCronState::default()),
    );
    let tools = Arc::new(ToolHub {
        tasks: base.tasks.clone(),
        docs: base.docs.clone(),
        grep: base.grep.clone(),
        person: base.person.clone(),
        writer: base.writer.clone(),
        wiki: base.wiki.clone(),
        sessions: base.sessions.clone(),
        search: base.search.clone(),
        crons: base.crons.clone(),
        blobs: base.blobs.clone(),
        attachments: base.attachments.clone(),
        secrets: base.secrets.clone(),
        goals: base.goals.clone(),
        questions: base.questions.clone(),
        prs: Some(prs),
        project_repos: [("uwuwu".to_string(), "o/r".to_string())]
            .into_iter()
            .collect(),
    });
    let receipt = call(
        &tools,
        "task_create",
        json!({ "title": "t: pr_status tester pin", "project": "uwuwu" }),
    )
    .await
    .expect("task_create отвечает");
    (tools, receipt_number(&receipt))
}

#[tokio::test]
async fn pr_status_wait_flips_pending_to_open_when_ci_finishes() {
    // #2623 (tester, UC-1 сквозной): CI завершается во время ожидания —
    // wait-цикл после pending TTL перепробивает и отдаёт свежий Open,
    // а не тот же кэшированный Pending до терминальных 60 с.
    let calls = Arc::new(AtomicUsize::new(0));
    let fake = Arc::new(SequencePrs {
        calls: calls.clone(),
        outcomes: std::sync::Mutex::new(vec![pending(), open_green()]),
    });
    let cached = Arc::new(uwuwu_usecase::CachedPrGateway::with_ttls(
        fake,
        Duration::from_secs(60),
        Duration::from_millis(50),
    ));
    let (tools, number) = hub_with_prs(cached).await;
    let text = call(
        &tools,
        "pr_status",
        json!({ "number": number, "project": "uwuwu", "wait_secs": 2 }),
    )
    .await
    .expect("pr_status отвечает");
    assert!(text.contains("\"state\":\"open\""), "{text}");
    assert!(text.contains("\"ci_green\":true"), "{text}");
    assert!(text.contains("\"cached\":false"), "{text}");
    assert_eq!(calls.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn pr_status_transient_error_is_not_cached_second_ask_gets_verdict() {
    // #2623 (tester, NFT-1 восстановление): transient-отказ пробы не
    // мемоизируется — повторный вызов уходит в пробу снова и получает
    // вердикт; класс первого отказа читаем вызывающим.
    let calls = Arc::new(AtomicUsize::new(0));
    let fake = Arc::new(SequencePrs {
        calls: calls.clone(),
        outcomes: std::sync::Mutex::new(vec![
            Err(uwuwu_usecase::UsecaseError::PrTransient(
                "gh pr view: HTTP 502".into(),
            )),
            open_green(),
        ]),
    });
    let cached = Arc::new(uwuwu_usecase::CachedPrGateway::new(fake));
    let (tools, number) = hub_with_prs(cached).await;
    let err = call(
        &tools,
        "pr_status",
        json!({ "number": number, "project": "uwuwu" }),
    )
    .await
    .expect_err("первый вызов — громкий transient-отказ");
    assert!(err.contains("probe unavailable (transient)"), "{err}");
    assert!(err.contains("HTTP 502"), "{err}");
    let text = call(
        &tools,
        "pr_status",
        json!({ "number": number, "project": "uwuwu" }),
    )
    .await
    .expect("переспрос после отказа отвечает");
    assert!(text.contains("\"state\":\"open\""), "{text}");
    assert!(text.contains("\"ci_green\":true"), "{text}");
    assert_eq!(calls.load(Ordering::Relaxed), 2, "Err не закэширован");
}

fn open_red(head: &str) -> uwuwu_usecase::UsecaseResult<uwuwu_usecase::PrProbe> {
    Ok(uwuwu_usecase::PrProbe {
        state: uwuwu_usecase::PrState::Open {
            mergeable: true,
            ci_green: false,
            ci_verified: true,
            base_fresh: true,
        },
        url: None,
        head_sha: Some(head.to_string()),
    })
}

#[tokio::test]
async fn pr_status_wait_after_push_answers_about_new_head_3128() {
    // #3128: в кэше свежая терминальная проба головы A (push был
    // секундами назад, TTL 60 с); шлюз для головы B отвечает Pending.
    // Вызов с wait_secs не возвращает кэш A — ждёт и отвечает про B.
    let calls = Arc::new(AtomicUsize::new(0));
    let fake = Arc::new(SequencePrs {
        calls: calls.clone(),
        outcomes: std::sync::Mutex::new(vec![open_red("aaaa"), pending(), open_green()]),
    });
    let cached = Arc::new(uwuwu_usecase::CachedPrGateway::with_ttls(
        fake,
        Duration::from_secs(60),
        Duration::from_millis(50),
    ));
    let (tools, number) = hub_with_prs(cached).await;
    let snapshot = call(
        &tools,
        "pr_status",
        json!({ "number": number, "project": "uwuwu" }),
    )
    .await
    .expect("snapshot отвечает");
    assert!(snapshot.contains("\"head_sha\":\"aaaa\""), "{snapshot}");
    let text = call(
        &tools,
        "pr_status",
        json!({ "number": number, "project": "uwuwu", "wait_secs": 2 }),
    )
    .await
    .expect("pr_status с бюджетом отвечает");
    assert!(
        !text.contains("aaaa"),
        "кэш прежней головы возвращён без ожидания: {text}"
    );
    assert!(text.contains("\"state\":\"open\""), "{text}");
    assert!(text.contains("\"cached\":false"), "{text}");
    assert_eq!(calls.load(Ordering::Relaxed), 3, "первая проба мимо кэша");
}
