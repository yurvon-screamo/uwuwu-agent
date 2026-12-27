//! Промпты пары: маркер `Fast pair batch (project, anchor)` — контракт
//! мок-стенда (`mock_opencode::stage_action_of_prompt`), как у волны
//! аналитика (#1607). Сервер шлёт данные, маркер и указатель; методика
//! стадии — в дефе агента.

use super::PairCtx;
use crate::ports_fast_pair::FastBatch;
use uwuwu_domain::Status;

/// Дословный маркер промпта девелопера пары (классификация мока).
pub const FAST_PAIR_DEV_MARKER: &str = "Fast pair batch (project";
/// Маркер промпта ревьювера пары.
pub const FAST_PAIR_REVIEW_MARKER: &str = "Fast pair review (project";

fn list(ctx: &PairCtx<'_>, numbers: &[u64]) -> String {
    numbers
        .iter()
        .filter_map(|n| ctx.rows.iter().find(|t| t.number() == *n))
        .map(|t| format!("- #{} «{}»\n", t.number(), t.title()))
        .collect()
}

fn in_status(ctx: &PairCtx<'_>, b: &FastBatch, status: Status) -> Vec<u64> {
    let mut v: Vec<u64> = b
        .tasks
        .iter()
        .copied()
        .filter(|n| {
            ctx.rows
                .iter()
                .any(|t| t.number() == *n && t.status() == status)
        })
        .collect();
    v.sort_unstable();
    v
}

fn head(marker: &str, ctx: &PairCtx<'_>, b: &FastBatch, agent: &str) -> String {
    format!(
        "{marker} {project}, anchor #{anchor}) — board «{board}».\n\
         You are the master {agent} of the fast pair (one long-lived session per project, uwuwu#3258): \
         fast rows of this board come to you in batches — one branch, one PR per batch.\n\
         Methodology: agents/{agent}.md (loaded by opencode as your agent definition), section «Мастер-пара».\n\
         Batch env: {env} — branch work/task-{anchor}; the Branch cell is already set on every row of the batch.\n\
         Never call task_claim: rows of the pair live without a slot cell, the pair session is their carrier.\n\
         Comment channels (#2399): your stage pair channel is «dev» — verdicts and pair discussion go via \
         task_comment with channel: \"dev\" passed explicitly; questions/reports to the owner go to channel: \"user\". \
         Read context with task_get(…, comments_channel: \"dev\") for the pair and comments_channel: \"user\" for the owner thread.\n\
         Pass session (echo $OPENCODE_SESSION_ID) in every task_comment.\n",
        project = ctx.bp.project,
        anchor = b.anchor,
        board = ctx.bp.board,
        env = ctx.bp.env_repo_dir(b.anchor),
    )
}

pub(super) fn dev_prompt(ctx: &PairCtx<'_>, b: &FastBatch, work: &[u64]) -> String {
    let approved = in_status(ctx, b, Status::UserReview);
    let parked = in_status(ctx, b, Status::NeedsAttention);
    let mut approved_list = list(ctx, &approved);
    if approved_list.is_empty() {
        approved_list = "- (none)\n".into();
    }
    let mut parked_list = list(ctx, &parked);
    if parked_list.is_empty() {
        parked_list = "- (none)\n".into();
    }
    format!(
        "{}\
         Rows in progress — do them now, all in the one batch branch:\n{work}\
         Already approved by the reviewer (context; their code must stay green):\n{approved_list}\
         Parked by the owner's attention (context; do not touch):\n{parked_list}\
         Work per agents/developer.md for each row of the batch inside {env}.\n\
         - One PR for the whole batch: open it once, then set the same PR URL on every row \
         (tools.uwuwu.task_edit({{number: N, project: \"{project}\", pr: <url>}})).\n\
         - A row is done → report comment (channel \"user\") and set its status to «Result review» \
         (tools.uwuwu.task_edit({{number: N, project: \"{project}\", status: \"Result review\"}})). \
         The reviewer is woken by the factory when rows reach Result review — do not address the reviewer yourself.\n\
         - A question to the owner → comment (channel \"user\") and set that row alone to «Needs attention»; \
         the rest of the batch keeps going. If the owner answers, the row returns to this batch.\n\
         - Reviewer's request_changes returns a row to In Progress: fix it in the same branch, push, \
         set the row back to «Result review».\n\
         - A row on its own branch (own PR) that the reviewer returned to In Progress: fix it on the \
         batch branch, close its old PR, set the batch PR on the row.\n\
         - Do not merge: the automerge daemon merges the batch PR when no row is in work.\n\
         ⚠ Turn contract: your session SLEEPS after the reply. Close the transaction for every row you \
         touched: status transition, or a question + Needs attention, or a background command still \
         running (end the turn with a one-line interim text naming the command).\n",
        head(FAST_PAIR_DEV_MARKER, ctx, b, "developer"),
        work = list(ctx, work),
        env = ctx.bp.env_repo_dir(b.anchor),
        project = ctx.bp.project,
    )
}

pub(super) fn review_prompt(ctx: &PairCtx<'_>, b: &FastBatch, review: &[u64]) -> String {
    let approved = in_status(ctx, b, Status::UserReview);
    let mut approved_list = list(ctx, &approved);
    if approved_list.is_empty() {
        approved_list = "- (none)\n".into();
    }
    let branch = format!("work/task-{}", b.anchor);
    let (own, _batch): (Vec<u64>, Vec<u64>) = review.iter().copied().partition(|n| {
        ctx.rows
            .iter()
            .any(|t| t.number() == *n && t.branch().is_some_and(|x| x.as_str() != branch))
    });
    let mut own_list = list(ctx, &own);
    if own_list.is_empty() {
        own_list = "- (none)\n".into();
    }
    format!(
        "{}\
         Rows to review now (the whole batch round):\n{review}\
         Of these, rows on their own branch with their own PR (review each by its own PR; the batch PR does not carry them):\n{own_list}\
         Approved in an earlier round of this batch (context): check the push delta made after their \
         approve; if that delta breaks an approved row, return it to In Progress with request_changes:\n{approved}\
         Work per agents/code-quality-reviewer.md for every row of the batch round: one review of the \
         batch PR, a verdict per row.\n\
         - approve → tools.uwuwu.task_edit({{number: N, project: \"{project}\", status: \"Review\", verdict: \"approve\"}}) \
         (a lite/fast row requires verdict: approve in the same call, #2279).\n\
         - request_changes → tools.uwuwu.task_edit({{number: N, project: \"{project}\", status: \"In Progress\", verdict: \"request_changes\"}}); \
         the factory wakes the developer with the rows to fix — do not address the developer yourself.\n\
         - Post the review report comment (channel \"dev\") before the transitions.\n\
         ⚠ Turn contract: your session SLEEPS after the reply; every row listed above gets a verdict \
         before you end the turn.\n",
        head(FAST_PAIR_REVIEW_MARKER, ctx, b, "code-quality-reviewer"),
        review = list(ctx, review),
        approved = approved_list,
        own_list = own_list,
        project = ctx.bp.project,
    )
}
