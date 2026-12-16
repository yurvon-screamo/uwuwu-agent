//! Примитивная цепочка пробы доставки (#2708): серия простых
//! git-команд без кавычек и метасимволов по одному `run_shell` —
//! парсится одинаково в fish (kisa), bash и PowerShell/cmd
//! (redmi, Windows). Семантика — зеркало standalone-скрипта
//! `server/ops/branch-delivery-probe.sh`: main по origin/HEAD,
//! затем master, затем main; ahead по remote- и local-формам
//! ветки, итог — максимум (ничья — remote).
//!
//! Команды без аргументов-значений, требующих кавычек: имя ветки
//! перед цепочкой проходит whitelist (`branch_shell_safe` в
//! адаптере), пути — cwd bootstrap-сессии, не аргументы.

use crate::ports::BranchDelivery;
use crate::router::Gateway;

/// Исход одной попытки в конкретном чекауте.
pub(super) enum Attempt {
    Delivered,
    Undelivered {
        ahead: u64,
        form: String,
        main: String,
    },
    /// Ветки нет ни в одной форме этого чекаута — повод для
    /// фолбэка на env-репо задачи (мультирепо-доски 1xgames).
    NoBranch,
    NoMain,
    /// Транспорт/таймаут shell: фолбэк не пробуем (тот же канал).
    ShellFailed(String),
}

impl Attempt {
    pub(super) fn into_delivery(self) -> BranchDelivery {
        match self {
            Attempt::Delivered => BranchDelivery::Delivered,
            Attempt::Undelivered { ahead, form, main } => {
                BranchDelivery::Undelivered { ahead, form, main }
            }
            Attempt::NoBranch => BranchDelivery::Unknown {
                reason: "no-branch-ref".to_string(),
            },
            Attempt::NoMain => BranchDelivery::Unknown {
                reason: "no-main".to_string(),
            },
            Attempt::ShellFailed(reason) => BranchDelivery::Unknown { reason },
        }
    }
}

/// Один shell-зов: Err транспорта — ShellFailed, None (дедлайн
/// без завершённого сообщения) — ShellFailed с прежней причиной.
async fn shell_text(
    gateway: &Gateway,
    session: &str,
    command: &str,
    deadline_ms: u64,
) -> Result<String, Attempt> {
    match gateway.run_shell(session, command, deadline_ms).await {
        Ok(Some(text)) => Ok(text),
        Ok(None) => Err(Attempt::ShellFailed(
            "probe shell produced no output before deadline".to_string(),
        )),
        Err(e) => Err(Attempt::ShellFailed(format!("probe shell failed: {e}"))),
    }
}

/// rev-parse --verify печатает SHA: непустой hex-токен — реф есть.
fn ref_exists(text: &str) -> bool {
    let t = text.trim();
    t.len() >= 7 && t.chars().all(|c| c.is_ascii_hexdigit())
}

fn parse_count(text: &str) -> Option<u64> {
    text.trim().parse::<u64>().ok()
}

/// fetch origin --quiet: непустой вывод — в лог; провал судят по
/// маркерам ошибки (SSH host-key warning и прочий шум stderr
/// успешному fetch не мешает). `Ok(false)` — fetch не состоялся
/// (напр. 403 по кредам): remote-форма недостоверна, но локальную
/// ветку против имеющегося remote-tracking сверить можно — ahead=0
/// там не врёт в сторону «доставлено» (main не откатывается сам),
/// а ahead>0 — честный отказ. Живой случай — #1871 (redmi).
async fn fetch_origin(gateway: &Gateway, session: &str, deadline_ms: u64) -> Result<bool, Attempt> {
    let text = shell_text(gateway, session, "git fetch origin --quiet", deadline_ms).await?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(true);
    }
    let snippet: String = trimmed.chars().take(300).collect();
    tracing::warn!(
        event = "branch_probe.fetch_output",
        output = %snippet,
        "fetch дал непустой вывод — судим по маркерам ошибки"
    );
    let low = trimmed.to_lowercase();
    let failed = low.contains("fatal")
        || low.contains("error:")
        || low.contains("not recognized")
        || low.contains("failed to");
    Ok(!failed)
}

/// Цепочка в одной bootstrap-сессии (cwd = чекаут попытки).
pub(super) async fn probe_in(
    gateway: &Gateway,
    session: &str,
    branch: &str,
    deadline_ms: u64,
) -> Attempt {
    let fetched = match fetch_origin(gateway, session, deadline_ms).await {
        Ok(f) => f,
        Err(e) => return e,
    };
    // main: кандидат origin/HEAD, затем master, затем main.
    let mut candidates: Vec<String> = Vec::new();
    if let Ok(head) = shell_text(
        gateway,
        session,
        "git symbolic-ref --quiet refs/remotes/origin/HEAD",
        deadline_ms,
    )
    .await
    {
        if let Some(cand) = head.trim().strip_prefix("refs/remotes/origin/") {
            if !cand.is_empty() {
                candidates.push(cand.to_string());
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
        let cmd = format!("git rev-parse --verify refs/remotes/origin/{cand}");
        match shell_text(gateway, session, &cmd, deadline_ms).await {
            Ok(text) if ref_exists(&text) => {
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

    let mut best: Option<(u64, &str)> = None;
    for (form, refname) in [
        ("remote", format!("refs/remotes/origin/{branch}")),
        ("local", format!("refs/heads/{branch}")),
    ] {
        // Без свежего fetch remote-tracking ветки недостоверен —
        // remote-форму не судим (локальная — судим, см. fetch_origin).
        if form == "remote" && !fetched {
            continue;
        }
        let verify = format!("git rev-parse --verify {refname}");
        match shell_text(gateway, session, &verify, deadline_ms).await {
            Ok(text) if ref_exists(&text) => {}
            Ok(_) => continue,
            Err(e) => return e,
        }
        let count_cmd = format!("git rev-list --count refs/remotes/origin/{main}..{refname}");
        match shell_text(gateway, session, &count_cmd, deadline_ms).await {
            Ok(text) => {
                if let Some(n) = parse_count(&text) {
                    // Максимум; ничья — remote (первая форма не уступает).
                    let better = match best {
                        None => true,
                        Some((cur, _)) => n > cur,
                    };
                    if better {
                        best = Some((n, form));
                    }
                }
            }
            Err(e) => return e,
        }
    }
    match best {
        None => Attempt::NoBranch,
        Some((0, _)) => Attempt::Delivered,
        Some((ahead, form)) => Attempt::Undelivered {
            ahead,
            form: form.to_string(),
            main,
        },
    }
}
