use super::state::PeakAbortCandidate;
use super::*;

impl TickUseCase {
    pub(crate) fn run_preempt_row_victims(
        &self,
        boards: &[(&BoardPlan, Vec<Task>)],
        scan: &[crate::ports::SessionInfo],
    ) -> (PreemptPool, HashSet<String>) {
        // Пул жертв преемпшена (#1259) на #1231-базе: busy берётся из
        // union-скана (SessionInfo.busy), не пер-сессионными пробами.
        // Сессии отказного исполнителя в скан не входят (#1450) — их
        // строки отсеются поиском: гасить без зрения нельзя (#1263);
        // idle-жертвы не попадают (капа не держат); high/medium не
        // гасятся никогда. Не-строки пула — только дример/крон (срез H
        // ниже); боты и ручные сессии вне пула по-прежнему.
        let preempt_pool = PreemptPool::default();
        let mut row_sessions: HashSet<String> = HashSet::new();
        for (bp, tasks) in boards.iter() {
            for t in tasks.iter() {
                if !t.status().is_active() {
                    continue;
                }
                // Срез H (#2271, ревью Low): исключение строчных сессий из
                // нестрочного пула строится по ВСЕМ активным строкам до
                // фильтров жертвы — строчная сессия не должна попасть в
                // нестрочный пул по совпадению маркера (агент/тайтл).
                if let Some(slot) = t.stage_slot() {
                    if let Some(s) = t.session_of(slot) {
                        row_sessions.insert(s.to_string());
                    }
                }
                // #1616 (срез 5): direct-строка — не жертва преемпшена.
                // Гашение (abort+delete сессии + снятие клейма) — фабричный
                // «мув» по direct-строке, контракту #1357 противоречит;
                // сессия в ячейке может быть владельческой (claim)
                if t.direct() {
                    continue;
                }
                let Some(slot) = t.stage_slot() else { continue };
                let Some(session) = t.session_of(slot) else {
                    continue;
                };
                let Some(info) = scan.iter().find(|s| s.id == *session) else {
                    continue; // мёртвая/невидимая — гасить нечего
                };
                if !info.busy {
                    continue; // idle не держит кап
                }
                if !matches!(t.priority(), Priority::Low | Priority::Empty) {
                    continue;
                }
                let spawned_ms = self
                    .state
                    .last_spawn_ms(&bp.board, t.number(), slot)
                    .unwrap_or(0);
                preempt_pool.push(PreemptCandidate {
                    gw: self.sessions.project(&bp.project).clone(),
                    nonrow: false,
                    board: bp.board.clone(),
                    slot,
                    number: t.number(),
                    session: session.to_string(),
                    priority: t.priority(),
                    spawned_ms,
                });
            }
        }
        (preempt_pool, row_sessions)
    }

    pub(crate) fn run_preempt_nonrow_victims(
        &self,
        preempt_pool: &PreemptPool,
        row_sessions: &HashSet<String>,
        per_exec: &[(String, UsecaseResult<Vec<crate::ports::SessionInfo>>)],
    ) {
        // Срез H (#2271): нестрочные жертвы — только корневые busy
        // дример- (агент dreamer) и крон-сессии (тайтл «⏰ …») из
        // пер-исполнителных списков; строчные уже в пуле выше и не
        // дублируются. Ранг Empty — ниже любого кандидата с приоритетом.
        for (exec_name, res) in per_exec {
            let Ok(list) = res else { continue };
            let Some(gw) = self.sessions.gateway_by_executor(exec_name) else {
                continue;
            };
            for info in list {
                if !info.busy || info.parent_id.is_some() || row_sessions.contains(&info.id) {
                    continue;
                }
                let is_dreamer = naming::parse_agent(&info.agent) == Some(Agent::Dreamer);
                let is_cron = info.title.starts_with('⏰');
                if !is_dreamer && !is_cron {
                    continue;
                }
                preempt_pool.push(PreemptCandidate {
                    gw: gw.clone(),
                    nonrow: true,
                    board: String::new(),
                    slot: Slot::Dev,
                    number: 0,
                    session: info.id.clone(),
                    priority: Priority::Empty,
                    spawned_ms: info.updated_ms,
                });
            }
        }
    }

    pub(crate) fn run_peak_victims(
        &self,
        plan: &TickPlan,
        boards: &[(&BoardPlan, Vec<Task>)],
        scan: &[crate::ports::SessionInfo],
        only: Option<u64>,
        now: uwuwu_domain::UtcMinute,
    ) -> Vec<PeakAbortCandidate> {
        // #2206: пик гасит идущие ходы строк на целевом провайдере.
        // Жертва — busy-сессия из union-скана; high и direct не тронуты,
        // нестроковые сессии (кроны, боты, дример) в отбор не попадают.
        // Гашение до обхода строк: освободившийся слот виден вопросам
        // и спавнам этого же тика.
        let peak_victims = if plan.mode == Mode::Live && plan.policy.peak.holds(now) {
            let mut victims = Vec::new();
            // Срез G (#2271): общую сессию двух строк пик гасит один раз —
            // дедуп по сессии здесь, до peak_abort_pass, чтобы active_now
            // и peak_aborts не двигались дважды на одну сессию.
            let mut seen_sessions: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            for (bp, tasks) in boards.iter() {
                for t in tasks.iter() {
                    // Low #2206: дебаг-гейт одной строки изолирует и пик.
                    if only.is_some_and(|n| t.number() != n) {
                        continue;
                    }
                    if !t.status().is_active() || t.direct() {
                        continue;
                    }
                    let Some(slot) = t.stage_slot() else {
                        continue;
                    };
                    // #2206: high обходит пик везде, кроме ревьюер-стадий —
                    // их идущий ход тоже гасится до конца окна.
                    if t.priority() == Priority::High && !slot.is_review() {
                        continue;
                    }
                    let Some(session) = t.session_of(slot) else {
                        continue;
                    };
                    if !scan.iter().any(|s| s.id == *session && s.busy) {
                        continue;
                    }
                    let model = self.models.for_stage(slot, t.complexity());
                    if !crate::spawn_models::peak_applies(&model, self.models.peak_provider()) {
                        continue;
                    }
                    // #2745: сессия уже переведена на фолбэк и продолжена
                    // в этом окне — повторно не абортить (иначе abort →
                    // switch → prompt → abort каждый тик).
                    if self
                        .peak_continued_sessions
                        .lock()
                        .expect("peak continued sessions")
                        .contains(session)
                    {
                        continue;
                    }
                    if !seen_sessions.insert(session.to_string()) {
                        continue;
                    }
                    victims.push(PeakAbortCandidate {
                        project: bp.project.clone(),
                        board: bp.board.clone(),
                        number: t.number(),
                        slot,
                        session: session.to_string(),
                        fallback_model: self.models.peak_fallback_for_stage(
                            slot,
                            t.complexity(),
                            true,
                        ),
                    });
                }
            }
            victims
        } else {
            // Вне окна (или не Live) множество продолженных пусто:
            // следующее окно начнёт с чистого листа (#2745).
            self.peak_continued_sessions
                .lock()
                .expect("peak continued sessions")
                .clear();
            Vec::new()
        };
        peak_victims
    }
}
