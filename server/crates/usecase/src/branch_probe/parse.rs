//! Чистые куски пробы доставки (#2610): условие self-reap и парсинг
//! грамматики скрипта. Вынесены из branch_probe.rs под лимит размера.

use crate::ports::{BranchDelivery, SessionInfo};
use std::collections::HashMap;

/// Условие self-reap (#2610): точный титул пробы этой доски, сессия
/// не busy и старше порога по `updated_ms`.
pub(super) fn reapable(s: &SessionInfo, title: &str, now_ms: u64, stale_after_ms: u64) -> bool {
    s.title == title && !s.busy && now_ms.saturating_sub(s.updated_ms) > stale_after_ms
}

/// Парсинг грамматики «BRANCH-PROBE …» (parse-all по токенам, как
/// вердикты env-gc): error-токен — Unknown с причиной; ahead=0 —
/// Delivered; ahead>0 — Undelivered; нет строки/полей — Unknown.
pub(super) fn parse_probe_output(text: &str) -> BranchDelivery {
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        if parts.next() != Some("BRANCH-PROBE") {
            continue;
        }
        let fields: HashMap<&str, &str> = parts
            .filter_map(|tok| tok.split_once('='))
            .map(|(k, v)| (k.trim(), v.trim()))
            .collect();
        if let Some(reason) = fields.get("error") {
            return BranchDelivery::Unknown {
                reason: (*reason).to_string(),
            };
        }
        let ahead = fields.get("ahead").and_then(|v| v.parse::<u64>().ok());
        let Some(ahead) = ahead else {
            return BranchDelivery::Unknown {
                reason: "unparseable probe output".to_string(),
            };
        };
        return if ahead == 0 {
            BranchDelivery::Delivered
        } else {
            BranchDelivery::Undelivered {
                ahead,
                form: fields.get("form").unwrap_or(&"").to_string(),
                main: fields.get("main").unwrap_or(&"").to_string(),
            }
        };
    }
    BranchDelivery::Unknown {
        reason: "unparseable probe output".to_string(),
    }
}
