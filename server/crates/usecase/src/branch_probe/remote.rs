//! Remote-попытка пробы доставки (#2708): ветка живёт в
//! репозитории из PR-ячейки (GitLab MR и т.п.), а не в локальных
//! клонах исполнителя. ls-remote находит main/ветку, fetch
//! refspec'ами тянет оба рефа в probe-неймспейс, rev-list
//! считает ahead. Креды — те, что настроены на исполнителе
//! для этого хоста. Примитивные команды без кавычек — как
//! основная цепочка в sequence.rs.

use super::common::{ls_has_sha, output_has_error_markers, parse_count, shell_text};
use super::sequence::Attempt;
use crate::router::Gateway;

/// Третья попытка (#2708): ветка живёт в репозитории из PR-ячейки,
/// а не в локальных клонах исполнителя (живой случай #1871 —
/// ветка btb-1871 в GitLab lucky-tale-game, чекауты redmi — клоны
/// game-service). ls-remote находит main/ветку, fetch refspec'ами
/// тянет оба рефа в probe-неймспейс, rev-list считает ahead.
/// Креды — те, что настроены на исполнителе для этого хоста.
pub(super) async fn probe_remote(
    gateway: &Gateway,
    session: &str,
    repo_url: &str,
    branch: &str,
    deadline_ms: u64,
) -> Attempt {
    let branch_cmd = format!("git ls-remote {repo_url} refs/heads/{branch}");
    match shell_text(gateway, session, &branch_cmd, deadline_ms).await {
        Ok(text) if ls_has_sha(&text) => {}
        Ok(_) => return Attempt::NoBranch,
        Err(e) => return e,
    }
    // main: symref HEAD, затем master, затем main (ls-remote).
    let mut candidates: Vec<String> = Vec::new();
    let symref_cmd = format!("git ls-remote --symref {repo_url} HEAD");
    if let Ok(text) = shell_text(gateway, session, &symref_cmd, deadline_ms).await {
        for tok in text.split_whitespace() {
            if let Some(name) = tok.strip_prefix("refs/heads/") {
                if super::branch_shell_safe(name) {
                    candidates.push(name.to_string());
                }
                break;
            }
        }
    }
    for fallback in ["master", "main"] {
        if !candidates.iter().any(|c| c == fallback) {
            candidates.push(fallback.to_string());
        }
    }
    let mut main: Option<String> = None;
    for cand in &candidates {
        let cmd = format!("git ls-remote {repo_url} refs/heads/{cand}");
        match shell_text(gateway, session, &cmd, deadline_ms).await {
            Ok(text) if ls_has_sha(&text) => {
                main = Some(cand.clone());
                break;
            }
            Ok(_) => continue,
            Err(e) => return e,
        }
    }
    let Some(main) = main else {
        return Attempt::NoMain;
    };
    let fetch_cmd = format!(
        "git fetch {repo_url} +refs/heads/{main}:refs/remotes/probe/main \
         +refs/heads/{branch}:refs/remotes/probe/branch"
    );
    match shell_text(gateway, session, &fetch_cmd, deadline_ms).await {
        Ok(text) => {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                let snippet: String = trimmed.chars().take(300).collect();
                tracing::warn!(
                    event = "branch_probe.fetch_output",
                    output = %snippet,
                    "remote-fetch пробы дал непустой вывод"
                );
                if output_has_error_markers(trimmed) {
                    return Attempt::ShellFailed("fetch".to_string());
                }
            }
        }
        Err(e) => return e,
    }
    let count_cmd = "git rev-list --count refs/remotes/probe/main..refs/remotes/probe/branch";
    match shell_text(gateway, session, count_cmd, deadline_ms).await {
        Ok(text) => match parse_count(&text) {
            Some(0) => Attempt::Delivered,
            Some(ahead) => Attempt::Undelivered {
                ahead,
                form: "remote".to_string(),
                main,
            },
            None => Attempt::ShellFailed("rev-list count unparseable".to_string()),
        },
        Err(e) => e,
    }
}
