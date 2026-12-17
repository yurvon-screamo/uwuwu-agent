//! Событие мягкого пинга (#2687): выборка новейшего пропущенного
//! держателем коммента и его рендер в lead пинга. Вынесено из
//! `stall_action` (ревью результата #2687): выборка и рендер события —
//! отдельная ответственность, а не часть действия сталл-раунда.

use super::actions::{tail_after_seen, wakeup_delivers_to};
use super::tick::{BoardPlan, TickUseCase};
use crate::naming;
use crate::ports::CommentChannel;
use uwuwu_domain::{Slot, Task};

/// Событие мягкого пинга (#2687): новейший доставляемый коммент, который
/// держатель ходами ещё не видел, плюс HEAD ветки на момент пинга.
pub(crate) struct SoftPingEvent {
    channel: CommentChannel,
    actor_kind: String,
    id: String,
    headline: String,
    head: Option<String>,
}

/// Строка-событие коммента (#2687): строка вердикта «Статус: …» из тела —
/// канон отчёта тестера (шаг 7 `agents/tester.md`); нет такой строки —
/// первая непустая строка тела.
fn event_headline(body: &str) -> String {
    let line = body
        .lines()
        .find(|l| l.trim_start().starts_with("Статус:"))
        .or_else(|| body.lines().find(|l| !l.trim().is_empty()))
        .unwrap_or("");
    line.trim().chars().take(300).collect()
}

/// Lead ветки с названным событием (#2687): событие и HEAD вместо общего
/// lead — фраза «before this stage's first turn» здесь не печатается.
pub(crate) fn event_lead(event: &SoftPingEvent) -> String {
    let channel = naming::channel_name(event.channel);
    let actor = if event.actor_kind.is_empty() {
        String::new()
    } else {
        format!(", {}", event.actor_kind)
    };
    let head = match &event.head {
        Some(head) => format!("branch HEAD: {head}"),
        None => "HEAD unknown".to_string(),
    };
    format!(
        "since your last turn a new comment arrived (channel {channel}{actor}, \
         comment {}): \"{}\"; {head} — read the task feed before the \
         transition; full text via task_get(…, comments_channel: \"{channel}\")",
        event.id, event.headline,
    )
}

impl TickUseCase {
    /// Выборка события мягкого пинга (#2687 срез 3): новейший коммент после
    /// последней активности держателя (вердикт тестера публикуется ДО
    /// перевода статуса, поэтому окно — от активности, не от входа), не
    /// свой (`slice_self_echo`), не addressed. Без активности — хвост
    /// после seen-курсора слота и сессии. Выбранный коммент проверяется
    /// тем же `wakeup_delivers_to`, что и будильник: недоставляемый —
    /// отсутствие события (общий lead), более старый не выбирается.
    /// Новейший системный пост (автопинг/дайджест гейта) — тоже отсутствие
    /// события, без fallback на более старый. Отказ чтения комментов —
    /// None (пинг не блокируется); HEAD берётся существующей пробой
    /// (`head_sha_of`), None там — «HEAD unknown».
    pub(crate) async fn ping_event_of(
        &self,
        board: &BoardPlan,
        task: &Task,
        slot: Slot,
        session: &str,
        last_activity: Option<u64>,
    ) -> Option<SoftPingEvent> {
        let comments = match self.board.latest_comments(task.number()).await {
            Ok(comments) => comments,
            Err(e) => {
                tracing::warn!(
                    event = "stall.ping_event_read_failed",
                    number = task.number(),
                    error = %e,
                    "Событие пинга недоступно: чтение комментариев упало — общий lead"
                );
                return None;
            }
        };
        let spawned_at = self.state.last_spawn_ms(&board.board, task.number(), slot);
        let window = match last_activity {
            Some(at) => comments
                .into_iter()
                .filter(|c| c.created_ms > at)
                .collect::<Vec<_>>(),
            None => {
                let seen =
                    self.state
                        .last_comment_id_for(&board.board, task.number(), slot, session);
                tail_after_seen(comments, seen.as_deref(), spawned_at)
            }
        };
        let foreign = self.slice_self_echo(task.number(), &window, last_activity, spawned_at);
        let candidate = foreign.into_iter().rfind(|c| {
            !self
                .state
                .addressed_comment(&board.board, task.number(), &c.id)
        })?;
        if candidate.channel == CommentChannel::System
            || !wakeup_delivers_to(candidate.channel, slot)
        {
            return None;
        }
        let head = self.head_sha_of(board, task).await;
        Some(SoftPingEvent {
            channel: candidate.channel,
            actor_kind: candidate.actor_kind.clone(),
            id: candidate.id.clone(),
            headline: event_headline(&candidate.body),
            head,
        })
    }
}
