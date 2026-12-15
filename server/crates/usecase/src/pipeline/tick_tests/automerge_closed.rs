//! Пины тестировщика (#2613): эпизод closed-terminal через перепробу,
//! перевзвод эпизода после не-Closed Ok и пустые значения билдера.

use super::*;
use crate::error::UsecaseError;
use crate::ports::{PrGateway, PrProbe, PrState};
use async_trait::async_trait;
use std::sync::atomic::AtomicUsize;

fn comment_posts(board: &FakeBoard, number: u64) -> usize {
    board
        .log
        .lock()
        .unwrap()
        .iter()
        .filter(|l| l.starts_with(&format!("comment#{number}=")))
        .count()
}

use super::automerge::usecase_with_prs;

/// Переключаемая проба: состояние правится между тиками.
struct SwitchableProbe {
    state: Mutex<PrState>,
    url: String,
}

#[async_trait]
impl PrGateway for SwitchableProbe {
    async fn probe(
        &self,
        _repo: &str,
        _pr: Option<&str>,
        _branch: Option<&str>,
    ) -> crate::error::UsecaseResult<PrProbe> {
        Ok(PrProbe {
            state: self.state.lock().unwrap().clone(),
            url: Some(self.url.clone()),
            head_sha: None,
        })
    }

    async fn merge(&self, _repo: &str, _pr: &str) -> crate::error::UsecaseResult<()> {
        Err(UsecaseError::Pr("merge API недоступен (мок)".into()))
    }
}

/// Эпизод, рождённый перепробой после отказа мержа, тот же, что рождает
/// главная проба следующим тиком: одно тело — один комментарий.
#[tokio::test]
async fn automerge_reprobe_foreign_closed_second_tick_silent() {
    struct RaceOnce {
        calls: AtomicUsize,
    }
    #[async_trait]
    impl PrGateway for RaceOnce {
        async fn probe(
            &self,
            _repo: &str,
            _pr: Option<&str>,
            _branch: Option<&str>,
        ) -> crate::error::UsecaseResult<PrProbe> {
            let n = self.calls.fetch_add(1, Ordering::Relaxed);
            let state = if n == 0 {
                PrState::Open {
                    mergeable: true,
                    ci_green: true,
                    base_fresh: true,
                }
            } else {
                PrState::Closed {
                    head_ref: Some("work/task-409".into()),
                }
            };
            Ok(PrProbe {
                state,
                url: Some("https://github.com/a/c/pull/117".into()),
                head_sha: None,
            })
        }

        async fn merge(&self, _repo: &str, _pr: &str) -> crate::error::UsecaseResult<()> {
            Err(UsecaseError::Pr("merge refused (мок)".into()))
        }
    }
    let probe = Arc::new(RaceOnce {
        calls: AtomicUsize::new(0),
    });
    let (u, board) = usecase_with_prs(117, probe);
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(
        out.automerge_bounced, 0,
        "перепроба с чужой головой — не bounce"
    );
    assert_eq!(comment_posts(&board, 117), 1, "эпизод из перепробы");
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_bounced, 0);
    assert_eq!(
        comment_posts(&board, 117),
        1,
        "главная проба тем же телом второй коммент не публикует"
    );
}

/// Эпизод перевзводится: после не-Closed Ok (Pending) тот же
/// closed-terminal обязан опубликоваться снова (новый эпизод).
#[tokio::test]
async fn automerge_closed_episode_rearms_after_pending() {
    let closed = PrState::Closed {
        head_ref: Some("work/task-409".into()),
    };
    let probe = Arc::new(SwitchableProbe {
        state: Mutex::new(closed.clone()),
        url: "https://github.com/a/c/pull/118".into(),
    });
    let (u, board) = usecase_with_prs(118, probe.clone());
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_bounced, 0);
    assert_eq!(comment_posts(&board, 118), 1);
    *probe.state.lock().unwrap() = PrState::Pending;
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_bounced, 0);
    assert_eq!(comment_posts(&board, 118), 1, "Pending слов не добавляет");
    *probe.state.lock().unwrap() = closed;
    let out = u.run(&plan(Mode::Live, 7)).await.unwrap();
    assert_eq!(out.automerge_bounced, 0);
    assert_eq!(
        comment_posts(&board, 118),
        2,
        "новый эпизод после Ok-пробы публикуется снова"
    );
}

#[test]
fn automerge_closed_comment_empty_values_read_honestly() {
    // Пустые/отсутствующие голова и ветка в комментарии — словами,
    // а не пустыми дырами вида «голова PR: ,».
    for (head, branch) in [(Some(""), Some("")), (None, None)] {
        let body =
            TickUseCase::automerge_closed_comment("https://github.com/a/c/pull/119", head, branch);
        assert!(body.contains("голова PR: неизвестна"), "{body}");
        assert!(body.contains("ветка строки: не задана"), "{body}");
    }
}
