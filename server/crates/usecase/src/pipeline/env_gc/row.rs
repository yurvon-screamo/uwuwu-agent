//! Исполнение прохода env-gc (#1431, батч #1526): гарды сессий,
//! перепроба носителя перед диспатчем, сбор вердикт-грамматики
//! «ENV-GC <row> <verb>» из stdout shell-сообщения (parse-all).

use std::time::Instant;

use super::{EnvGcGone, EnvGcOutcome, EnvGcResidue, ResidueVerdict};
use crate::router::Gateway;
use uwuwu_domain::{sighting_is_live, SessionSighting, Task};

/// Вердикт скрипта (грамматика «ENV-GC <row> <verb>»).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdict {
    Swept,
    Untracked,
    Dirty,
    NoRepo,
    Foreign,
    Absent,
    /// Снос не доведён; деталь в скобках вердикт-строки («worktree
    /// remove», «status», …) — поле `detail` события (#2848).
    Fail(Option<String>),
}

impl Verdict {
    fn parse(verb: &str) -> Option<Self> {
        match verb {
            "SWEPT" => Some(Self::Swept),
            "UNTRACKED" => Some(Self::Untracked),
            "DIRTY" => Some(Self::Dirty),
            "NOREPO" => Some(Self::NoRepo),
            "FOREIGN" => Some(Self::Foreign),
            "ABSENT" => Some(Self::Absent),
            "FAIL" => Some(Self::Fail(None)),
            _ => None,
        }
    }
}

/// Вердикт строки в тексте user-сообщения (строка «ENV-GC <row> <verb>»).
/// Точный матч по токенам — «ENV-GC 143» не матчится в чужом
/// «ENV-GC 1431 SWEPT» (префиксные row-id одного батча).
fn parse_verdict(text: &str, row: &str) -> Option<Verdict> {
    text.lines().find_map(|line| {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        match (tokens.first(), tokens.get(1), tokens.get(2)) {
            (Some(&"ENV-GC"), Some(&r), Some(&verb)) if r == row => {
                Verdict::parse(verb).map(|v| match v {
                    Verdict::Fail(_) => Verdict::Fail(verdict_detail(&tokens)),
                    other => other,
                })
            }
            _ => None,
        }
    })
}

/// Деталь FAIL-вердикта: остаток строки после глагола, скобки сняты
/// («ENV-GC 42 FAIL (worktree remove)» → «worktree remove», #2848).
/// Без хвоста (или пустой хвост) — None.
fn verdict_detail(tokens: &[&str]) -> Option<String> {
    if tokens.len() <= 3 {
        return None;
    }
    let joined = tokens[3..].join(" ");
    let stripped = joined
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(&joined);
    let detail = stripped.trim();
    (!detail.is_empty()).then(|| detail.to_string())
}

/// Session sightings in the row's env: exact env root and repo paths.
/// Legacy sessions live in the root, new ones in repo/ — the same exact
/// matching semantics as guard.rs, without normalisation.
fn sessions_in_env<'a>(
    sightings: &'a [SessionSighting],
    env_root: &str,
    number: u64,
) -> Vec<&'a SessionSighting> {
    let root = format!("{env_root}/{number}");
    let repo = format!("{root}/repo");
    sightings
        .iter()
        .filter(|s| s.directory == root || s.directory == repo)
        .collect()
}

/// Контекст pre-flight строки: общее для всех целей доски, не
/// дублируется аргументами (clippy too_many_arguments).
pub(super) struct PreflightCtx<'a> {
    pub board: &'a dyn crate::ports::TaskBoardRepo,
    pub sessions: &'a Gateway,
    pub board_name: &'a str,
    pub env_root: &'a str,
    pub sightings: &'a [SessionSighting],
    pub now_ms: u64,
}

/// Pre-flight строки без команд: ревалидация статуса носителя (TOCTOU
/// ревайва #1431) → гарды сессий в env → гашение завершённых сессий.
/// Готовая строка — в батч диспатча; пропущенная — в счётчики.
pub(super) async fn preflight_row<'a>(
    ctx: &PreflightCtx<'a>,
    task: &'a Task,
    out: &mut EnvGcOutcome,
    ready: &mut Vec<&'a Task>,
) {
    let number = task.number();
    // Ревалидация перед диспатчем (TOCTOU ревайва #1431): возрождённая
    // владельцем строка (fast-track Done → In Progress) отсекается.
    // Проба недоступна — fail-safe skip («не знаю» ≠ «можно сносить»).
    match ctx.board.row_status(ctx.board_name, number).await {
        Ok(Some(st)) if !st.is_terminal() => {
            out.revoked += 1;
            tracing::info!(
                event = "env.revoked",
                board = ctx.board_name,
                number,
                "строка возрождена после снапшота — снос отменён"
            );
            return;
        }
        Ok(_) => {}
        Err(e) => {
            out.failed += 1;
            tracing::warn!(
                event = "env.gc_fail",
                board = ctx.board_name,
                number,
                error = %e,
                "Проба статуса недоступна — строка переедет следующим проходом"
            );
            return;
        }
    }
    let env_sessions = sessions_in_env(ctx.sightings, ctx.env_root, number);
    // Гард 2: живая сессия в env — строка переедет следующим проходом.
    if env_sessions
        .iter()
        .any(|s| sighting_is_live(s, ctx.now_ms, crate::runtime_values::slot_session_live_ms()))
    {
        out.held_live += 1;
        tracing::info!(
            event = "env.gc.held",
            board = ctx.board_name,
            number,
            "живая сессия в env — снос отложен"
        );
        return;
    }
    // Гард 3: завершённые сессии, числящиеся в env, гасятся перед сносом
    // (ADR-041 «терминируются сессии»; 404 — идемпотентно ок).
    for s in env_sessions
        .iter()
        .filter(|s| !sighting_is_live(s, ctx.now_ms, crate::runtime_values::slot_session_live_ms()))
    {
        if let Err(e) = ctx.sessions.delete_session(&s.id).await {
            tracing::warn!(
                event = "env.session_delete_failed",
                board = ctx.board_name,
                number,
                error = %e,
                "Сессия не погашена — снос продолжается (сессия с финалом)"
            );
        }
    }
    ready.push(task);
}

/// Перепроба статуса готовой строки непосредственно перед диспатчем
/// (#1526, ревью раунд 3): pre-flight — N последовательных проб, stalled
/// проба устаревает ранние строки; перепроба сужает окно «проба → снос».
/// Свежее чтение носителя мимо write-through-кеша и items-индекса
/// (`fresh_row_status`, #1437): обычная проба до истечения [github] items_ttl_secs
/// возвращает кеш-ячейку, ревайв между циклами остался бы невидим
/// (ревью кода раунд 1, Common-4). Возрождённая строка выбывает из батча.
pub(super) async fn revalidate_row<'a>(
    board: &dyn crate::ports::TaskBoardRepo,
    board_name: &str,
    task: &'a Task,
    out: &mut EnvGcOutcome,
    batch: &mut Vec<&'a Task>,
) {
    let number = task.number();
    match board.fresh_row_status(board_name, number).await {
        Ok(Some(st)) if st.is_terminal() => batch.push(task),
        Ok(Some(_)) => {
            out.revoked += 1;
            tracing::info!(
                event = "env.revoked",
                board = board_name,
                number,
                "строка возрождена между pre-flight и диспатчем — из батча"
            );
        }
        Ok(None) => batch.push(task),
        Err(e) => {
            out.failed += 1;
            tracing::warn!(
                event = "env.gc_fail",
                board = board_name,
                number,
                error = %e,
                "Перепроба статуса недоступна — строка переедет следующим проходом"
            );
        }
    }
}

/// Сбор вердиктов батча: один прямой shell-зов скрипта сноса и parse-all
/// его stdout по готовым строкам. POST /session/:id/shell синхронен —
/// 204 после завершения shell-блока, user-сообщений и LLM-поворота нет
/// (slash-команда вырезана #1526: мусорные сессии «ENV-GC …» в листинге
/// исполнителя). Исходы (пин Design #1526):
/// Ok(Some) → parse-all (недостающие — failed, каждый WARN env.gc_fail);
/// Ok(None) — дедлайн истёк без завершённого shell-сообщения → все
/// failed + WARN env.verdict_read_failed + per-row WARN env.gc_fail;
/// Err — транспортный отказ → все failed + WARN env.verdict_read_failed
/// (не подмешивается в «снос не доведён» — класс #1506).
pub(super) struct VerdictCtx<'a> {
    pub sessions: &'a Gateway,
    pub bootstrap: &'a str,
    pub board_name: &'a str,
    pub targets: &'a [&'a Task],
    pub gone: &'a EnvGcGone,
    pub residue: &'a EnvGcResidue,
    pub now_ms: u64,
    pub out: &'a mut EnvGcOutcome,
    /// Бюджет POST и путь скрипта — из `[pipeline]` (uwuwu#1798).
    pub deadline_ms: u64,
    pub script: &'a str,
}

pub(super) async fn collect_verdicts(ctx: &mut VerdictCtx<'_>) {
    let sessions = ctx.sessions;
    let bootstrap = ctx.bootstrap;
    let board_name = ctx.board_name;
    let targets = ctx.targets;
    let gone = ctx.gone;
    let out = &mut *ctx.out;
    let command = batch_command(ctx.script, targets);
    let started = Instant::now();
    let output = match sessions
        .run_shell(bootstrap, &command, ctx.deadline_ms)
        .await
    {
        Ok(output) => {
            out.dispatched += targets.len();
            output
        }
        Err(e) => {
            // Транспортный отказ: скрипт мог не стартовать вовсе —
            // ждать нечего; все строки батча переедут следующим проходом.
            // elapsed у бюджета — маршрут режет длинный запрос (детектор
            // «Риски» плана), мгновенный — носитель недоступен.
            out.failed += targets.len();
            tracing::warn!(
                event = "env.gc_fail",
                board = board_name,
                elapsed_ms = started.elapsed().as_millis() as u64,
                budget_ms = ctx.deadline_ms,
                batch = targets.len(),
                error = %e,
                "Скрипт сноса не исполнен — батч переедет следующим проходом"
            );
            return;
        }
    };
    let Some(text) = output else {
        tracing::warn!(
            event = "env.verdict_read_failed",
            board = board_name,
            batch = targets.len(),
            "Shell-батч не дал завершённого вывода за дедлайн — вердикты не собраны"
        );
        for t in targets {
            tracing::warn!(
                event = "env.gc_fail",
                board = board_name,
                number = t.number(),
                "Вердикта нет за дедлайн — переедет следующим проходом"
            );
        }
        out.failed += targets.len();
        return;
    };
    for t in targets {
        let row = t.number().to_string();
        match parse_verdict(&text, &row) {
            Some(Verdict::Swept) => {
                gone.mark_gone(board_name, t.number(), t.closed_at());
                ctx.residue.clear_row(board_name, t.number());
                out.swept += 1;
                tracing::info!(
                    event = "env.swept",
                    board = board_name,
                    number = t.number(),
                    "env снесён"
                );
            }
            Some(Verdict::Untracked) => {
                gone.mark_gone(board_name, t.number(), t.closed_at());
                ctx.residue.clear_row(board_name, t.number());
                out.untracked += 1;
                tracing::info!(
                    event = "env.untracked_swept",
                    board = board_name,
                    number = t.number(),
                    "env снесён: только untracked-грязь (#2359 NFT-3)"
                );
            }
            Some(Verdict::Dirty) => {
                out.dirty += 1;
                tracing::info!(
                    event = "env.dirty",
                    board = board_name,
                    number = t.number(),
                    "env грязный — не снесён, разбор владельца по логам"
                );
                record_residue(
                    ctx.residue,
                    board_name,
                    t,
                    ResidueVerdict::Dirty,
                    ctx.now_ms,
                );
            }
            Some(Verdict::NoRepo) => {
                out.norepo += 1;
                tracing::info!(
                    event = "env.norepo",
                    board = board_name,
                    number = t.number(),
                    "env без repo — не снесён, ручной разбор"
                );
                record_residue(
                    ctx.residue,
                    board_name,
                    t,
                    ResidueVerdict::NoRepo,
                    ctx.now_ms,
                );
            }
            Some(Verdict::Foreign) => {
                out.foreign += 1;
                tracing::info!(
                    event = "env.foreign",
                    board = board_name,
                    number = t.number(),
                    "env не принадлежит чекауту проекта — не снесён"
                );
                record_residue(
                    ctx.residue,
                    board_name,
                    t,
                    ResidueVerdict::Foreign,
                    ctx.now_ms,
                );
            }
            Some(Verdict::Absent) => {
                gone.mark_gone(board_name, t.number(), t.closed_at());
                ctx.residue.clear_row(board_name, t.number());
                out.absent += 1;
                tracing::info!(
                    event = "env.absent",
                    board = board_name,
                    number = t.number(),
                    "env уже отсутствует"
                );
            }
            Some(Verdict::Fail(detail)) => {
                // #2848: FAIL — эпизод остатка, как DIRTY/NOREPO/FOREIGN:
                // warn с деталью только на первом проходе ключа, повторы
                // молча в repeats completed-сводки (иначе строка без
                // диагноза шумит warn'ом каждый проход, пока env жив).
                out.failed += 1;
                let first_episode =
                    record_residue(ctx.residue, board_name, t, ResidueVerdict::Fail, ctx.now_ms);
                if first_episode || t.closed_at().is_none() {
                    tracing::warn!(
                        event = "env.gc_fail",
                        board = board_name,
                        number = t.number(),
                        detail = detail.as_deref().unwrap_or("без детали"),
                        "Снос не доведён (FAIL скрипта) — переедет следующим проходом"
                    );
                }
            }
            None => {
                out.failed += 1;
                tracing::warn!(
                    event = "env.gc_fail",
                    board = board_name,
                    number = t.number(),
                    "Снос не доведён (вердикта нет в батч-сообщении) — переедет следующим проходом"
                );
            }
        }
    }
}

/// Эпизод остатка (#2359 срез 2): запись в след процесса; warn
/// `env.gc_residue` — только на первом эпизоде ключа (board, number,
/// closed_at), повторы инкрементят repeats молча (их видно в полях
/// residue/residue_repeats completed-сводки).
fn record_residue(
    residue: &EnvGcResidue,
    board_name: &str,
    task: &Task,
    verdict: ResidueVerdict,
    now_ms: u64,
) -> bool {
    let first_episode = residue.record(board_name, task.number(), task.closed_at(), verdict);
    if first_episode {
        let age_hours = task
            .closed_at()
            .map(|closed_at| now_ms.saturating_sub(closed_at) / 3_600_000)
            .unwrap_or(0);
        tracing::warn!(
            event = "env.gc_residue",
            board = board_name,
            number = task.number(),
            verdict = verdict.name(),
            age_hours,
            "env-остаток: вердикт скрипта не даёт снести env закрытой строки \
             (первый эпизод в процессе; размер даёт инвентаризация крона)"
        );
    }
    first_episode
}

/// Команда батча: прямой вызов скрипта в cwd bootstrap-сессии (чекаут).
/// Путь абсолютный $HOME-формой — как был в шаблоне slash-команды:
/// носитель скрипта не зависит от доски, cwd нужен только
/// ownership-гарду worktree.
fn batch_command(script: &str, targets: &[&Task]) -> String {
    let rows: Vec<String> = targets.iter().map(|t| t.number().to_string()).collect();
    format!("{script} sweep {}", rows.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fail_verdict_carries_parenthesized_detail() {
        // #2848: деталь ветки FAIL доезжает до поля detail события.
        assert_eq!(
            parse_verdict("ENV-GC 42 FAIL (worktree remove)", "42"),
            Some(Verdict::Fail(Some("worktree remove".to_string())))
        );
        assert_eq!(
            parse_verdict("ENV-GC 42 FAIL (rm -rf не довёл)", "42"),
            Some(Verdict::Fail(Some("rm -rf не довёл".to_string())))
        );
        assert_eq!(
            parse_verdict("ENV-GC 42 FAIL", "42"),
            Some(Verdict::Fail(None))
        );
    }

    #[test]
    fn verdict_tokens_stay_exact_and_other_verbs_ignore_tail() {
        assert_eq!(
            parse_verdict("ENV-GC 1431 SWEPT", "143"),
            None,
            "префиксный row-id чужой строки не матчится"
        );
        assert_eq!(
            parse_verdict("ENV-GC 42 SWEPT extra", "42"),
            Some(Verdict::Swept)
        );
        assert_eq!(parse_verdict("no verdicts here", "42"), None);
    }
}
