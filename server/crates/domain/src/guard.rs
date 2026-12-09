//! Гард «одна живая сессия на строку» (#1163): решение о спавне по двум
//! источникам — ячейка доски (enrichment) и список сессий исполнителя
//! (union-скан). Класс инцидентов: ночь 15.11 (#52 — невидимые ячейки),
//! #1150 (сирота 429-шторма поверх живой заявки) — спавн поверх живого
//! агента. Принцип #1072 (второй источник живости), перенесённый на
//! серверную эпоху.

use crate::task::Slot;

/// Окно «живого следа» сессии без финала: ход в полёте (outcome пуст)
/// держит спавн, пока след свежий. Верхняя граница страхует зомби-сессии
/// (крэш хода без финала — outcome не проставится никогда): после окна
/// спавн разрешается, повторы каппирует луп-гвард. Окно покрывает
/// провайдер-тишину (инцидент #1150: 72 мин до первого токена).
pub const SLOT_SESSION_LIVE_MS: u64 = 2 * 60 * 60_000;

/// Слепок сессии исполнителя для гарда (минимум из SessionInfo).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSighting {
    pub id: String,
    /// Директория сессии: env-корень строки `<env_root>/<row>` или его
    /// ворктри `<env_root>/<row>/repo`; пустая — ответ исполнителя
    /// без location, сессия вне раскладки гарда (никогда не держит).
    pub directory: String,
    /// Имя агента; пустое — легаси-дев-сессия до пина #1300 (или ответ
    /// исполнителя без имени) — та же дев-семья, что и "developer".
    pub agent: String,
    /// Финал хода («succeeded»|…); пустой — ход в полёте или тишина.
    pub outcome: String,
    /// ms эпохи последнего обновления.
    pub updated_ms: u64,
}

/// Вердикт гарда спавна.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnGuard {
    /// Живая сессия той же семьи уже в env строки — спавн держится.
    Hold,
    /// Препятствий нет.
    Allow,
}

/// Ход сессии в полёте: финала нет И след свежий (зомби-страховка).
pub fn sighting_is_live(s: &SessionSighting, now_ms: u64) -> bool {
    s.outcome.is_empty() && now_ms.saturating_sub(s.updated_ms) < SLOT_SESSION_LIVE_MS
}

/// Directory matching: exact equality with the env root or its `repo/`
/// worktree. An empty directory (executor returned no location) and a
/// nested or neighbouring path never match. Both sides build the path
/// from the same env root; the stand replays its own path format and
/// cannot detect drift in a real executor's `location.directory`.
fn directory_matches(directory: &str, env_dir: &str) -> bool {
    if directory.is_empty() || env_dir.is_empty() {
        return false;
    }
    directory == env_dir
        || directory
            .strip_prefix(env_dir)
            .is_some_and(|tail| tail == "/repo")
}

/// Семья слота по имени агента. Дев-семья (Design/Dev) — две формы
/// имени: явный пин "developer" (#1300) и легаси-пустое (сессии,
/// рождённые до пина). Ревью/тест — именованные. Ревьювер,
/// досматривающий вердикт прошлого раунда, спавн нового дева не держит
/// (семьи разные).
pub fn slot_agent_matches(slot: Slot, agent: &str) -> bool {
    if matches!(slot, Slot::Design | Slot::Dev) {
        return agent == slot_agent_name(slot) || agent.is_empty();
    }
    agent == slot_agent_name(slot)
}

/// Ожидаемое имя агента слота (пустое — легаси-дев-сессия или ответ
/// исполнителя без имени).
pub fn slot_agent_name(slot: Slot) -> &'static str {
    match crate::agent::Agent::of_slot(slot) {
        Some(agent) => match agent {
            crate::agent::Agent::Developer => "developer",
            crate::agent::Agent::PlanReviewer => "plan-reviewer",
            crate::agent::Agent::CodeQualityReviewer => "code-quality-reviewer",
            crate::agent::Agent::Tester => "tester",
            _ => "",
        },
        None => "",
    }
}

/// Spawn guard: holds when a session of the same agent family with a live
/// turn sits in the row's env root or in its `repo/` worktree. Orphans,
/// claims racing the tick and invisible cells must not slip through.
pub fn spawn_guard(
    sightings: &[SessionSighting],
    env_dir: &str,
    slot: Slot,
    now_ms: u64,
) -> SpawnGuard {
    let held = sightings.iter().any(|s| {
        slot_agent_matches(slot, &s.agent)
            && directory_matches(&s.directory, env_dir)
            && sighting_is_live(s, now_ms)
    });
    if held {
        SpawnGuard::Hold
    } else {
        SpawnGuard::Allow
    }
}

/// Сессия числится за исполнителем — второй источник против лживой
/// Dead-пробы (#1072): сессия в списке, а проба говорит Dead, значит
/// солгала; респавн отменяется, вердикт уйдёт wakeup-путём.
pub fn sighting_known(sightings: &[SessionSighting], session_id: &str) -> bool {
    sightings.iter().any(|s| s.id == session_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sighting(
        id: &str,
        directory: &str,
        agent: &str,
        outcome: &str,
        updated_ms: u64,
    ) -> SessionSighting {
        SessionSighting {
            id: id.into(),
            directory: directory.into(),
            agent: agent.into(),
            outcome: outcome.into(),
            updated_ms,
        }
    }

    const ENV: &str = "/env/1/repo";
    const NOW: u64 = 10_000_000;

    #[test]
    fn live_is_empty_outcome_with_fresh_trace() {
        let fresh = sighting("s1", ENV, "", "", NOW - 60_000);
        assert!(sighting_is_live(&fresh, NOW), "ход в полёте — живая");
        let zombie = sighting("s2", ENV, "", "", NOW - SLOT_SESSION_LIVE_MS - 1);
        assert!(
            !sighting_is_live(&zombie, NOW),
            "тишина за окном следа — зомби-страховка разрешает спавн"
        );
    }

    #[test]
    fn finished_outcome_is_not_live_even_fresh() {
        let done = sighting("s1", ENV, "", "succeeded", NOW - 1_000);
        assert!(
            !sighting_is_live(&done, NOW),
            "финал хода — спавн нового раунда не держится"
        );
    }

    #[test]
    fn hold_on_live_dev_family_in_env() {
        let orphan = sighting("s1", ENV, "", "", NOW - 60_000);
        assert_eq!(
            spawn_guard(&[orphan], ENV, Slot::Dev, NOW),
            SpawnGuard::Hold,
            "сирота дев-семьи в env держит спавн (#1150)"
        );
    }

    #[test]
    fn pinned_developer_session_holds_dev_spawn() {
        // #1300: дев-сессия с пином (agent="developer") — та же дев-семья,
        // что и легаси-пустая; спавн поверх живого пиненого дева держится
        let pinned = sighting("s1", ENV, "developer", "", NOW - 60_000);
        assert_eq!(
            spawn_guard(&[pinned], ENV, Slot::Dev, NOW),
            SpawnGuard::Hold,
            "пиненый дев держит спавн своей семьи"
        );
        let analyst = sighting("s2", ENV, "analyst", "", NOW - 60_000);
        assert_eq!(
            spawn_guard(&[analyst], ENV, Slot::Dev, NOW),
            SpawnGuard::Allow,
            "чужая роль (аналитик) дев-спавн не держит"
        );
    }

    #[test]
    fn reviewer_session_does_not_hold_dev_spawn() {
        let reviewer = sighting("s1", ENV, "code-quality-reviewer", "", NOW - 60_000);
        assert_eq!(
            spawn_guard(&[reviewer], ENV, Slot::Dev, NOW),
            SpawnGuard::Allow,
            "чужая семья (ревьювер за вердиктом) не держит дев-спавн"
        );
    }

    #[test]
    fn named_slot_held_by_same_agent_only() {
        let reviewer = sighting("s1", ENV, "code-quality-reviewer", "", NOW - 60_000);
        assert_eq!(
            spawn_guard(
                std::slice::from_ref(&reviewer),
                ENV,
                Slot::ResultReview,
                NOW
            ),
            SpawnGuard::Hold,
            "живой ревьювер держит спавн своего слота"
        );
        assert_eq!(
            spawn_guard(&[reviewer], ENV, Slot::Test, NOW),
            SpawnGuard::Allow,
            "чужой слот не держится"
        );
    }

    #[test]
    fn other_directory_and_blank_directory_never_hold() {
        let other = sighting("s1", "/env/2/repo", "", "", NOW - 60_000);
        let blank = sighting("s2", "", "", "", NOW - 60_000);
        assert_eq!(
            spawn_guard(&[other, blank], ENV, Slot::Dev, NOW),
            SpawnGuard::Allow,
            "чужая строка и слепок без location не держат (ревью Common-1)"
        );
    }

    #[test]
    fn both_root_and_repo_layouts_hold() {
        // Both layouts coexist during the rollout: legacy sessions in the env
        // root and new sessions in repo/ must hold the same row's spawn.
        let root = sighting("s_root", "/env/1", "", "", NOW - 60_000);
        let repo = sighting("s_repo", "/env/1/repo", "developer", "", NOW - 60_000);
        assert_eq!(
            spawn_guard(&[root], "/env/1", Slot::Dev, NOW),
            SpawnGuard::Hold,
            "live legacy session in the env root holds the spawn"
        );
        assert_eq!(
            spawn_guard(&[repo], "/env/1", Slot::Dev, NOW),
            SpawnGuard::Hold,
            "live session in repo/ holds the spawn"
        );
    }

    #[test]
    fn neighbouring_row_and_nested_repo_directory_never_hold() {
        let neighbour = sighting("s1", "/env/10/repo", "", "", NOW - 60_000);
        let nested = sighting("s2", "/env/1/repo/child", "", "", NOW - 60_000);
        assert_eq!(
            spawn_guard(&[neighbour, nested], "/env/1", Slot::Dev, NOW),
            SpawnGuard::Allow,
            "prefix match must not leak to a neighbouring row or nested path"
        );
    }

    #[test]
    fn known_by_id_even_with_finished_outcome() {
        let done = sighting("ses_x", ENV, "", "succeeded", NOW - 3_600_000);
        assert!(
            sighting_known(&[done], "ses_x"),
            "сессия в списке исполнителя — Dead-проба солгала, irrespective финала"
        );
    }

    #[test]
    fn slot_agent_names_bind_families() {
        // #1300: дев-семья несёт явного developer (пин агента слота)
        assert_eq!(slot_agent_name(Slot::Dev), "developer");
        assert_eq!(slot_agent_name(Slot::Design), "developer");
        assert_eq!(slot_agent_name(Slot::PlanReview), "plan-reviewer");
        assert_eq!(slot_agent_name(Slot::ResultReview), "code-quality-reviewer");
        assert_eq!(slot_agent_name(Slot::Test), "tester");
        // семья дев-слота — две формы имени: явный пин и легаси-пустое
        // (сессии, рождённые до #1300); ревью-семья пустым не матчится
        assert!(slot_agent_matches(Slot::Dev, "developer"));
        assert!(slot_agent_matches(Slot::Dev, ""));
        assert!(!slot_agent_matches(Slot::Dev, "analyst"));
        assert!(!slot_agent_matches(Slot::Dev, "plan-reviewer"));
        assert!(slot_agent_matches(Slot::PlanReview, "plan-reviewer"));
        assert!(!slot_agent_matches(Slot::PlanReview, ""));
        assert!(!slot_agent_matches(Slot::PlanReview, "developer"));
    }
}
