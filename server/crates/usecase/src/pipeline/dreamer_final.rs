//! Проверка финальной строки шага 10 дример-ранов (uwuwu#2826).

use super::dreamer::{
    row_key, session_no_final_prompt, task_due, task_no_final_prompt, task_package, DreamerUseCase,
    TaskDreamerDeps,
};
use crate::error::UsecaseResult;
use crate::ports::{DreamerMark, SessionInfo};
use uwuwu_domain::{Status, Task};

/// Повторы рана без финала, после которых проверка сдаётся (warn ниже).
const NO_FINAL_RETRY_CAP: u32 = 2;
const FINAL_MARKERS: [&str; 4] = ["записал:", "окружение:", "нечего взять", "вики недоступна:"];

/// Финал шага 10: маркер в начале строки (регистр первой буквы не важен).
pub(crate) fn has_final_marker(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim_start().to_lowercase();
        FINAL_MARKERS.iter().any(|marker| line.starts_with(marker))
    })
}

/// Вердикт пробы: Settled — текст завершённого хода (пустой — ответов не было);
/// Pending — ход идёт; Failed — проба недоступна (fail-open, как у соседей).
/// `usage_failed_at` — created_ms терминального usage-отказа хода (#3129):
/// такие провалы не тратят ка четвёрки повторов, иначе после сброса
/// лимита повторять уже некому.
enum FinalProbe {
    Settled {
        text: String,
        usage_failed_at: Option<u64>,
    },
    Pending,
    Failed(String),
}

fn snippet(text: &str) -> String {
    text.chars()
        .take(120)
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

impl DreamerUseCase {
    async fn probe_final(&self, carrier: &str) -> FinalProbe {
        match self.sessions.last_assistant_reply_any(carrier).await {
            // Error-ход — тоже Settled (#3129): finished у error-ответа в
            // живой форме может отсутствовать, иначе проба висит Pending
            // вечно и повтор не случится никогда.
            Ok(Some(reply))
                if reply.is_latest
                    && (reply.finished || reply.error.is_some())
                    && reply.finish.as_deref() != Some("tool-calls") =>
            {
                let usage_failed_at = reply
                    .error
                    .as_ref()
                    .filter(|e| e.is_usage_limited())
                    .map(|_| reply.created_ms);
                FinalProbe::Settled {
                    text: reply.text,
                    usage_failed_at,
                }
            }
            Ok(Some(_)) => FinalProbe::Pending,
            Ok(None) => FinalProbe::Settled {
                text: String::new(),
                usage_failed_at: None,
            },
            Err(e) => FinalProbe::Failed(e.to_string()),
        }
    }

    /// Сверка финалов задачных ранов: ход завершён без строки шага 10 — warn
    /// dreamer.no_final и повтор; true — в этом тике был повтор (действие).
    pub(super) async fn task_final_pass(
        &self,
        deps: &TaskDreamerDeps,
        rows: &[(usize, Task)],
        list: &[SessionInfo],
        scan_complete: bool,
    ) -> UsecaseResult<bool> {
        for (bi, task) in rows {
            if task.status() != Status::Done {
                continue;
            }
            let b = &deps.boards[*bi];
            let key = row_key(b, task.number());
            let Some(mark) = deps.state.task_dream(&key) else {
                continue;
            };
            if !mark.final_pending {
                continue;
            }
            // Новый Done-цикл перекрывает непроверенный — его ведёт обычный путь.
            if task_due(Some(mark.clone()), task.closed_at()) {
                continue;
            }
            let Some(carrier) = mark.dreamer.clone() else {
                continue;
            };
            match list.iter().find(|s| s.id == carrier) {
                None if !scan_complete => continue,
                None => {
                    tracing::warn!(event = "dreamer.final_carrier_gone", row = %key, session = %carrier, "Дример: носитель непроверенного рана отсутствует в скане — проверка снята");
                    deps.state.resolve_task_final(&key);
                    self.save_state();
                    continue;
                }
                Some(s) if s.busy => continue,
                _ => {}
            }
            match self.probe_final(&carrier).await {
                FinalProbe::Pending => continue,
                FinalProbe::Failed(e) => {
                    tracing::warn!(event = "dreamer.final_probe_failed", row = %key, session = %carrier, error = %e, "Проба финала недоступна — проверка снята (fail-open)");
                    deps.state.resolve_task_final(&key);
                    self.save_state();
                }
                FinalProbe::Settled { text, .. } if has_final_marker(&text) => {
                    tracing::info!(event = "dreamer.final_ok", row = %key, session = %carrier, "Дример: финал шага 10 на месте");
                    deps.state.resolve_task_final(&key);
                    self.save_state();
                }
                FinalProbe::Settled {
                    text,
                    usage_failed_at,
                } => {
                    if let Some(failed_at) = usage_failed_at {
                        let age_ms = self.clock.now_ms().saturating_sub(failed_at);
                        if age_ms < super::rate_limit_recovery::RATE_LIMIT_FALLBACK_TTL_MS {
                            tracing::info!(event = "dreamer.rate_limit_held", row = %key, session = %carrier,
                                "Дример: носитель в usage-лимите — повтор без финала не пингуем (#3025)");
                            continue;
                        }
                        let package = task_package(list, &deps.boards, *bi, task);
                        let gateway = self.sessions.project(&b.project);
                        self.actualize_dreamer_model(&gateway, &carrier).await?;
                        gateway
                            .prompt(
                                &carrier,
                                &task_no_final_prompt(b, task, &package, &snippet(&text)),
                            )
                            .await?;
                        tracing::warn!(event = "dreamer.rate_limit_retry", row = %key, session = %carrier, failed_age_ms = age_ms, "Дример: повтор после окна usage-лимита, ка четвёрки повторов не тратится (#3129)");
                        return Ok(true);
                    }
                    if mark.no_final_retries >= NO_FINAL_RETRY_CAP {
                        tracing::warn!(event = "dreamer.no_final_exhausted", row = %key, session = %carrier, attempts = mark.no_final_retries, "Дример: повторы без финала исчерпаны — ран оставлен как есть");
                        deps.state.resolve_task_final(&key);
                        self.save_state();
                        continue;
                    }
                    let package = task_package(list, &deps.boards, *bi, task);
                    let gateway = self.sessions.project(&b.project);
                    self.actualize_dreamer_model(&gateway, &carrier).await?;
                    gateway
                        .prompt(
                            &carrier,
                            &task_no_final_prompt(b, task, &package, &snippet(&text)),
                        )
                        .await?;
                    let attempt = deps.state.bump_task_no_final_retry(&key);
                    self.save_state();
                    tracing::warn!(event = "dreamer.no_final", row = %key, session = %carrier, attempt = attempt, "Дример: прогон без финала шага 10 — повторный wakeup");
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Сверка финалов посессионных ранов: источник без новой активности (revival —
    /// обычный путь), носитель завершён без строки шага 10 — warn и повтор.
    pub(super) async fn session_final_pass(
        &self,
        list: &[SessionInfo],
        list_complete: bool,
    ) -> UsecaseResult<bool> {
        // Неполный скан (#3156): пробы и повторы по видимым носителям
        // идут; откладывается только вердикт carrier-gone ниже
        // (носитель вне списка невидим, а не мёртв — ревью #2826).
        for s in list {
            let Some(carrier) = self.state.dreamer_session(&s.id) else {
                continue;
            };
            let Some(DreamerMark::UpTo(pos)) = self.state.dreamer_mark(&s.id) else {
                continue;
            };
            if self.revived(s, pos).await {
                continue;
            }
            let (checked, retries) = self.state.dreamer_final(&s.id);
            if checked {
                continue;
            }
            match list.iter().find(|x| x.id == carrier) {
                None if !list_complete => continue,
                None => {
                    tracing::warn!(event = "dreamer.final_carrier_gone", target = %s.id, session = %carrier, "Дример: носитель непроверенного рана отсутствует в скане — проверка снята");
                    self.state.set_dreamer_final(&s.id, true, retries);
                    self.save_state();
                    continue;
                }
                Some(c) if c.busy => continue,
                _ => {}
            }
            match self.probe_final(&carrier).await {
                FinalProbe::Pending => continue,
                FinalProbe::Failed(e) => {
                    tracing::warn!(event = "dreamer.final_probe_failed", target = %s.id, session = %carrier, error = %e, "Проба финала недоступна — проверка снята (fail-open)");
                    self.state.set_dreamer_final(&s.id, true, retries);
                    self.save_state();
                }
                FinalProbe::Settled { text, .. } if has_final_marker(&text) => {
                    tracing::info!(event = "dreamer.final_ok", target = %s.id, session = %carrier, "Дример: финал шага 10 на месте");
                    self.state.set_dreamer_final(&s.id, true, retries);
                    self.save_state();
                }
                FinalProbe::Settled {
                    text,
                    usage_failed_at,
                } => {
                    if let Some(failed_at) = usage_failed_at {
                        let age_ms = self.clock.now_ms().saturating_sub(failed_at);
                        if age_ms < super::rate_limit_recovery::RATE_LIMIT_FALLBACK_TTL_MS {
                            tracing::info!(event = "dreamer.rate_limit_held", target = %s.id, session = %carrier,
                                "Дример: носитель в usage-лимите — повтор без финала не пингуем (#3025)");
                            continue;
                        }
                        let gateway = self.sessions.default();
                        self.actualize_dreamer_model(&gateway, &carrier).await?;
                        gateway
                            .prompt(&carrier, &session_no_final_prompt(&s.id, &snippet(&text)))
                            .await?;
                        tracing::warn!(event = "dreamer.rate_limit_retry", target = %s.id, session = %carrier, failed_age_ms = age_ms, "Дример: повтор после окна usage-лимита, ка четвёрки повторов не тратится (#3129)");
                        return Ok(true);
                    }
                    if retries >= NO_FINAL_RETRY_CAP {
                        tracing::warn!(event = "dreamer.no_final_exhausted", target = %s.id, session = %carrier, attempts = retries, "Дример: повторы без финала исчерпаны — ран оставлен как есть");
                        self.state.set_dreamer_final(&s.id, true, retries);
                        self.save_state();
                        continue;
                    }
                    let gateway = self.sessions.default();
                    self.actualize_dreamer_model(&gateway, &carrier).await?;
                    gateway
                        .prompt(&carrier, &session_no_final_prompt(&s.id, &snippet(&text)))
                        .await?;
                    self.state.set_dreamer_final(&s.id, false, retries + 1);
                    self.save_state();
                    tracing::warn!(event = "dreamer.no_final", target = %s.id, session = %carrier, attempt = retries + 1, "Дример: прогон без финала шага 10 — повторный wakeup");
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}
