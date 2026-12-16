//! Пин тестировщика #2673 на проводе: голова PR доезжает через
//! ToolHub.call до снимка pr_status; проба без головы даёт null.

use super::pr_status_tester_tests::{call, hub_with_prs, open_green, SequencePrs};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

fn open_green_with_head() -> uwuwu_usecase::UsecaseResult<uwuwu_usecase::PrProbe> {
    Ok(uwuwu_usecase::PrProbe {
        state: uwuwu_usecase::PrState::Open {
            mergeable: true,
            ci_green: true,
            ci_verified: true,
            base_fresh: true,
        },
        url: None,
        head_sha: Some("2673wirehead0001".into()),
    })
}

#[tokio::test]
async fn pr_status_wire_carries_head_sha_and_null_when_no_head() {
    // #2673 (UC-1/NFT-1 на проводе): фейковая проба с головой не
    // теряет её между PrProbe и снимком; без головы — null.
    for (outcome, expect) in [
        (
            open_green_with_head(),
            "\"head_sha\":\"2673wirehead0001\"".to_string(),
        ),
        (open_green(), "\"head_sha\":null".to_string()),
    ] {
        let calls = Arc::new(AtomicUsize::new(0));
        let fake = Arc::new(SequencePrs {
            calls: calls.clone(),
            outcomes: std::sync::Mutex::new(vec![outcome]),
        });
        let cached = Arc::new(uwuwu_usecase::CachedPrGateway::new(fake));
        let (tools, number) = hub_with_prs(cached).await;
        let text = call(
            &tools,
            "pr_status",
            json!({ "number": number, "project": "uwuwu" }),
        )
        .await
        .expect("pr_status отвечает");
        assert!(text.contains("\"state\":\"open\""), "{text}");
        assert!(text.contains(&expect), "{text}");
        assert_eq!(calls.load(Ordering::Relaxed), 1, "{text}");
    }
}
