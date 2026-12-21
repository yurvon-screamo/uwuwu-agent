//! Общая no-op заглушка TickStateStore для PG-тестов доски (#2495 Low):
//! писателю канона на настоящей PG-доске нужен только факт owner_answer,
//! стор тика тесту доски неинтересен. Живёт здесь, а не в тест-файле
//! потребителя, чтобы копии паттерна не плодились по одному на тест.

use uwuwu_domain::{Slot, Status};

/// No-op состояние тика: все чтения — пусто, все записи — игнор.
#[allow(dead_code)]
pub struct NoopTickState;

#[allow(dead_code)]
impl uwuwu_usecase::TickStateStore for NoopTickState {
    fn last_comment_id_for(&self, _: &str, _: u64, _: Slot, _: &str) -> Option<String> {
        None
    }
    fn set_last_comment_id_for(&self, _: &str, _: u64, _: Slot, _: &str, _: &str) {}
    fn last_seen_status(&self, _: &str, _: u64) -> Option<Status> {
        None
    }
    fn set_last_seen_status(&self, _: &str, _: u64, _: Status) {}
    fn dreamer_mark(&self, _: &str) -> Option<uwuwu_usecase::DreamerMark> {
        None
    }
    fn mark_dreamer(&self, _: &str, _: uwuwu_usecase::DreamerMark) {}
    fn dreamer_session(&self, _: &str) -> Option<String> {
        None
    }
    fn link_dreamer_session(&self, _: &str, _: &str) {}
    fn prune_dreamer(&self, _: &std::collections::HashSet<String>, _: u64) {}
    fn last_spawn_ms(&self, _: &str, _: u64, _: Slot) -> Option<u64> {
        None
    }
    fn mark_spawn(&self, _: &str, _: u64, _: Slot, _: u64) {}
    fn clear_spawn_ms(&self, _: &str, _: u64, _: Slot) {}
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
        None
    }
    fn set_review_verdict(&self, _: &str, _: u64, _: Option<uwuwu_domain::ReviewVerdict>) {}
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
    fn save(&self) -> uwuwu_usecase::UsecaseResult<()> {
        Ok(())
    }
}
