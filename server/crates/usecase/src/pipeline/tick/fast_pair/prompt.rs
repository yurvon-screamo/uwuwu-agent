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
/// Маркер промпта финиша батча (uwuwu#3398, #3459): мерж PR руками
/// девелопера пары; строки остаются в Review владельца.
pub const FAST_PAIR_FINISH_MARKER: &str = "Fast pair finish (project";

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
         Session home: {home} — the working directory of this session is fixed for the project and never \
         moves; address the batch env by absolute path ({env}). Never modify the session home \
         (the project master checkout): no edits, no qlty, no formatters there — the checkout for \
         work and drafts is the batch env, scratch files go to {env}/scratch.\n\
         Never call task_claim: rows of the pair live without a slot cell, the pair session is their carrier.\n\
         Comment channels (#2399): your stage pair channel is «dev» — verdicts and pair discussion go via \
         task_comment with channel: \"dev\" passed explicitly; questions/reports to the owner go to channel: \"user\". \
         Read context with task_get(…, comments_channel: \"dev\") for the pair and comments_channel: \"user\" for the owner thread.\n\
         Pass session (echo $OPENCODE_SESSION_ID) in every task_comment.\n",
        project = ctx.bp.project,
        anchor = b.anchor,
        board = ctx.bp.board,
        home = ctx.bp.checkout,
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
         - Do not merge here and do not set Done: after the reviewer's approve the factory sends you \
         a finish prompt (Fast pair finish) — you merge the batch PR there and leave the rows in \
         Review for the owner (uwuwu#3459).\n\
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

/// Промпт финиша батча (uwuwu#3398): одобренные строки возвращаются
/// девелоперу — он мержит PR и оставляет строки в Review владельца (#3459).
pub(super) fn finish_prompt(ctx: &PairCtx<'_>, b: &FastBatch, approved: &[u64]) -> String {
    let branch = format!("work/task-{}", b.anchor);
    // PR батча ищется по всем строкам батча на ветке батча, не только по
    // одобренным (uwuwu#3586): иначе «PR cell empty» при живом PR у соседней
    // строки батча.
    let pr = ctx
        .rows
        .iter()
        .find(|t| {
            b.tasks.contains(&t.number())
                && t.branch().is_none_or(|x| x.as_str() == branch)
                && t.pr().is_some()
        })
        .and_then(|t| t.pr().map(|p| p.as_str().to_string()))
        .unwrap_or_else(|| "(PR cell empty — open the batch PR now)".into());
    let own: Vec<u64> = approved
        .iter()
        .copied()
        .filter(|n| {
            ctx.rows
                .iter()
                .any(|t| t.number() == *n && t.branch().is_some_and(|x| x.as_str() != branch))
        })
        .collect();
    let mut own_list = list(ctx, &own);
    if own_list.is_empty() {
        own_list = "- (none)\n".into();
    }
    // uwuwu#3586: припаркованные строки батча поименованы в промпте финиша —
    // их код едет тем же PR; молчание здесь = мерж без записи в строках.
    let parked = in_status(ctx, b, Status::NeedsAttention);
    let mut parked_list = list(ctx, &parked);
    if parked_list.is_empty() {
        parked_list = "- (none)\n".into();
    }
    format!(
        "{}\
         Rows approved by the reviewer — finish them now (uwuwu#3398: the batch is yours to merge):\n{approved}\
         Parked by the owner's attention (context; do not touch):\n{parked_list}\
         Batch PR: {pr}\n\
         Of these, rows on their own branch with their own PR (merge each by its own PR):\n{own_list}\
         Work per agents/developer.md, section «Мастер-пара»:\n\
         - Merge the batch PR yourself ({pr}) after the CI verdict is green on the final head (pr_status) \
         and the delta probe passes; a merge already done is not repeated. The automerge daemon does \
         not merge the rows of a pair.\n\
         - After the merge leave every listed row in «Review» for the owner (uwuwu#3459): do NOT call \
         task_close and do NOT set Done — Done is the owner's acceptance, not yours. Per row the finish \
         transaction is tools.uwuwu.task_edit({{number: N, project: \"{project}\", automerge: false}}) \
         plus a report comment (channel \"user\"): PR merged, row left in Review for the owner.\n\
         - A row that cannot be merged (red CI, conflict, a delta problem) — fix it on the batch branch, push, \
         and set the row back to «Result review» (do not merge until it is approved again).\n\
         - A question to the owner about a row — comment (channel \"user\") and «Needs attention» for that \
         row alone, and DO NOT merge the batch PR: an unreviewed row's changes ride the same branch \
         (uwuwu#3468). The finish prompt returns after the owner's answer and the row's approval.\n\
         - Before merging, re-read every batch row (task_get): if any row of the batch now stands in \
         «Needs attention», «Result review» or «In Progress» (parked after this prompt was built), \
         DO NOT merge — its changes ride the same PR unreviewed (uwuwu#3586, origa PR #1311).\n\
         ⚠ Turn contract: your session SLEEPS after the reply; every listed row is merged and left in \
         «Review» (automerge off), or back in «Result review», or in «Needs attention» with the batch PR \
         NOT merged, before you end the turn.\n",
        head(FAST_PAIR_FINISH_MARKER, ctx, b, "developer"),
        approved = list(ctx, approved),
        own_list = own_list,
        project = ctx.bp.project,
    )
}
