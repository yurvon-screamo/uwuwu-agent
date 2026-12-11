use super::*;
use crate::ports::SessionInfo;

pub(crate) struct RunScan {
    pub(super) per_exec: Vec<(String, UsecaseResult<Vec<SessionInfo>>)>,
    pub(super) scan: Vec<SessionInfo>,
    pub(super) sight_by_executor: HashMap<String, Option<Vec<SessionSighting>>>,
    pub(super) any_ok: bool,
    pub(super) fallback_active: usize,
}

impl TickUseCase {
    pub(crate) async fn run_read_boards<'a>(
        &self,
        plan: &'a TickPlan,
        out: &mut TickOutcome,
    ) -> UsecaseResult<Vec<(&'a BoardPlan, Vec<Task>)>> {
        // CUP-кап глобальный по проектам (канон #1133): активные строки
        // считаются по всем доскам до обхода, не per-board
        let mut boards = Vec::with_capacity(plan.boards.len());
        for board in &plan.boards {
            // Изоляция фейла доски (#1503): 502 одной доски не роняет тик —
            // её строки пропускаются до следующего прохода (poll 180 c),
            // транспортный ретрай нижнего уровня уже стоит (#1330).
            // Прецеденты деградации: enrich.failed (#1163), analyst
            // board_failed; полный отказ — гард ниже.
            let tasks = match self.board.read_board(&board.board).await {
                Ok(tasks) => tasks,
                Err(e) => {
                    out.boards_failed.push(board.board.clone());
                    tracing::warn!(
                        event = "board.read_failed",
                        board = %board.board,
                        error = %e,
                        "Снапшот доски не прочитан — строки пропущены до следующего тика"
                    );
                    continue;
                }
            };
            out.rows_total += tasks.len();
            boards.push((board, tasks));
        }
        // Гвард полного отказа (#1503): не прочитана ни одна доска плана —
        // tick.failed как раньше, изоляция не маскирует отказ «успешным»
        // пустым тиком. Ошибка называет весь состав упавших досок.
        if boards.is_empty() && !plan.boards.is_empty() {
            return Err(UsecaseError::Board(format!(
                "все доски плана не прочитаны: {}",
                out.boards_failed.join(", ")
            )));
        }
        Ok(boards)
    }

    pub(crate) async fn run_enrich(&self, boards: &mut [(&BoardPlan, Vec<Task>)]) -> HashSet<u64> {
        // Enrichment: snapshot Projects v2 не несёт глобальных полей issue
        // (сессии/ветка/PR) — строки действующих стадий дотягиваем одним
        // REST-зовом каждая. Без этого тик не видит сессию стадии:
        // wakeup недостижим, needs_spawn вечен → спавн-дубли и недоставленные
        // комменты (инцидент ночи 15-16.11). Отказ enrichment (#1163):
        // строка пропускается тиком — решение по невидимым ячейкам
        // (сессия всегда None) и есть механизм дубль-спавнов.
        let mut enrich_failed: HashSet<u64> = HashSet::new();
        for (bp, tasks) in boards.iter_mut() {
            for t in tasks.iter_mut() {
                // stage-строки (wakeup/needs_spawn) + Review-строки
                // (автомерж: PR/ветка — глобальные поля, без enrichment
                // автомерж слеп — PR #338/#339 висели немержеными)
                if t.stage_slot().is_some() || t.status() == Status::UserReview {
                    match self.board.issue_fields(t.number()).await {
                        Ok(f) => t.apply_fields(f),
                        Err(e) => {
                            tracing::warn!(
                                event = "enrich.failed",
                                number = t.number(),
                                error = %e,
                                "issue_fields enrichment — строка пропущена до следующего тика"
                            );
                            enrich_failed.insert(t.number());
                        }
                    }
                }
            }
            let _ = bp;
        }
        enrich_failed
    }

    pub(crate) async fn run_scan(
        &self,
        boards: &[(&BoardPlan, Vec<Task>)],
        out: &mut TickOutcome,
    ) -> RunScan {
        // CUP единый (#1231) с деградацией по исполнителю (#1450):
        // отказ одного исполнителя больше не обнуляет зрение конвейера.
        // Кап = реальный busy union-списка ЖИВЫХ исполнителей; отказной
        // вклад не даёт — его строки держит слепой hold (#1263), спавн
        // к нему невозможен, а занятые слоты мертвы вместе с ним.
        // Бывший strict-фолбэк («любой отказ → статусный счёт всех
        // досок») при одном офлайн-ноуте морозил весь конвейер: 37
        // активных строк при капе 7 = сутки spawns=0 (инцидент 21.11).
        // Гард спавна читает список СВОЕГО исполнителя (sight_by_executor,
        // #1263): живая сирота отказного исполнителя спрятана от дубль-
        // спавна слепотой его проектов, а не глобальным параличом.
        let per_exec = self.sessions.list_sessions_per_executor().await;
        // Контракт слияния — одна точка с роутером (router::merge_reachable,
        // ревью #1450): extend живых + имена отказных с warn по каждому.
        let (scan, executors_failed) = crate::router::merge_reachable(&per_exec);
        out.executors_failed = executors_failed;
        // Пер-проектное зрение: слепки по исполнителям, доска получает свой
        let mut sight_by_executor: HashMap<String, Option<Vec<SessionSighting>>> = HashMap::new();
        for (name, r) in &per_exec {
            let list = r.as_ref().ok().map(|sessions| {
                sessions
                    .iter()
                    .map(|s| SessionSighting {
                        id: s.id.clone(),
                        directory: s.directory.clone(),
                        agent: s.agent.clone(),
                        outcome: s.outcome.clone(),
                        updated_ms: s.updated_ms,
                    })
                    .collect()
            });
            sight_by_executor.insert(name.clone(), list);
        }
        let mut fallback_active = 0usize;
        // Статусный фолбэк — только при ПОЛНОМ отказе всех исполнителей
        // (#1450): пустой union при живых исполнителях — это «слотов нет»,
        // а не «зрения нет».
        let any_ok = per_exec.iter().any(|(_, r)| r.is_ok());
        if !any_ok {
            for (_, tasks) in boards.iter() {
                for t in tasks.iter() {
                    if t.status().is_active() {
                        fallback_active += 1; // сессионные и кандидаты — консервативно
                    }
                }
            }
        }
        RunScan {
            per_exec,
            scan,
            sight_by_executor,
            any_ok,
            fallback_active,
        }
    }
}
