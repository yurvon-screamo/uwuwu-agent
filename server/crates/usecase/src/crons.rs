//! Кроны на вики-носителе (#1058, раскладка /cron — #1214): мастер =
//! docs/cron/<имя>/README.md (fm: schedule + agent + project), учёт ранов —
//! машинный, в секции `crons` state.json (#1480, снос журнала): last_fire —
//! источник is_due, незавершённый ран — детект тишины UC-02, отложение —
//! детект пропуска файра, fails — счётчик отказов (канон ADR-103
//! «runtime-факты — в state»; журнальный носитель снесён как мёртвый ящик —
//! решение владельца 21.11 #1354). Домен — uwuwu_domain::cron
//! (Schedule/is_due); здесь грамматика строк носителя (parse_schedule_text)
//! и IO.

use crate::error::UsecaseResult;
use crate::naming;
use crate::pipeline::incident::IncidentLoudness;
use crate::ports::{Clock, CronRow, CronRunTrack, CronStateStore, SessionSpec, WikiRepo};
use crate::router::SessionRouter;
use crate::spawn_models::SpawnModels;
use std::sync::Arc;
use uwuwu_domain::{
    civil_from_days, AgentSlot, CronField, CronMaster, CronSchedule, IntervalMinutes, JstDate,
    JstTime, Schedule, ScheduleKind,
};

// Директория кронов, порог тишины рана (UC-02/ADR-103) и анти-повтор
// сигналов — [pipeline] cron_dir / cron_run_silence_ms / incident_cooldown_ms
// загруженного конфига (uwuwu#1798). Ин-мемори cooldown: рестарт = свежее окно.

pub struct CronUseCase {
    pub wiki: Arc<dyn WikiRepo>,
    /// Роутер «проект → executor»: крон-ран — гейтвей своего проекта.
    pub sessions: Arc<SessionRouter>,
    pub clock: Arc<dyn Clock>,
    pub models: Arc<SpawnModels>,
    /// Карта «project → checkout» из [[project]] конфига: крон связан
    /// с проектом fm-полем `project` (плоская раскладка /cron, #1214).
    pub projects: std::collections::HashMap<String, String>,
    /// Единый кап активных ходов исполнителя (policy.cup): файр при
    /// полном капе откладывается до свободного тика — state-запись файра
    /// не пишется, ран не считается состоявшимся (#1231).
    pub cup: usize,
    /// Машинный учёт ранов (секция `crons` state.json, #1480) — замена
    /// журнального носителя last_run.
    pub state: Arc<dyn CronStateStore>,
    /// Анти-повтор сигналов (сбои кронов долетают раз за cooldown).
    loudness: std::sync::Mutex<IncidentLoudness>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FireOutcome {
    pub slug: String,
    pub session: String,
}

/// Факт файра с якорем первой встречи (#1517): max(last_fire, anchor).
/// Once живёт на голом last_fire — его None доживает до планового
/// момента (якорь в формулу Once не входит).
fn effective_last(row: &CronRow, once_kind: bool) -> Option<u64> {
    if once_kind {
        return row.last_fire_ms;
    }
    match (row.last_fire_ms, row.anchor_ms) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

/// Якорь первой встречи + due одним шагом (общий путь тика и ветки
/// недоступных исполнителей, #2828 ревью раунд 2): None — факта не было,
/// якорь поставлен в этом тике (вызывающий сохраняет строку и пропускает
/// мастера); Some(due) — обычная оценка расписания.
fn anchor_and_due(master: &CronMaster, row: &mut CronRow, now: u64) -> Option<bool> {
    let once_kind = matches!(master.schedule.kind(), ScheduleKind::Once { .. });
    let effective = effective_last(row, once_kind);
    if effective.is_none() && !once_kind {
        row.anchor_ms = Some(now);
        return None;
    }
    Some(master.schedule.is_due(
        now,
        effective,
        crate::runtime_values::cron_late_fire_window_ms(),
    ))
}

/// Отказ крона в машинный учёт (#2828): счётчик + время/причина последнего
/// отказа — видимая запись state/`cron_list` (раньше причина жила только
/// в логе сервера, который после ротации деплоя недоступен). Сигнал в лог
/// (`signal`) — отдельно, как прежде.
/// Предел доставленных повторов рана после usage-лимита (#3334): 12 по
/// TTL 30 мин — около 6 ч; выше — ран закрывается с причиной.
pub(crate) const USAGE_RETRY_CAP: u32 = 12;

/// Причина закрытия рана по тишины (UC-02). Сессия невидима скану, а
/// исполнитель отказал (#3334): причина называет недоступных — читается
/// из state без обращения к opencode.db.
fn silence_reason(
    hours: u64,
    run: &CronRunTrack,
    list: &[crate::ports::SessionInfo],
    failed: &[String],
) -> String {
    let degraded = if !failed.is_empty() && !list.iter().any(|s| s.id == run.session) {
        format!(
            "; сессия невидима: исполнители недоступны: {}",
            failed.join(", ")
        )
    } else {
        String::new()
    };
    format!("ран не завершился дольше {hours} ч (тишина рана){degraded}")
}

fn note_fail(row: &mut CronRow, now: u64, reason: &str) {
    row.fails += 1;
    row.last_fail_ms = Some(now);
    row.last_fail_reason = Some(reason.to_string());
}

/// Потерянная плановая минута (#2828, ревью раунд 1): отдельный слот —
/// периодическая причина порогового детекта не затирает запись о потере
/// (иначе через минуты в `cron_list` остаётся только «не состоялся
/// дольше 6 ч», и день снова выпадает бесследно).
fn note_miss(row: &mut CronRow, now: u64, reason: &str) {
    row.fails += 1;
    row.last_miss_ms = Some(now);
    row.last_miss_reason = Some(reason.to_string());
}

/// Причина отказа ветки спавна/промпта (#2828, ревью раунд 1): префикс +
/// текст ошибки исполнителя одной строкой с потолком — иначе в state
/// лежит подпись без статуса, а текст ошибки остаётся в ротируемом логе.
fn spawn_fail_reason(prefix: &str, err: &dyn std::fmt::Display) -> String {
    let text: String = err.to_string().chars().take(200).collect();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{prefix}: {text}")
}

/// Штамп отложенной плановой минуты (jst-индекс минуты → epoch ms) —
/// для причины отказа о вытесненной минуте.
fn deferred_minute_stamp(minute_idx: u64) -> String {
    jst_stamp(
        minute_idx
            .saturating_mul(60_000)
            .saturating_sub(9 * 3_600_000),
    )
}

impl CronUseCase {
    /// Каноническая сборка: анти-повтор сигналов — IncidentLoudness
    /// «порог 1 + cooldown» (один ТГ на эпизод сбоя крона, ин-мемори —
    /// рестарт = свежее окно, философия #1281).
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        wiki: Arc<dyn WikiRepo>,
        sessions: Arc<SessionRouter>,
        clock: Arc<dyn Clock>,
        models: Arc<SpawnModels>,
        projects: std::collections::HashMap<String, String>,
        cup: usize,
        state: Arc<dyn CronStateStore>,
    ) -> Self {
        Self {
            wiki,
            sessions,
            clock,
            models,
            projects,
            cup,
            state,
            loudness: std::sync::Mutex::new(IncidentLoudness::new(
                1,
                crate::runtime_values::incident_cooldown_ms(),
                crate::runtime_values::incident_cooldown_ms(),
            )),
        }
    }

    /// Инвентарь мастеров; Some(project) — фильтр по fm `project`.
    pub async fn masters(&self, project: Option<&str>) -> UsecaseResult<Vec<CronMaster>> {
        let all = self.scan_masters().await?;
        Ok(all
            .into_iter()
            .filter(|m| match project {
                Some(p) => m.project == p,
                None => true,
            })
            .collect())
    }

    /// Один проход: мастера, завершение/тишина/пропуск ранов, due →
    /// state-запись файра + спавн рана. Проект рана — fm `project`
    /// мастера (роутинг executor + checkout).
    pub async fn tick(&self) -> UsecaseResult<Vec<FireOutcome>> {
        let mut fired = Vec::new();
        // CUP-гвард (#1231): крон-ран — запуск хода, ему нужен свободный
        // слот единого капа. Деградация по исполнителю (#1450): busy —
        // по живому union; полный отказ всех исполнителей — файр
        // откладывается (ран не считается состоявшимся, state-запись
        // файра не пишется). busy — счётчик на весь тик: файр текущего
        // тика занимает слот (инкремент после успешного запуска), иначе
        // мульти-файр при неполном капе оверселлит до cap+N-1
        // (#1244-класс, ревью #1231).
        let (list, failed) = self.sessions.list_sessions_reachable().await;
        if failed.len() == self.sessions.executors_total() {
            tracing::warn!(
                event = "cron.list_sessions_failed",
                executors = ?failed,
                "Кроны: ни один исполнитель недоступен — файр отложен"
            );
            // Отложение ведётся и без исполнителей (#2828, ревью раунд 1):
            // окно файра под отказом обязано оставить метку, вытеснение —
            // запись потери; раньше ветка возвращалась до записи строк.
            self.defer_when_unreachable().await;
            return Ok(fired);
        }
        let mut busy = crate::router::busy_count(&list);
        let masters = self.scan_masters().await?;
        for master in masters {
            let name = cron_name(&master.slug).to_string();
            let mut row = self.state.cron_row(&name);
            let now = self.clock.now_ms();
            // 1. Завершение рана: факт снимается с сессии исполнителя
            // (#1480 — замена журнальной строки-закрытия). Usage-провал
            // после окна лимита повторяется в ту же сессию (#3132) —
            // такой повтор занимает слот капа и закрывает тик мастера.
            if self
                .settle_run(&master, &mut row, &list, &failed, now, busy)
                .await
            {
                busy += 1;
                self.state.set_cron_row(&name, row);
                continue;
            }
            // 2. Тишина рана (UC-02): файр был, завершения нет > порога.
            if let Some(run) = row.run.take() {
                if now.saturating_sub(run.fired_ms) > crate::runtime_values::cron_run_silence_ms() {
                    let reason = silence_reason(
                        crate::runtime_values::cron_run_silence_ms() / 3_600_000,
                        &run,
                        &list,
                        &failed,
                    );
                    note_fail(&mut row, now, &reason);
                    self.signal(&master.slug, &reason).await;
                } else {
                    row.run = Some(run);
                }
            }
            // Якорь первой встречи (#1517) + due (`anchor_and_due`): None —
            // в этом тике только якорь, мастер пропущен.
            let Some(due) = anchor_and_due(&master, &mut row, now) else {
                self.state.set_cron_row(&name, row);
                continue;
            };
            // 3. Пропущенный файр и потерянные минуты (`deferral_step`).
            let hold_cause = if !self.projects.contains_key(&master.project) {
                "project вне карты конфига"
            } else if busy >= self.cup {
                "CUP полон"
            } else {
                "отложение"
            };
            self.deferral_step(&master, &mut row, now, due, hold_cause)
                .await;
            if !due {
                self.state.set_cron_row(&name, row);
                continue;
            }
            // 4. CUP-гейт: полный кап — файр откладывается, state-запись
            // файра не пишется (ран не состоялся), метка отложения остаётся.
            if busy >= self.cup {
                tracing::info!(
                    event = "cron.held_cup",
                    cron = %master.slug,
                    active = busy,
                    cap = self.cup,
                    "Крон-файр отложен: CUP cap — ран не считается состоявшимся"
                );
                self.state.set_cron_row(&name, row);
                continue;
            }
            // 5. project вне карты конфига — skip+warn, файр не пишется.
            let Some(checkout) = self.projects.get(&master.project) else {
                tracing::warn!(event = "cron.project_unknown", cron = %master.slug,
                    project = %master.project,
                    "fm project вне карты [[project]] — крон не файрится (skip+warn)");
                self.state.set_cron_row(&name, row);
                continue;
            };
            let outcome = self
                .fire_run(&master, &name, &mut row, checkout, now)
                .await?;
            busy += 1; // файр этого тика занимает слот капа
            if let Some(outcome) = outcome {
                fired.push(outcome);
            }
        }
        self.state.save()?;
        Ok(fired)
    }

    /// Шаг отложения одного мастера (#2828): due держится — вытеснение
    /// минуты, пороговый детект пропуска, взвод меток; не due после
    /// отложения — окно истекло, потеря. Общий путь тика и ветки
    /// недоступных исполнителей (`hold_cause` называет держателя в
    /// причине потери: CUP, конфиг или недоступность исполнителей).
    async fn deferral_step(
        &self,
        master: &CronMaster,
        row: &mut CronRow,
        now: u64,
        due: bool,
        hold_cause: &str,
    ) {
        if !due {
            // Эпизод живёт по любой из меток (#2828, ревью раунд 2): порог
            // перезапускает сегмент, не сбрасывая метку в None, — окно,
            // истёкшее между тиками, всё равно оставляет запись потери.
            if row.deferred_since_ms.is_some() || row.deferred_minute.is_some() {
                let reason = "файр пропущен: окно позднего запуска истекло, ран не состоялся";
                note_miss(row, now, reason);
                self.signal(&master.slug, reason).await;
            }
            row.deferred_since_ms = None;
            row.deferred_minute = None;
            row.deferred_cause = None;
            return;
        }
        let superseded = self
            .note_superseded_minute(master, row, now, hold_cause)
            .await;
        match row.deferred_since_ms {
            Some(since)
                if !superseded
                    && now.saturating_sub(since) > crate::runtime_values::cron_run_silence_ms() =>
            {
                // Сегмент перезапускается с «сейчас», метка не сбрасывается:
                // эпизод не прерывается для детекта истечения окна ниже.
                row.deferred_since_ms = Some(now);
                let hours = crate::runtime_values::cron_run_silence_ms() / 3_600_000;
                let reason =
                    format!("файр по расписанию не состоялся дольше {hours} ч (отложение)");
                note_fail(row, now, &reason);
                self.signal(&master.slug, &reason).await;
            }
            None => {
                row.deferred_since_ms = Some(now);
                if row.deferred_cause.is_none() {
                    row.deferred_cause = Some(hold_cause.to_string());
                }
                if row.deferred_minute.is_none() {
                    row.deferred_minute = master.schedule.latest_match_minute(
                        now,
                        crate::runtime_values::cron_late_fire_window_ms(),
                    );
                }
            }
            _ => {}
        }
    }

    /// Ветка «все исполнители недоступны» (#2828, ревью раунд 1): мастера
    /// сканируются, якорь и отложение ведутся как в обычном тике —
    /// окно файра под отказом оставляет метку и запись потери вместо
    /// тишины. Спавна нет по определению ветки.
    async fn defer_when_unreachable(&self) {
        // Ошибки ветки не глотаются (#2828, ревью раунд 2): сбой скана или
        // сохранения во время отказа исполнителей оставляет warn-след.
        let masters = match self.scan_masters().await {
            Ok(m) => m,
            Err(e) => {
                tracing::warn!(event = "cron.defer_scan_failed", error = %e,
                    "Кроны: скан мастеров в ветке недоступных исполнителей не удался — отложение не ведётся");
                return;
            }
        };
        for master in masters {
            let name = cron_name(&master.slug).to_string();
            let mut row = self.state.cron_row(&name);
            let now = self.clock.now_ms();
            let Some(due) = anchor_and_due(&master, &mut row, now) else {
                self.state.set_cron_row(&name, row);
                continue;
            };
            self.deferral_step(&master, &mut row, now, due, "исполнители недоступны")
                .await;
            self.state.set_cron_row(&name, row);
        }
        if let Err(e) = self.state.save() {
            tracing::warn!(event = "cron.defer_save_failed", error = %e,
                "Кроны: сохранение отложений ветки недоступных исполнителей не удалось");
        }
    }

    /// Вытеснение отложенной плановой минуты (#2828): файр due и
    /// отложен (deferred_minute ведётся), а свежайшая плановая минута
    /// окна уже новее отложенной — прежние минуты потеряны навсегда
    /// (догон отдаст только свежую). Запись — в слот потери (`note_miss`):
    /// пороговый детект её не затирает. true — потеря записана в этом
    /// тике (пороговый детект пропуска в том же тике не дублирует).
    async fn note_superseded_minute(
        &self,
        master: &CronMaster,
        row: &mut CronRow,
        now: u64,
        hold_cause: &str,
    ) -> bool {
        if row.deferred_since_ms.is_none() {
            return false;
        }
        let Some(latest) = master
            .schedule
            .latest_match_minute(now, crate::runtime_values::cron_late_fire_window_ms())
        else {
            return false;
        };
        match row.deferred_minute {
            None => {
                row.deferred_minute = Some(latest);
                if row.deferred_cause.is_none() {
                    row.deferred_cause = Some(hold_cause.to_string());
                }
                false
            }
            Some(old) if latest > old => {
                let missed = master.schedule.missed_minutes_between(old, latest);
                // Держатель — запомненный при взводе эпизода (#2828, ревью
                // раунд 2): в тик обнаружения кап уже может быть свободен.
                let cause = row.deferred_cause.as_deref().unwrap_or(hold_cause);
                let reason = format!(
                    "файр пропущен: плановая минута {} вытеснена следующей при отложении ({cause}); потеряно минут: {missed}",
                    deferred_minute_stamp(old)
                );
                note_miss(row, now, &reason);
                row.deferred_minute = Some(latest);
                self.signal(&master.slug, &reason).await;
                true
            }
            _ => false,
        }
    }

    /// Завершение рана по живому union-скану сессий (#1480). Трек без
    /// сессии (краш между записью и спавном) не сеттлится — тишина-детект
    /// закроет его по порогу. Отказные исполнители — слепой hold: их сессии
    /// невидимы скану, ложной тревоги нет (семантика #1263).
    /// Сеттлмент рана по живому union-скану (#1480) + повтор после
    /// usage-лимита (#3132): терминальный usage-отказ сессии не
    /// закрывает ран с note_fail — после окна TTL тот же ран
    /// повторно промптится в ту же сессию с исходным prev_fire
    /// (окно аудита не сдвигается), fired_ms обновляется на попытку.
    /// true — повторный промпт доставлен (слот капа занят, тик мастера
    /// закрыт). Трек без сессии (краш между записью и спавном) не
    /// сеттлится — тишина-детект закроет его по порогу. Слепой hold
    /// (#1263) — только для сессии, невидимой скану при отказном
    /// исполнителе; видимая сессия судится независимо от соседей
    /// (#3334). Петля повторов ограничена `USAGE_RETRY_CAP`.
    async fn settle_run(
        &self,
        master: &CronMaster,
        row: &mut CronRow,
        list: &[crate::ports::SessionInfo],
        failed: &[String],
        now: u64,
        busy: usize,
    ) -> bool {
        let Some(track) = row.run.clone() else {
            return false;
        };
        if track.session.is_empty() {
            return false;
        }
        let Some(info) = list.iter().find(|s| s.id == track.session) else {
            if !failed.is_empty() {
                return false; // сессия за отказным исполнителем — слепой hold
            }
            // Все исполнители живы, сессии нет — ран погиб (снесён/потерян).
            row.run = None;
            note_fail(row, now, "сессия рана исчезла у исполнителя");
            self.signal(&master.slug, "сессия рана исчезла у исполнителя")
                .await;
            return false;
        };
        if info.busy || info.outcome.is_empty() {
            return false; // ход ещё в полёте либо финала нет
        }
        if !info.outcome.eq_ignore_ascii_case("failed") {
            row.run = None;
            return false;
        }
        // Провал хода: usage-лимит — не терминальный отказ рана (#3132).
        let gateway = self.sessions.project(&master.project);
        match gateway.last_turn_probe(&track.session).await {
            Ok(Some(probe)) if probe.usage_limited_fresh(now) => {
                return false; // окно лимита ещё живо — ран ждёт, без note_fail
            }
            Ok(Some(probe))
                if probe.error.as_ref().is_some_and(|e| e.is_usage_limited())
                    && !probe.superseded =>
            {
                let age_ms = now.saturating_sub(probe.death_created_ms.unwrap_or(track.fired_ms));
                if self.usage_retry_capped(master, row, &track, now).await {
                    return false;
                }
                if busy >= self.cup {
                    return false; // кап полон — повтор следующим тиком
                }
                return self
                    .retry_usage_limited(master, row, track, now, age_ms)
                    .await;
            }
            Ok(_) => {}
            Err(e) => {
                // Проба недоступна: ран не закрываем вслепую — тишина-детект
                // остаётся предохранителем, повтор случится следующей пробой.
                tracing::warn!(event = "cron.settle_probe_failed", cron = %master.slug,
                    session = %track.session, error = %e,
                    "Проба исхода крон-рана недоступна — сеттлмент отложен");
                return false;
            }
        }
        row.run = None;
        note_fail(row, now, "ран завершился ошибкой исполнителя");
        self.signal(&master.slug, "ран завершился ошибкой исполнителя")
            .await;
        false
    }

    /// Предел повторов после usage-лимита исчерпан (#3334): ран
    /// закрывается с причиной вместо очередной попытки. true — закрыт.
    async fn usage_retry_capped(
        &self,
        master: &CronMaster,
        row: &mut CronRow,
        track: &CronRunTrack,
        now: u64,
    ) -> bool {
        if track.usage_retries < USAGE_RETRY_CAP {
            return false;
        }
        row.run = None;
        let reason = format!("usage-лимит держится дольше {USAGE_RETRY_CAP} повторов (около 6 ч)");
        note_fail(row, now, &reason);
        self.signal(&master.slug, &reason).await;
        tracing::warn!(event = "cron.rate_limit_retry_capped", cron = %master.slug,
        session = %track.session, retries = track.usage_retries,
        "Крон-ран закрыт: usage-лимит держится дольше предела повторов (#3334)");
        true
    }

    /// Повтор usage-упавшего рана в ту же сессию (#3132). true — промпт
    /// доставлен (слот капа занят), счётчик повторов в треке вырос.
    async fn retry_usage_limited(
        &self,
        master: &CronMaster,
        row: &mut CronRow,
        track: CronRunTrack,
        now: u64,
        age_ms: u64,
    ) -> bool {
        let gateway = self.sessions.project(&master.project);
        let prompt = run_prompt(&master.project, master, track.prev_fire_ms);
        match gateway.prompt(&track.session, &prompt).await {
            Ok(()) => {
                let session = track.session.clone();
                row.run = Some(CronRunTrack {
                    fired_ms: now,
                    usage_retries: track.usage_retries + 1,
                    ..track
                });
                tracing::warn!(event = "cron.rate_limit_retry", cron = %master.slug,
                session = %session, failed_age_ms = age_ms,
                "Крон-ран повторён после окна usage-лимита в ту же сессию (#3132)");
                true
            }
            Err(e) => {
                tracing::warn!(event = "cron.rate_limit_retry_failed", cron = %master.slug,
                session = %track.session, error = %e,
                "Повтор крон-рана после лимита не доставлен — ран жив, ретрай следующим тиком");
                false
            }
        }
    }

    /// Крон-сбой: анти-повтор (раз за cooldown на все кроны), сигнал
    /// только в лог после сноса [notify] (#2349, канон UC-02).
    async fn signal(&self, slug: &str, reason: &str) {
        tracing::warn!(event = "cron.signal", cron = %slug, %reason,
            "Крон-сбой — сигнал владельцу");
        let fire = {
            let mut l = self.loudness.lock().expect("loudness lock");
            l.register(self.clock.now_ms())
        };
        if !fire {
            return;
        }
        tracing::warn!(event = "cron.signal_logged", cron = %slug, %reason,
            "Крон-сбой: сигнал только в лог после сноса [notify] (#2349)");
    }

    /// Контрольное чтение после отказа `create_session` (#1980, NFT-2):
    /// точное совпадение с усечённым полным заголовком файра плюс свежесть
    /// сессии — `updated_ms` не старше минуты до текущего файра. Префикс
    /// мастера не годится: для длинных заголовков он матчит любую прошлую
    /// сессию. Допущение: часы исполнителя и сервера расходятся меньше
    /// минуты (NTP); при большом отставании возможен дубль файра — принятый
    /// риск. None — чтение отказало; Some(None) — сессии нет.
    async fn created_session(
        &self,
        project: &str,
        slug: &str,
        full_title: &str,
        fresh_since_ms: u64,
    ) -> Option<Option<String>> {
        let list = match self.sessions.project(project).list_sessions().await {
            Ok(list) => list,
            Err(e) => {
                tracing::warn!(event = "cron.control_read_failed", cron = %slug,
                    project = %project, error = %e,
                    "Контрольное чтение сессий отказало — слот файра не возвращается");
                return None;
            }
        };
        let exact: String = full_title.chars().take(64).collect();
        Some(
            list.iter()
                .find(|s| s.title == exact && s.updated_ms >= fresh_since_ms)
                .map(|s| s.id.clone()),
        )
    }

    /// Контрольное чтение после отказа `prompt` (#1980, NFT-2): маркер
    /// рана в ленте сессии отличает «промпт применён, ответ потерян» от
    /// «промпт не дошёл». None — чтение отказало, повтор не делается.
    async fn prompt_applied(
        &self,
        project: &str,
        slug: &str,
        session: &str,
        marker: &str,
    ) -> Option<bool> {
        let transcript = match self.sessions.project(project).export_session(session).await {
            Ok(transcript) => transcript,
            Err(e) => {
                tracing::warn!(event = "cron.control_read_failed", cron = %slug,
                    session = %session, error = %e,
                    "Лента сессии недоступна — повтор промпта не делается");
                return None;
            }
        };
        Some(transcript.contains(marker))
    }

    /// Файр одного мастера: state-запись до спавна (crash-семантика
    /// прежней журнальной строки: краш между записью и спавном оставляет
    /// трек без сессии — тишина-детект поднимет сигнал по порогу),
    /// спавн рана на его проект-исполнителе. None — спавн не удался
    /// (create/prompt Err): при транспортном отказе и отсутствии сессии
    /// контрольным чтением `last_fire_ms` возвращается к предыдущему
    /// значению, следующий тик файрит заново; остальные отказы считают
    /// слот израсходованным. Сигнал — сразу в любом случае.
    async fn fire_run(
        &self,
        master: &CronMaster,
        name: &str,
        row: &mut CronRow,
        checkout: &str,
        now: u64,
    ) -> UsecaseResult<Option<FireOutcome>> {
        let slug = master.slug.clone();
        let prev_fire = row.last_fire_ms;
        row.last_fire_ms = Some(now);
        row.deferred_since_ms = None;
        row.deferred_minute = None;
        row.deferred_cause = None;
        row.run = Some(CronRunTrack {
            session: String::new(),
            fired_ms: now,
            prev_fire_ms: prev_fire,
            usage_retries: 0,
        });
        self.state.set_cron_row(name, row.clone());
        self.state.save()?;
        let prompt = run_prompt(&master.project, master, prev_fire);
        let sm = match master.agent {
            AgentSlot::Role(agent) => self.models.for_agent(agent),
            AgentSlot::Default => self.models.for_default(),
        };
        let spec = SessionSpec {
            custom_agent: None,
            directory: checkout.to_string(),
            title: format!("⏰ {} · {}", master.title, jst_stamp(now)),
            agent: master.agent,
            model: sm.model,
            variant: sm.variant,
            bootstrap: false,
        };
        let sessions = self.sessions.project(&master.project);
        let marker = run_marker(&slug, prev_fire);
        let session = match sessions.create_session(&spec).await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(event = "cron.fire_failed", cron = %slug,
                    project = %master.project, error = %e,
                    "Спавн крон-рана не удался — остальные мастера тика продолжаются");
                let fail_reason = spawn_fail_reason("спавн крон-рана не удался", &e);
                note_fail(row, now, &fail_reason);
                let mut rearm = false;
                let session = if e.is_executor_transport() {
                    match self
                        .created_session(
                            &master.project,
                            &slug,
                            &spec.title,
                            now.saturating_sub(60_000),
                        )
                        .await
                    {
                        // Сессия создана, ответ потерян: промпт ещё не
                        // доставлялся — завершаем файр в найденной сессии.
                        Some(Some(adopted)) => {
                            tracing::warn!(event = "cron.session_adopted", cron = %slug,
                                session = %adopted,
                                "Найдена сессия рана — промпт идёт в неё (ответ создания мог потеряться)");
                            adopted
                        }
                        Some(None) => {
                            rearm = true;
                            String::new()
                        }
                        None => String::new(),
                    }
                } else {
                    String::new()
                };
                if session.is_empty() {
                    row.run = None;
                    if rearm {
                        row.last_fire_ms = prev_fire;
                        tracing::warn!(event = "cron.fire_rearmed", cron = %slug,
                            "Сессии рана нет — слот возвращён, следующий тик файрит заново");
                    }
                    self.state.set_cron_row(name, row.clone());
                    self.state.save()?;
                    self.signal(&slug, &fail_reason).await;
                    return Ok(None);
                }
                session
            }
        };
        if let Err(e) = sessions.prompt(&session, &prompt).await {
            tracing::warn!(event = "cron.fire_failed", cron = %slug,
                session = %session, error = %e,
                "Промпт крон-рана не доставлен — остальные мастера тика продолжаются");
            row.run = None;
            let fail_reason = spawn_fail_reason("промпт крон-рана не доставлен", &e);
            note_fail(row, now, &fail_reason);
            // Наличие сессии ничего не говорит о доставке промпта:
            // контрольное чтение ищет маркер рана в ленте.
            if e.is_executor_transport()
                && self
                    .prompt_applied(&master.project, &slug, &session, &marker)
                    .await
                    == Some(false)
            {
                row.last_fire_ms = prev_fire;
                tracing::warn!(event = "cron.fire_rearmed", cron = %slug,
                    session = %session,
                    "Маркера рана в ленте нет — слот возвращён, следующий тик файрит заново");
            }
            self.state.set_cron_row(name, row.clone());
            self.state.save()?;
            self.signal(&slug, &fail_reason).await;
            return Ok(None);
        }
        row.run = Some(CronRunTrack {
            session,
            fired_ms: now,
            prev_fire_ms: prev_fire,
            usage_retries: 0,
        });
        self.state.set_cron_row(name, row.clone());
        self.state.save()?;
        tracing::info!(event = "cron.fired", cron = %slug, "Cron fired");
        let session = row
            .run
            .as_ref()
            .map(|r| r.session.clone())
            .unwrap_or_default();
        Ok(Some(FireOutcome { slug, session }))
    }

    /// Мастера: `cron/<имя>/README.md` (имя без слэша). Прочие пути
    /// папки (журналы, файлы вне README) — вне инвентаря; битый fm —
    /// warn раз на тик (молчаливый пропуск прячет опечатку владельца).
    async fn scan_masters(&self) -> UsecaseResult<Vec<CronMaster>> {
        let mut out = Vec::new();
        for slug in self.master_slugs().await? {
            let Some(md) = self.wiki.read_doc(&slug).await? else {
                continue;
            };
            match parse_master(&slug, &md) {
                Some(m) => out.push(m),
                None => tracing::warn!(event = "cron.master_invalid", slug = %slug,
                    "Мастер не парсится (fm project/schedule) — крон не файрится"),
            }
        }
        Ok(out)
    }

    /// Слаги мастеров: `cron/<имя>/README`, имя без вложенных сегментов.
    async fn master_slugs(&self) -> UsecaseResult<Vec<String>> {
        let mut out = Vec::new();
        for slug in self
            .wiki
            .list_docs(&crate::runtime_values::cron_dir())
            .await?
        {
            let Some(rest) = slug.strip_prefix(&format!("{}/", crate::runtime_values::cron_dir()))
            else {
                continue;
            };
            let Some(name) = rest.strip_suffix("/README") else {
                continue;
            };
            if !name.is_empty() && !name.contains('/') {
                out.push(slug);
            }
        }
        Ok(out)
    }
}

/// Грамматика расписаний (строки мастера → доменные value-типы):
/// `5m|2h|1d` — интервал; `HH:MM` — ежедневно (JST); `HH:MM DD.MM` — разово;
/// `m h dom mon dow` — cron-expr (время JST). None — не расписание.
pub fn parse_schedule_text(raw: &str) -> Option<Schedule> {
    let s = raw.trim();
    let kind = if let Some(cron) = parse_cron_expr(s) {
        ScheduleKind::Cron(cron)
    } else if let Some((num, mult)) = parse_interval(s) {
        ScheduleKind::Interval(IntervalMinutes::new(num.max(1) * mult)?)
    } else if let Some((at, on)) = parse_daily_once(s) {
        match on {
            None => ScheduleKind::Daily(at),
            Some(on) => ScheduleKind::Once { at, on },
        }
    } else {
        return None;
    };
    Some(Schedule::new(kind))
}

fn parse_interval(s: &str) -> Option<(u64, u64)> {
    for (suffix, mult) in [('m', 1u64), ('h', 60), ('d', 1440)] {
        if let Some(num) = s.strip_suffix(suffix).and_then(|n| n.parse::<u64>().ok()) {
            return Some((num, mult));
        }
    }
    None
}

fn parse_daily_once(s: &str) -> Option<(JstTime, Option<JstDate>)> {
    let mut parts = s.split_whitespace();
    let time = parts.next()?;
    let day = parts.next();
    let (hh, mm) = time.split_once(':')?;
    let at = JstTime::new(hh.parse().ok()?, mm.parse().ok()?)?;
    match day {
        None => Some((at, None)),
        Some(d) => {
            let (dd, mo) = d.split_once('.')?;
            Some((at, Some(JstDate::new(dd.parse().ok()?, mo.parse().ok()?)?)))
        }
    }
}

fn parse_cron_field(raw: &str, min: u32, max: u32) -> Option<CronField> {
    let raw = raw.trim();
    if raw == "*" {
        return Some(CronField::Any);
    }
    let mut out = Vec::new();
    for part in raw.split(',') {
        // Шаг отделяется от базы до разбора `*`/диапазона (#2342): база
        // шага — диапазон; `*/n` стартует с минимума поля.
        let (base, step) = split_cron_step(part)?;
        let (lo, hi) = if base == "*" {
            // Голый `*` элементом списка не разворачивается (как раньше).
            step.is_some().then_some((min, max))?
        } else if let Some((a, b)) = base.split_once('-') {
            let (a, b): (u32, u32) = (a.parse().ok()?, b.parse().ok()?);
            if a > b || b > max {
                return None;
            }
            (a, b)
        } else {
            let n: u32 = base.parse().ok()?;
            // Форма `N/n` не принимается: нет в POSIX cron, семантика
            // между движками расходится (#2342).
            if step.is_some() || n > max {
                return None;
            }
            out.push(n);
            continue;
        };
        match step {
            Some(s) => out.extend((lo..=hi).step_by(s as usize)),
            None => out.extend(lo..=hi),
        }
    }
    (!out.is_empty()).then(|| CronField::list(out))
}

/// Элемент поля → (база, шаг): шаг 0 запрещён до любого обхода
/// (`step_by(0)` паникует), шаг не числом — отказ (#2342).
fn split_cron_step(part: &str) -> Option<(&str, Option<u32>)> {
    match part.split_once('/') {
        Some((b, s)) => {
            let s: u32 = s.parse().ok()?;
            (s != 0).then_some((b, Some(s)))
        }
        None => Some((part, None)),
    }
}

/// 5 полей cron-expr → CronSchedule (min hour dom month dow; JST).
fn parse_cron_expr(raw: &str) -> Option<CronSchedule> {
    let parts: Vec<&str> = raw.split_whitespace().collect();
    if parts.len() != 5 {
        return None;
    }
    Some(CronSchedule::new(
        parse_cron_field(parts[0], 0, 59)?,
        parse_cron_field(parts[1], 0, 23)?,
        parse_cron_field(parts[2], 1, 31)?,
        parse_cron_field(parts[3], 1, 12)?,
        parse_cron_field(parts[4], 0, 7)?,
    ))
}

/// Имя крона из слага мастера `cron/<имя>/README` — средний сегмент
/// (не хвост: слаг кончается README). Публично для cron_list (#1480).
pub fn cron_name(slug: &str) -> &str {
    slug.strip_prefix(&crate::runtime_values::cron_dir())
        .and_then(|r| r.strip_prefix('/'))
        .and_then(|r| r.strip_suffix("/README"))
        .filter(|n| !n.is_empty() && !n.contains('/'))
        .unwrap_or_else(|| slug.rsplit('/').next().unwrap_or(slug))
}

/// Мастер: fm-поля title/schedule/agent/project + тело; schedule и
/// project обязательны (project связывает крон с [[project]] конфига).
pub fn parse_master(slug: &str, md: &str) -> Option<CronMaster> {
    let fm = crate::fm_lite::parse(md);
    let schedule = parse_schedule_text(fm.get("schedule")?)?;
    let project = fm.get("project")?.trim();
    if project.is_empty() {
        return None;
    }
    Some(CronMaster {
        slug: slug.to_string(),
        title: fm.get("title").cloned().unwrap_or_else(|| slug.to_string()),
        schedule,
        agent: AgentSlot::of(fm.get("agent").and_then(|a| naming::parse_agent(a))),
        project: project.to_string(),
        body: crate::fm_lite::strip(md).to_string(),
    })
}

/// JST-штамп учёта: ISO с зоной (+09:00 — читается обратно). Публично
/// для cron_list (#1480) и fm-гварда docs_write (#1444 — единый формат
/// датировок корпуса).
pub fn jst_stamp(ms: u64) -> String {
    let secs = ms / 1000 + 9 * 3600;
    let d = secs / 86400;
    let (y, mo, da) = civil_from_days(d as i64);
    let rem = secs % 86400;
    format!(
        "{y:04}-{mo:02}-{da:02}T{:02}:{:02}:00+09:00",
        rem / 3600,
        (rem % 3600) / 60
    )
}

/// Промпт рана: тело мастера (декларация) + машинные факты учёта
/// (#1480). Журнала нет — окна аудита отсчитываются от штампа
/// последнего файра, переданного демоном.
/// Маркер доставки рана (#1980): контрольное чтение ленты ищет его,
/// чтобы отличить «промпт применён, ответ потерян» от «промпт не дошёл».
fn run_marker(slug: &str, last_fire_ms: Option<u64>) -> String {
    format!("Cron-run-id: {slug} @ {}", last_fire_ms.unwrap_or_default())
}

fn run_prompt(project: &str, master: &CronMaster, last_fire_ms: Option<u64>) -> String {
    let last = match last_fire_ms {
        Some(ms) => format!("{} (JST)", jst_stamp(ms)),
        None => "none recorded (first run)".to_string(),
    };
    format!(
        "Cron run «{title}» (project {project}).\n\n\
         ## Master instruction\n\n{body}\n\n\
         ## Machine accounting\n\n\
         {marker}\n\
         Last fire: {last}. Run autonomously.",
        title = master.title,
        body = master.body,
        marker = run_marker(&master.slug, last_fire_ms),
        last = last,
    )
}

/// Тестовый in-memory CronStateStore (тесты crons и spawn_model_tests):
/// файр пишет до спавна — счётчик save для ассертов crash-семантики.
#[cfg(test)]
pub(crate) struct MemCronState {
    rows: std::sync::Mutex<std::collections::HashMap<String, CronRow>>,
    saves: std::sync::atomic::AtomicUsize,
}

#[cfg(test)]
impl MemCronState {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            rows: std::sync::Mutex::default(),
            saves: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    pub(crate) fn row(&self, name: &str) -> CronRow {
        self.rows
            .lock()
            .unwrap()
            .get(name)
            .cloned()
            .unwrap_or_default()
    }

    pub(crate) fn saves(&self) -> usize {
        self.saves.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[cfg(test)]
impl CronStateStore for MemCronState {
    fn cron_row(&self, name: &str) -> CronRow {
        self.row(name)
    }
    fn set_cron_row(&self, name: &str, row: CronRow) {
        self.rows.lock().unwrap().insert(name.to_string(), row);
    }
    fn save(&self) -> UsecaseResult<()> {
        self.saves.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::WikiRepo;

    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    /// Гейтвей отказного исполнителя: list_sessions всегда Err.
    struct FailingSessions;
    #[async_trait::async_trait]
    impl crate::ports::AgentSessionGateway for FailingSessions {
        async fn create_session(&self, _: &crate::ports::SessionSpec) -> UsecaseResult<String> {
            Ok("ses_x".into())
        }
        async fn prompt(&self, _: &str, _: &str) -> UsecaseResult<()> {
            Ok(())
        }
        async fn run_command(&self, _: &str, _: &str, _: &str, _: u64) -> UsecaseResult<()> {
            Ok(())
        }
        async fn liveness(&self, _: &str) -> crate::ports::Liveness {
            crate::ports::Liveness::Unknown
        }
        async fn delete_session(&self, _: &str) -> UsecaseResult<()> {
            Ok(())
        }
        async fn last_activity_ms(&self, _: &str) -> UsecaseResult<Option<u64>> {
            Ok(None)
        }
        async fn last_assistant_reply(
            &self,
            _: &str,
        ) -> UsecaseResult<Option<crate::ports::AssistantReply>> {
            Ok(None)
        }
        async fn list_sessions(&self) -> UsecaseResult<Vec<crate::ports::SessionInfo>> {
            Err(crate::error::UsecaseError::Session(
                "исполнитель недоступен".into(),
            ))
        }
        async fn export_session(&self, _: &str) -> UsecaseResult<String> {
            Ok(String::new())
        }
    }

    #[test]
    fn master_requires_valid_schedule_and_project() {
        let md = "---\ntitle: Тест\nschedule: 5m\nproject: uwuwu\n---\n\nТело";
        let m = parse_master("cron/x/README", md).unwrap();
        assert_eq!(m.title, "Тест");
        assert_eq!(m.project, "uwuwu");
        assert_eq!(m.agent, AgentSlot::Default);

        let no_project = "---\ntitle: Тест\nschedule: 5m\n---\n\nТело";
        assert!(
            parse_master("cron/x/README", no_project).is_none(),
            "нет fm project — не мастер"
        );
        // fm_lite — голые значения (без YAML-кавычек): quoted-мусор
        // пройдёт парс и отсеется в тике (project вне карты — skip+warn)
        let empty_project = "---\nschedule: 5m\nproject:   \n---\n\nТело";
        assert!(
            parse_master("cron/x/README", empty_project).is_none(),
            "пустой project — не мастер"
        );

        let bad = "---\ntitle: Битый\nschedule: не-расписание\nproject: uwuwu\n---\n\nТело";
        assert!(
            parse_master("x", bad).is_none(),
            "битое расписание — не мастер"
        );

        let nofm = "просто текст без fm";
        assert!(parse_master("x", nofm).is_none());
    }

    #[test]
    fn master_agent_parsed() {
        let md = "---\nschedule: 1h\nagent: dreamer\nproject: uwuwu\n---\n";
        let m = parse_master("cron/x/README", md).unwrap();
        assert_eq!(m.agent, AgentSlot::Role(uwuwu_domain::Agent::Dreamer));
    }

    /// #1664: LF-шапка и CRLF-тело: мастер парсится, ведущие пустые
    /// строки сняты, переносы тела не изменились.
    #[test]
    fn master_mixed_line_endings_body_has_no_leading_blanks() {
        let md = "---\ntitle: Тест\nschedule: 5m\nproject: uwuwu\n---\r\n\r\nТело\r\n";
        let m = parse_master("cron/x/README", md).unwrap();
        assert_eq!(m.body, "Тело\r\n");
    }

    /// #1664: чистый CRLF-док крона не парсится — парсер LF-строгий.
    #[test]
    fn master_crlf_doc_is_rejected() {
        let md = "---\r\ntitle: Тест\r\nschedule: 5m\r\nproject: uwuwu\r\n---\r\nТело";
        assert!(parse_master("cron/x/README", md).is_none());
    }

    #[test]
    fn run_prompt_carries_last_fire_and_no_journal() {
        let md = "---\ntitle: Тест\nschedule: 5m\nproject: uwuwu\n---\nТело";
        let m = parse_master("cron/тест/README", md).unwrap();
        // Штамп последнего файра в промпте — окно аудита рана (#1480);
        // ms = 2026-11-15T02:29:00+09:00 (jst_stamp туда и обратно).
        let ms = ((20771i64 * 86400) + 17 * 3600 + 29 * 60) * 1000;
        let with = run_prompt("uwuwu", &m, Some(ms as u64));
        assert!(
            with.contains("Last fire: 2026-11-15T02:29:00+09:00"),
            "{with}"
        );
        // Журнала нет ни в какой форме: ни слага, ни append-инструкции
        assert!(!with.contains("Журнал"), "{with}");
        assert!(!with.contains("journal"), "{with}");
        assert!(!with.contains("docs_append"), "{with}");
        // Первый ран — честный «нет записи»
        let first = run_prompt("uwuwu", &m, None);
        assert!(first.contains("none recorded"), "{first}");
    }

    #[test]
    fn schedule_grammar() {
        assert!(parse_schedule_text("5m").is_some());
        assert!(parse_schedule_text("2h").is_some());
        assert!(parse_schedule_text("1d").is_some());
        assert!(parse_schedule_text("06:00").is_some());
        assert!(parse_schedule_text("06:00 15.11").is_some());
        assert!(parse_schedule_text("30 1 * * *").is_some());
        assert!(parse_schedule_text("").is_none());
        assert!(parse_schedule_text("25:00").is_none());
        assert!(
            parse_schedule_text("06:00 31.04").is_none(),
            "апрель — 30 дней"
        );
        assert!(parse_schedule_text("* * *").is_none());
    }

    /// #2342: шаги `*/n` и `A-B/n` разворачиваются парсером в явный список
    /// значений; старт `*/n` — минимум поля (dom/month с 1); отказы по
    /// таблице грамматики поля — None.
    #[test]
    fn cron_field_steps() {
        let rendered = |raw: &str| parse_cron_expr(raw).map(|c| c.to_string());
        assert_eq!(
            rendered("*/5 * * * *").as_deref(),
            Some("0,5,10,15,20,25,30,35,40,45,50,55 * * * *")
        );
        assert_eq!(
            rendered("0-30/5 * * * *").as_deref(),
            Some("0,5,10,15,20,25,30 * * * *")
        );
        assert_eq!(
            rendered("0 0 */5 * *").as_deref(),
            Some("0 0 1,6,11,16,21,26,31 * *")
        );
        assert_eq!(rendered("0 0 1 */6 *").as_deref(), Some("0 0 1 1,7 *"));
        assert_eq!(rendered("0 0 * * */2").as_deref(), Some("0 0 * * 0,2,4,6"));
        // Шаг шире базы — только старт; `*/1` — полный явный список.
        assert_eq!(rendered("*/100 * * * *").as_deref(), Some("0 * * * *"));
        let full: Vec<String> = (0..=59).map(|n| n.to_string()).collect();
        assert_eq!(
            rendered("*/1 * * * *").as_deref(),
            Some(format!("{} * * * *", full.join(","))).as_deref()
        );
        // Списки с шагами — поэлементно, в порядке элементов.
        assert_eq!(
            rendered("0,10-20/5,*/15 * * * *").as_deref(),
            Some("0,10,15,20,0,15,30,45 * * * *")
        );
        for raw in [
            "*/0 * * * *",
            "0-30/0 * * * *",
            "30-5/2 * * * *",
            "5/2 * * * *",
            "*/2/3 * * * *",
            "*/ * * * *",
            "*,5 * * * *",
            "0-99/5 * * * *",
        ] {
            assert!(parse_cron_expr(raw).is_none(), "отказ: {raw}");
        }
    }

    /// #2342 (tester): края шага, не вошедшие в таблицу разработчика, —
    /// час `*/n` со стартом 0, невыровненный конец диапазона (шаг не
    /// обязан попадать в конец), шаг шире диапазона, точка-диапазон.
    #[test]
    fn cron_field_step_edges() {
        let rendered = |raw: &str| parse_cron_expr(raw).map(|c| c.to_string());
        assert_eq!(
            rendered("0 */6 * * *").as_deref(),
            Some("0 0,6,12,18 * * *")
        );
        assert_eq!(
            rendered("0-30/7 * * * *").as_deref(),
            Some("0,7,14,21,28 * * * *")
        );
        assert_eq!(rendered("10-20/100 * * * *").as_deref(), Some("10 * * * *"));
        assert_eq!(rendered("5-5/2 * * * *").as_deref(), Some("5 * * * *"));
    }

    /// #2342 (tester): мусорный шаг и пустая база шага — отказ (None),
    /// а не молчаливый список или паника.
    #[test]
    fn cron_field_step_rejections() {
        for raw in [
            "*/x * * * *",
            "0-30/x * * * *",
            "/5 * * * *",
            "5/ * * * *",
            "*/-1 * * * *",
            "*-5/2 * * * *",
            "0-30/5/ * * * *",
        ] {
            assert!(parse_cron_expr(raw).is_none(), "отказ: {raw}");
        }
    }

    /// #2342 (tester): шаг файрит по развёрнутому списку, а не только
    /// печатается им, — путь fm-граматики → `Schedule::is_due`.
    /// Времена JST; `ms` — поля UTC (ноябрь 2026, день 20771 = 14.11).
    #[test]
    fn cron_step_schedule_fires_on_stepped_minutes() {
        let ms = |day: i64, hour: i64, minute: i64| -> u64 {
            ((day * 86400 + hour * 3600 + minute * 60) * 1000) as u64
        };
        let day_ms = 86_400_000u64;
        let late = 24 * 3_600_000;
        // `*/5` в минутах: файр в 01:05 и 01:10 JST, тишина в 01:04/01:09.
        let s = parse_schedule_text("*/5 * * * *").expect("шаг принят");
        let at_0100 = ms(20771, 16, 0); // 01:00 JST
        let at_0105 = ms(20771, 16, 5);
        assert!(
            s.is_due(at_0105, Some(at_0100), late),
            "01:05 — шаговая минута"
        );
        assert!(
            !s.is_due(ms(20771, 16, 4), Some(at_0100), late),
            "01:04 — не шаг"
        );
        assert!(
            !s.is_due(ms(20771, 16, 9), Some(at_0105), late),
            "01:09 — не шаг"
        );
        assert!(
            s.is_due(ms(20771, 16, 10), Some(at_0105), late),
            "01:10 — следующая шаговая минута"
        );
        // `0-30/5`: после конца диапазона (01:35) файра нет.
        let bounded = parse_schedule_text("0-30/5 * * * *").expect("шаг принят");
        let at_0130 = ms(20771, 16, 30);
        let at_0125 = ms(20771, 16, 25);
        assert!(
            bounded.is_due(at_0130, Some(at_0125), late),
            "01:30 — конец базы"
        );
        assert!(
            !bounded.is_due(ms(20771, 16, 35), Some(at_0130), late),
            "01:35 — за базой"
        );
        // `*/5` в dom стартует с 1: файр 16-го числа, не 15-го.
        let by_day = parse_schedule_text("0 0 */5 * *").expect("шаг принят");
        let nov15 = ms(20771, 15, 0); // 00:00 JST 15.11
        assert!(
            !by_day.is_due(nov15, Some(nov15 - day_ms), late),
            "15-е число — не стартовая сетка dom"
        );
        assert!(
            by_day.is_due(nov15 + day_ms, Some(nov15), late),
            "16-е число — шаговая сетка dom"
        );
    }

    #[test]
    fn jst_stamp_iso() {
        let ms = {
            // 2026-11-14 16:30 UTC = 2026-11-15 01:30 JST
            let secs = 20771i64 * 86400 + 16 * 3600 + 30 * 60;
            (secs * 1000) as u64
        };
        assert_eq!(jst_stamp(ms), "2026-11-15T01:30:00+09:00");
    }

    /// Тик-харнесс: ин-мемори вики + сессии (CUP-гвард файра, #1231).
    struct MemWiki(Mutex<std::collections::HashMap<String, String>>);
    #[async_trait::async_trait]
    impl WikiRepo for MemWiki {
        async fn read_doc(&self, slug: &str) -> UsecaseResult<Option<String>> {
            Ok(self.0.lock().unwrap().get(slug).cloned())
        }
        async fn list_docs(&self, prefix: &str) -> UsecaseResult<Vec<String>> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .keys()
                .filter(|s| s.starts_with(prefix))
                .cloned()
                .collect())
        }
        async fn doc_shas(&self) -> UsecaseResult<Vec<(String, String)>> {
            Ok(Vec::new())
        }
        async fn write_doc(&self, slug: &str, content: &str, _m: &str) -> UsecaseResult<()> {
            self.0.lock().unwrap().insert(slug.into(), content.into());
            Ok(())
        }
        async fn read_doc_with_sha(
            &self,
            slug: &str,
        ) -> UsecaseResult<Option<crate::ports::DocSnapshot>> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .get(slug)
                .map(|c| crate::ports::DocSnapshot {
                    content: c.clone(),
                    blob_sha: "mem-sha".into(),
                }))
        }
        async fn delete_doc(
            &self,
            slug: &str,
            _old_blob_sha: &str,
            _message: &str,
        ) -> UsecaseResult<crate::ports::DocDeleteCommit> {
            self.0.lock().unwrap().remove(slug);
            Ok(crate::ports::DocDeleteCommit {
                commit_sha: "mem-commit".into(),
                post_check: crate::ports::PostCheck::ConfirmedAbsent,
            })
        }
        async fn append_doc(
            &self,
            slug: &str,
            line: &str,
            _m: &str,
            _now: &str,
        ) -> UsecaseResult<crate::AppendOutcome> {
            self.0
                .lock()
                .unwrap()
                .entry(slug.into())
                .or_default()
                .push_str(&format!("{line}\n"));
            Ok(crate::AppendOutcome {
                lines: 0,
                fm: crate::fm_guard::AppendFm::NoHeader,
            })
        }
    }

    struct TicksClock;
    impl Clock for TicksClock {
        fn utc_minute(&self) -> uwuwu_domain::UtcMinute {
            uwuwu_domain::UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            2000
        }
    }

    /// Настраиваемые часы: якорная семантика требует движения времени
    /// между тиками (якорь → плановая минута).
    struct SettableClock(std::sync::Mutex<u64>);
    impl SettableClock {
        fn at(ms: u64) -> Arc<Self> {
            Arc::new(Self(std::sync::Mutex::new(ms)))
        }
        fn set(&self, ms: u64) {
            *self.0.lock().unwrap() = ms;
        }
    }
    impl Clock for SettableClock {
        fn utc_minute(&self) -> uwuwu_domain::UtcMinute {
            uwuwu_domain::UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            *self.0.lock().unwrap()
        }
    }

    /// Epoch ms из UTC-полей (минуты JST-окна считаются тестами явно).
    fn epoch_ms(day: i64, hour: i64, minute: i64, extra_ms: i64) -> u64 {
        ((day * 86400 + hour * 3600 + minute * 60) * 1000 + extra_ms) as u64
    }

    /// Фиксированные часы (тишина/отложение: пороги от произвольного now).
    struct FixedClock(u64);
    impl Clock for FixedClock {
        fn utc_minute(&self) -> uwuwu_domain::UtcMinute {
            uwuwu_domain::UtcMinute {
                minute_of_day: 100,
                weekday: 3,
            }
        }
        fn now_ms(&self) -> u64 {
            self.0
        }
    }

    struct MemSessions {
        busy: std::sync::atomic::AtomicUsize,
        spawned: Mutex<Vec<String>>,
        /// true — create_session всегда Err (изоляция файра, ревью #1214).
        fail_create: std::sync::atomic::AtomicBool,
    }
    #[async_trait::async_trait]
    impl crate::ports::AgentSessionGateway for MemSessions {
        async fn create_session(&self, _spec: &crate::ports::SessionSpec) -> UsecaseResult<String> {
            if self.fail_create.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(crate::error::UsecaseError::Session(
                    "исполнитель недоступен".into(),
                ));
            }
            let id = format!("ses_{}", self.spawned.lock().unwrap().len() + 1);
            self.spawned.lock().unwrap().push(id.clone());
            Ok(id)
        }
        async fn prompt(&self, _s: &str, _t: &str) -> UsecaseResult<()> {
            Ok(())
        }
        async fn run_command(&self, _s: &str, _n: &str, _a: &str, _b: u64) -> UsecaseResult<()> {
            Ok(())
        }
        async fn liveness(&self, _s: &str) -> crate::ports::Liveness {
            crate::ports::Liveness::Alive
        }
        async fn delete_session(&self, _s: &str) -> UsecaseResult<()> {
            Ok(())
        }
        async fn last_activity_ms(&self, _s: &str) -> UsecaseResult<Option<u64>> {
            Ok(None)
        }
        async fn last_assistant_reply(
            &self,
            _s: &str,
        ) -> UsecaseResult<Option<crate::ports::AssistantReply>> {
            Ok(None)
        }
        async fn list_sessions(&self) -> UsecaseResult<Vec<crate::ports::SessionInfo>> {
            Ok((0..self.busy.load(std::sync::atomic::Ordering::SeqCst))
                .map(|n| crate::ports::SessionInfo {
                    id: format!("ses_busy_{n}"),
                    parent_id: None,
                    title: String::new(),
                    agent: String::new(),
                    directory: String::new(),
                    updated_ms: 0,
                    outcome: String::new(),
                    total_tokens: 0,
                    busy: true,
                })
                .collect())
        }
        async fn export_session(&self, _s: &str) -> UsecaseResult<String> {
            Ok(String::new())
        }
    }

    /// Сканируемый исполнитель для сеттлмента (#1480): список сессий
    /// задаёт тест — сессии ранов с их outcome/busy.
    struct ScanSessions {
        list: Mutex<Vec<crate::ports::SessionInfo>>,
        prompts: Mutex<Vec<(String, String)>>,
        probe: Mutex<Option<crate::ports::TurnProbe>>,
    }
    #[async_trait::async_trait]
    impl crate::ports::AgentSessionGateway for ScanSessions {
        async fn create_session(&self, _spec: &crate::ports::SessionSpec) -> UsecaseResult<String> {
            let id = format!("ses_new_{}", self.list.lock().unwrap().len() + 1);
            self.list.lock().unwrap().push(crate::ports::SessionInfo {
                id: id.clone(),
                parent_id: None,
                title: String::new(),
                agent: String::new(),
                directory: String::new(),
                updated_ms: 0,
                outcome: String::new(),
                total_tokens: 0,
                busy: true,
            });
            Ok(id)
        }
        async fn prompt(&self, s: &str, t: &str) -> UsecaseResult<()> {
            self.prompts.lock().unwrap().push((s.into(), t.into()));
            Ok(())
        }
        async fn run_command(&self, _s: &str, _n: &str, _a: &str, _b: u64) -> UsecaseResult<()> {
            Ok(())
        }
        async fn liveness(&self, _s: &str) -> crate::ports::Liveness {
            crate::ports::Liveness::Alive
        }
        async fn delete_session(&self, _s: &str) -> UsecaseResult<()> {
            Ok(())
        }
        async fn last_activity_ms(&self, _s: &str) -> UsecaseResult<Option<u64>> {
            Ok(None)
        }
        async fn last_assistant_reply(
            &self,
            _s: &str,
        ) -> UsecaseResult<Option<crate::ports::AssistantReply>> {
            Ok(None)
        }
        async fn list_sessions(&self) -> UsecaseResult<Vec<crate::ports::SessionInfo>> {
            Ok(self.list.lock().unwrap().clone())
        }
        async fn last_turn_probe(
            &self,
            _s: &str,
        ) -> UsecaseResult<Option<crate::ports::TurnProbe>> {
            Ok(self.probe.lock().unwrap().clone())
        }
        async fn export_session(&self, _s: &str) -> UsecaseResult<String> {
            Ok(String::new())
        }
    }

    fn cron_uc(
        wiki: Arc<MemWiki>,
        sessions: Arc<MemSessions>,
        cup: usize,
    ) -> (CronUseCase, Arc<MemCronState>) {
        let state = MemCronState::new();
        let u = CronUseCase::new(
            wiki,
            Arc::new(SessionRouter::uniform(sessions)),
            Arc::new(TicksClock),
            Arc::new(crate::spawn_models::models_fixture()),
            std::collections::HashMap::from([("uwuwu".to_string(), "/tmp/checkout".to_string())]),
            cup,
            state.clone(),
        );
        (u, state)
    }

    fn master_wiki() -> Arc<MemWiki> {
        Arc::new(MemWiki(Mutex::new(std::collections::HashMap::from([(
            "cron/тест/README".into(),
            "---\ntitle: Тест\nschedule: 5m\nproject: uwuwu\n---\nТело".into(),
        )]))))
    }

    #[tokio::test]
    async fn cron_fire_held_when_cup_full() {
        // Единый кап (#1231): крон-файр — запуск хода; при полном капе
        // файр откладывается, state-запись файра (last_fire/run-трек) НЕ
        // пишется — ран не считается состоявшимся, расписание перезапустит
        // файр. Метка отложения пишется — детект пропуска файра (#1480).
        // Первая встреча (#1517): тик якорит, файр — на следующем интервале.
        let wiki = master_wiki();
        let sessions = Arc::new(MemSessions {
            busy: 1.into(),
            spawned: Mutex::default(),
            fail_create: false.into(),
        });
        let clock = SettableClock::at(epoch_ms(20780, 1, 0, 0));
        let state = MemCronState::new();
        let u = cron_uc_clock(wiki, sessions.clone(), 1, clock.clone(), state.clone());
        let fired = u.tick().await.unwrap();
        assert!(fired.is_empty(), "первая встреча — якорь, не файр");
        clock.set(epoch_ms(20780, 1, 5, 0)); // +5 минут — интервал 5m due
        let fired = u.tick().await.unwrap();
        assert!(fired.is_empty(), "файр при полном капе отложен");
        assert!(sessions.spawned.lock().unwrap().is_empty(), "спавна нет");
        let row = state.row("тест");
        assert!(row.last_fire_ms.is_none(), "state-запись файра не пишется");
        assert!(row.run.is_none(), "run-трек не заводится");
        assert!(
            row.deferred_since_ms.is_some(),
            "метка отложения стоит — детект пропуска файра ведётся"
        );
    }

    #[tokio::test]
    async fn cron_fire_deferred_when_scan_fails() {
        // Отказная ветка (#1450): ВСЕ исполнители недоступны — файр
        // откладывается до свободного тика, ран не считается
        // состоявшимся (консистентно с конвейером). Частичный отказ
        // файр не останавливает — busy по живому union (тест ниже).
        let wiki = master_wiki();
        let sessions = Arc::new(FailingSessions);
        let state = MemCronState::new();
        let u = CronUseCase::new(
            wiki,
            Arc::new(SessionRouter::uniform(sessions)),
            Arc::new(TicksClock),
            Arc::new(crate::spawn_models::models_fixture()),
            std::collections::HashMap::from([("uwuwu".to_string(), "/tmp/checkout".to_string())]),
            7,
            state.clone(),
        );
        let fired = u.tick().await.unwrap();
        assert!(fired.is_empty(), "отказ скана — файр отложен");
    }

    #[tokio::test]
    async fn cron_fire_partial_degradation_fires() {
        // Смешанное здоровье (ревью #1450): один исполнитель отказной,
        // живой отвечает — файр идёт, busy считается по живому union.
        // Спавн уходит живому исполнителю (дефолт роутера). Первая
        // встреча якорится (#1517), файр — на следующем интервале.
        let wiki = master_wiki();
        let live_mem = Arc::new(MemSessions {
            busy: 0.into(),
            spawned: Mutex::default(),
            fail_create: false.into(),
        });
        let live: crate::router::Gateway = live_mem.clone();
        let failing: crate::router::Gateway = Arc::new(FailingSessions);
        let clock = SettableClock::at(epoch_ms(20780, 1, 0, 0));
        let state = MemCronState::new();
        let u = CronUseCase::new(
            wiki,
            Arc::new(SessionRouter::new(
                "node-a",
                live.clone(),
                vec![("node-b".into(), failing)],
                std::collections::HashMap::new(),
            )),
            clock.clone(),
            Arc::new(crate::spawn_models::models_fixture()),
            std::collections::HashMap::from([("uwuwu".to_string(), "/tmp/checkout".to_string())]),
            7,
            state.clone(),
        );
        u.tick().await.unwrap();
        clock.set(epoch_ms(20780, 1, 5, 0)); // +5 минут — интервал 5m due
        let fired = u.tick().await.unwrap();
        assert_eq!(
            fired.len(),
            1,
            "частичный отказ файр не морозит — busy по живому union"
        );
        assert_eq!(
            live_mem.spawned.lock().unwrap().len(),
            1,
            "спавн ушёл живому исполнителю"
        );
    }

    #[tokio::test]
    async fn cron_fire_passes_with_free_slot() {
        // Свободный слот: файр состоявшийся — state-запись (last_fire +
        // run-трек с сессией) + спавн. Первая встреча якорится (#1517),
        // файр — на следующем интервале.
        let wiki = master_wiki();
        let sessions = Arc::new(MemSessions {
            busy: 0.into(),
            spawned: Mutex::default(),
            fail_create: false.into(),
        });
        let clock = SettableClock::at(epoch_ms(20780, 1, 0, 0));
        let state = MemCronState::new();
        let u = cron_uc_clock(wiki, sessions.clone(), 1, clock.clone(), state.clone());
        let fired = u.tick().await.unwrap();
        assert!(fired.is_empty(), "первая встреча — якорь");
        clock.set(epoch_ms(20780, 1, 5, 0)); // +5 минут — интервал 5m due
        let fired = u.tick().await.unwrap();
        assert_eq!(fired.len(), 1, "файр при свободном слоте");
        assert_eq!(sessions.spawned.lock().unwrap().len(), 1);
        let row = state.row("тест");
        assert_eq!(
            row.last_fire_ms,
            Some(epoch_ms(20780, 1, 5, 0)),
            "факт файра в state"
        );
        let track = row.run.expect("run-трек заведён");
        assert_eq!(track.session, "ses_1", "сессия рана в учёте");
        assert!(state.saves() > 0, "save был");
    }

    /// CronUseCase поверх настраиваемых часов и готового state (тесты
    /// якорной семантики: потеря state, первая встреча крона).
    fn cron_uc_clock(
        wiki: Arc<MemWiki>,
        sessions: Arc<MemSessions>,
        cup: usize,
        clock: Arc<SettableClock>,
        state: Arc<MemCronState>,
    ) -> CronUseCase {
        CronUseCase::new(
            wiki,
            Arc::new(SessionRouter::uniform(sessions)),
            clock,
            Arc::new(crate::spawn_models::models_fixture()),
            std::collections::HashMap::from([("uwuwu".to_string(), "/tmp/checkout".to_string())]),
            cup,
            state,
        )
    }

    fn two_cron_masters() -> Arc<MemWiki> {
        Arc::new(MemWiki(Mutex::new(std::collections::HashMap::from([
            (
                "cron/sentry/README".into(),
                "---\ntitle: Sentry\nschedule: 0 5 * * *\nproject: uwuwu\n---\nТело".into(),
            ),
            (
                "cron/qa/README".into(),
                "---\ntitle: QA\nschedule: 30 1 * * *\nproject: uwuwu\n---\nТело".into(),
            ),
        ]))))
    }

    #[tokio::test]
    async fn state_loss_anchors_instead_of_mass_catchup() {
        // R2 (#1517, Д2): потеря state (битый файл/сброс) — пустой сторе.
        // Ни одного файра: кроны якорятся и ждут своих плановых минут.
        // Прежнее поведение — масс-догон прошлых плановых минут разом
        // (всплеск пяти кронов 23.11 05:37–05:41).
        let sessions = Arc::new(MemSessions {
            busy: 0.into(),
            spawned: Mutex::default(),
            fail_create: false.into(),
        });
        let clock = SettableClock::at(epoch_ms(20780, 1, 0, 0)); // 23.11 10:00 JST
        let lost = MemCronState::new();
        let u = cron_uc_clock(
            two_cron_masters(),
            sessions.clone(),
            7,
            clock.clone(),
            lost.clone(),
        );
        let fired = u.tick().await.unwrap();
        assert!(fired.is_empty(), "потеря state — догона нет");
        assert!(sessions.spawned.lock().unwrap().is_empty(), "спавнов нет");
        assert_eq!(lost.row("sentry").last_fire_ms, None, "факта файра нет");
        assert_eq!(
            lost.row("sentry").anchor_ms,
            Some(epoch_ms(20780, 1, 0, 0)),
            "якорь первой встречи записан"
        );
        assert_eq!(lost.row("qa").anchor_ms, Some(epoch_ms(20780, 1, 0, 0)));
    }

    #[tokio::test]
    async fn new_cron_anchors_then_fires_next_scheduled_minute() {
        // R3 (#1517): крон без факта (первая встреча после деплоя/завода)
        // не файрит «сразу» — якорится и файрит ближайшую плановую минуту.
        let wiki = Arc::new(MemWiki(Mutex::new(std::collections::HashMap::from([(
            "cron/daily/README".into(),
            "---\ntitle: Daily\nschedule: 01:30\nproject: uwuwu\n---\nТело".into(),
        )]))));
        let sessions = Arc::new(MemSessions {
            busy: 0.into(),
            spawned: Mutex::default(),
            fail_create: false.into(),
        });
        let clock = SettableClock::at(epoch_ms(20780, 5, 0, 0)); // 23.11 14:00 JST
        let state = MemCronState::new();
        let u = cron_uc_clock(wiki, sessions.clone(), 7, clock.clone(), state.clone());
        let fired = u.tick().await.unwrap();
        assert!(fired.is_empty(), "первая встреча — файра нет");
        assert!(
            sessions.spawned.lock().unwrap().is_empty(),
            "спавна при якоре нет"
        );
        assert_eq!(state.row("daily").anchor_ms, Some(epoch_ms(20780, 5, 0, 0)));
        // Ближайшая плановая минута: 24.11 01:31 JST — файр
        clock.set(epoch_ms(20780, 16, 31, 0));
        let fired = u.tick().await.unwrap();
        assert_eq!(fired.len(), 1, "файр в плановую минуту после якоря");
        assert_eq!(
            state.row("daily").last_fire_ms,
            Some(epoch_ms(20780, 16, 31, 0))
        );
        assert_eq!(
            state.row("daily").anchor_ms,
            Some(epoch_ms(20780, 5, 0, 0)),
            "якорь остаётся, погашен фактом"
        );
    }

    /// CronUseCase поверх готового роутера и фиксированных часов (тесты
    /// сеттлмента/тишины/пропуска: state сеется напрямую, файр не нужен).
    fn cron_uc_router(
        router: SessionRouter,
        now_ms: u64,
        cup: usize,
    ) -> (CronUseCase, Arc<MemCronState>) {
        let state = MemCronState::new();
        let u = CronUseCase::new(
            master_wiki(),
            Arc::new(router),
            Arc::new(FixedClock(now_ms)),
            Arc::new(crate::spawn_models::models_fixture()),
            std::collections::HashMap::from([("uwuwu".to_string(), "/tmp/checkout".to_string())]),
            cup,
            state.clone(),
        );
        (u, state)
    }

    fn cron_uc_scan(
        listed: Vec<crate::ports::SessionInfo>,
        now_ms: u64,
    ) -> (CronUseCase, Arc<MemCronState>) {
        let scan: crate::router::Gateway = Arc::new(ScanSessions {
            list: Mutex::new(listed),
            prompts: Mutex::default(),
            probe: Mutex::default(),
        });
        cron_uc_router(SessionRouter::uniform(scan), now_ms, 7)
    }

    /// Трек живого рана в state (после файра).
    /// Трек живого рана в state: fired_ms — момент файра (тишина),
    /// last_fire_ms — независим (свежий last_fire гасит повторный файр
    /// 5m-интервала в тестах сеттлмента).
    fn run_track(session: &str, fired_ms: u64, last_fire_ms: u64) -> CronRow {
        CronRow {
            last_fire_ms: Some(last_fire_ms),
            anchor_ms: None,
            deferred_since_ms: None,
            run: Some(CronRunTrack {
                session: session.into(),
                fired_ms,
                prev_fire_ms: None,
                usage_retries: 0,
            }),
            fails: 0,
            ..CronRow::default()
        }
    }

    fn sess(id: &str, outcome: &str, busy: bool) -> crate::ports::SessionInfo {
        crate::ports::SessionInfo {
            id: id.into(),
            parent_id: None,
            title: String::new(),
            agent: String::new(),
            directory: String::new(),
            updated_ms: 0,
            outcome: outcome.into(),
            total_tokens: 100,
            busy,
        }
    }

    #[tokio::test]
    async fn settlement_success_closes_run_quietly() {
        // Завершение рана снимается с сессии исполнителя (#1480): ход
        // завершён (не busy, outcome выставлен) → трек закрыт, отказов нет.
        // last_fire свежий — интервал не рефайрится поверх сеттлмента.
        let (u, state) = cron_uc_scan(vec![sess("ses_1", "succeeded", false)], 1_000_000_000);
        state.set_cron_row("тест", run_track("ses_1", 999_940_000, 999_940_000));
        u.tick().await.unwrap();
        let row = state.row("тест");
        assert!(row.run.is_none(), "успешный ран закрыт");
        assert_eq!(row.fails, 0, "успех — отказов нет");
    }

    #[tokio::test]
    async fn settlement_failed_outcome_signals() {
        let (u, state) = cron_uc_scan(vec![sess("ses_1", "failed", false)], 1_000_000_000);
        state.set_cron_row("тест", run_track("ses_1", 999_940_000, 999_940_000));
        u.tick().await.unwrap();
        let row = state.row("тест");
        assert!(row.run.is_none(), "закрытый ран не висит");
        assert_eq!(row.fails, 1, "ошибка исполнителя — отказ");
        // Причина сеттлмента закреплена (#2828, ревью раунд 2).
        assert_eq!(
            row.last_fail_reason.as_deref(),
            Some("ран завершился ошибкой исполнителя")
        );
    }

    /// #3132: usage-упавший ран не закрывается отказом — после окна
    /// TTL повторный промпт в ту же сессию с исходным prev_fire,
    /// last_fire не двигается; успешный ход после повтора сеттлится
    /// без fail-записи.
    #[tokio::test]
    async fn usage_failed_run_reprompts_after_window_3132() {
        let now = 1_000_000_000_000u64;
        let fake = Arc::new(ScanSessions {
            list: Mutex::new(vec![sess("ses_1", "failed", false)]),
            prompts: Mutex::default(),
            probe: Mutex::new(Some(crate::ports::TurnProbe {
                error: Some(crate::ports::TurnError {
                    kind: "provider.quota".into(),
                    status: Some(429),
                    message: "Usage limit reached for 5 hour {\"code\":\"1308\"}".into(),
                }),
                idle_outcome: Some("failed".into()),
                superseded: false,
                death_created_ms: Some(
                    now - crate::pipeline::rate_limit_recovery::RATE_LIMIT_FALLBACK_TTL_MS - 60_000,
                ),
            })),
        });
        let gateway: crate::router::Gateway = fake.clone();
        let (u, state) = cron_uc_router(SessionRouter::uniform(gateway), now, 7);
        let fired = now - 3_600_000;
        let mut row = run_track("ses_1", fired, fired);
        row.run.as_mut().unwrap().prev_fire_ms = Some(fired - 86_400_000);
        // last_fire свежий (5m-расписание не due): рефайр поверх сеттлмента не нужен.
        row.last_fire_ms = Some(now - 60_000);
        state.set_cron_row("тест", row);

        u.tick().await.unwrap();
        let prompts = fake.prompts.lock().unwrap().clone();
        assert_eq!(prompts.len(), 1, "повторный промпт после окна: {prompts:?}");
        assert_eq!(prompts[0].0, "ses_1", "повтор — в ту же сессию");
        let row = state.row("тест");
        assert!(row.run.is_some(), "ран жив после повтора");
        assert_eq!(row.run.as_ref().unwrap().fired_ms, now, "попытка в треке");
        assert_eq!(
            row.run.as_ref().unwrap().prev_fire_ms,
            Some(fired - 86_400_000),
            "prev_fire исходного рана сохранён"
        );
        assert_eq!(
            row.last_fire_ms,
            Some(now - 60_000),
            "слот расписания не двигался"
        );
        assert_eq!(row.fails, 0, "usage-провал — не отказ");

        // Ход после повтора завершается успешно — сеттлмент без fail.
        *fake.list.lock().unwrap() = vec![sess("ses_1", "succeeded", false)];
        *fake.probe.lock().unwrap() = None;
        u.tick().await.unwrap();
        let row = state.row("тест");
        assert!(row.run.is_none(), "успешный ран закрыт");
        assert_eq!(row.fails, 0, "отказов нет");
        assert_eq!(fake.prompts.lock().unwrap().len(), 1, "дальше промптов нет");
    }

    #[tokio::test]
    async fn settlement_missing_session_signals() {
        // Все исполнители живы, сессии рана нет — ран погиб (снесён).
        let (u, state) = cron_uc_scan(vec![sess("ses_other", "succeeded", false)], 1_000_000_000);
        state.set_cron_row("тест", run_track("ses_1", 999_940_000, 999_940_000));
        u.tick().await.unwrap();
        let row = state.row("тест");
        assert!(row.run.is_none());
        assert_eq!(row.fails, 1, "исчезнувшая сессия — отказ");
        assert_eq!(
            row.last_fail_reason.as_deref(),
            Some("сессия рана исчезла у исполнителя")
        );
    }

    #[tokio::test]
    async fn settlement_holds_busy_and_failed_executor() {
        // busy — ход в полёте: трек жив. Отказной исполнитель — слепой
        // hold: сессии невидимы скану, суждение откладывается без ложной
        // тревоги (семантика #1263).
        let (u, state) = cron_uc_scan(vec![sess("ses_1", "", true)], 1_000_000_000);
        state.set_cron_row("тест", run_track("ses_1", 999_940_000, 999_940_000));
        u.tick().await.unwrap();
        assert!(state.row("тест").run.is_some(), "busy — ран жив");

        let scan: crate::router::Gateway = Arc::new(ScanSessions {
            list: Mutex::new(vec![sess("ses_x", "succeeded", false)]),
            prompts: Mutex::default(),
            probe: Mutex::default(),
        });
        let failing: crate::router::Gateway = Arc::new(FailingSessions);
        let (u2, state2) = cron_uc_router(
            SessionRouter::new(
                "node-a",
                scan,
                vec![("node-b".into(), failing)],
                std::collections::HashMap::new(),
            ),
            1_000_000_000,
            7,
        );
        state2.set_cron_row("тест", run_track("ses_1", 999_940_000, 999_940_000));
        u2.tick().await.unwrap();
        let row = state2.row("тест");
        assert!(row.run.is_some(), "отказной исполнитель — hold, трек жив");
        assert_eq!(row.fails, 0, "ложной тревоги нет");
    }

    /// Роутер «node-a/node-b»: node-a отдаёт `listed` и пробу `probe`,
    /// node-b отказывает скан (#3334: частичная деградация исполнителя).
    fn degraded_uc(
        listed: Vec<crate::ports::SessionInfo>,
        probe: Option<crate::ports::TurnProbe>,
        now: u64,
    ) -> (CronUseCase, Arc<MemCronState>, Arc<ScanSessions>) {
        let fake = Arc::new(ScanSessions {
            list: Mutex::new(listed),
            prompts: Mutex::default(),
            probe: Mutex::new(probe),
        });
        let scan: crate::router::Gateway = fake.clone();
        let failing: crate::router::Gateway = Arc::new(FailingSessions);
        let (u, state) = cron_uc_router(
            SessionRouter::new(
                "node-a",
                scan,
                vec![("node-b".into(), failing)],
                std::collections::HashMap::new(),
            ),
            now,
            7,
        );
        (u, state, fake)
    }

    fn usage_probe(now: u64) -> crate::ports::TurnProbe {
        crate::ports::TurnProbe {
            error: Some(crate::ports::TurnError {
                kind: "provider.quota".into(),
                status: Some(429),
                message: "Usage limit reached for 5 hour {\"code\":\"1308\"}".into(),
            }),
            idle_outcome: Some("failed".into()),
            superseded: false,
            death_created_ms: Some(
                now - crate::pipeline::rate_limit_recovery::RATE_LIMIT_FALLBACK_TTL_MS - 60_000,
            ),
        }
    }

    /// UC-3334-1 (#3334): сессия рана видна в union-скане доступного
    /// исполнителя — отказ соседнего исполнителя не мешает судить ран:
    /// usage-провал после окна повторяется в ту же сессию.
    #[tokio::test]
    async fn usage_failed_run_retries_with_degraded_sibling_executor_3334() {
        let now = 1_000_000_000_000u64;
        let (u, state, fake) = degraded_uc(
            vec![sess("ses_1", "failed", false)],
            Some(usage_probe(now)),
            now,
        );
        let fired = now - 3_600_000;
        let mut row = run_track("ses_1", fired, fired);
        row.last_fire_ms = Some(now - 60_000);
        state.set_cron_row("тест", row);

        u.tick().await.unwrap();
        let prompts = fake.prompts.lock().unwrap().clone();
        assert_eq!(prompts.len(), 1, "повтор при отказном соседе: {prompts:?}");
        assert_eq!(prompts[0].0, "ses_1", "повтор — в ту же сессию");
        assert!(prompts[0].1.contains("Cron-run-id"), "полный промпт рана");
        let row = state.row("тест");
        assert!(row.run.is_some(), "ран жив после повтора");
        assert_eq!(row.run.as_ref().unwrap().fired_ms, now, "попытка в треке");
        assert_eq!(row.fails, 0, "usage-провал — не отказ");
    }

    /// UC-3334-1, красный тест uwuwu#2973 (вариант А): завершённый
    /// видимый ран на рубеже тишины при `failed=["node-b"]` — отказа нет.
    #[tokio::test]
    async fn visible_succeeded_run_settles_with_degraded_sibling_executor_2973() {
        let now = 1_000_000_000_000u64;
        let (u, state, _) = degraded_uc(vec![sess("ses_1", "succeeded", false)], None, now);
        let fired = now - crate::runtime_values::cron_run_silence_ms() - 1;
        state.set_cron_row("тест", run_track("ses_1", fired, now - 60_000));
        u.tick().await.unwrap();
        let row = state.row("тест");
        assert!(row.run.is_none(), "успешный ран закрыт");
        assert_eq!(row.fails, 0, "тишина не закрыла видимый успешный ран");
        assert!(
            !row.last_fail_reason
                .as_deref()
                .unwrap_or_default()
                .contains("тишина"),
            "причины тишины быть не должно: {:?}",
            row.last_fail_reason
        );
    }

    /// UC-3334-2: невидимая сессия при отказном исполнителе — слепой
    /// hold, а закрытие по тишины называет недоступных исполнителей.
    #[tokio::test]
    async fn invisible_run_silence_names_degraded_executor_3334() {
        let now = 1_000_000_000_000u64;
        let (u, state, _) = degraded_uc(vec![sess("ses_other", "succeeded", false)], None, now);
        let fired = now - crate::runtime_values::cron_run_silence_ms() - 1;
        state.set_cron_row("тест", run_track("ses_1", fired, now - 60_000));
        u.tick().await.unwrap();
        let row = state.row("тест");
        assert!(row.run.is_none(), "тишина закрывает эпизод");
        assert_eq!(row.fails, 1);
        let reason = row.last_fail_reason.as_deref().unwrap_or_default();
        assert!(
            reason.contains("исполнители недоступны: node-b"),
            "причина называет недоступного исполнителя: {reason}"
        );
        assert!(reason.contains("тишина рана"), "{reason}");
    }

    /// Предел повторов (#3334, раунд 1 план-ревью): после 12 доставленных
    /// повторов usage-провал закрывает ран с причиной, а не молча.
    #[tokio::test]
    async fn usage_retry_cap_closes_run_3334() {
        let now = 1_000_000_000_000u64;
        let (u, state, fake) = degraded_uc(
            vec![sess("ses_1", "failed", false)],
            Some(usage_probe(now)),
            now,
        );
        let fired = now - 3_600_000;
        let mut row = run_track("ses_1", fired, fired);
        // last_fire в момент now: закрытие по пределу не рефайрит расписание
        // в том же тике — проверяем именно закрытие.
        row.last_fire_ms = Some(now);
        row.run.as_mut().unwrap().usage_retries = USAGE_RETRY_CAP - 1;
        state.set_cron_row("тест", row);

        u.tick().await.unwrap();
        let row = state.row("тест");
        assert!(row.run.is_some(), "последний повтор доставлен");
        assert_eq!(row.run.as_ref().unwrap().usage_retries, USAGE_RETRY_CAP);
        assert_eq!(fake.prompts.lock().unwrap().len(), 1);

        // Тот же usage-провал старше окна у рана с исчерпанным пределом.
        u.tick().await.unwrap();
        let row = state.row("тест");
        assert!(row.run.is_none(), "выше предела ран закрыт");
        assert_eq!(row.fails, 1);
        let reason = row.last_fail_reason.as_deref().unwrap_or_default();
        assert!(reason.contains("12 повторов"), "{reason}");
        assert_eq!(
            fake.prompts.lock().unwrap().len(),
            1,
            "повтора выше предела нет"
        );
    }

    #[tokio::test]
    async fn settlement_holds_crash_track_without_session() {
        // Crash-семантика файра (#1480): state-запись до спавна, краш
        // между записью и спавном оставляет трек без сессии. Сеттлмент
        // не судит вслепую (ветка пустой сессии), тишина-детект закроет
        // эпизод по порогу — свежий crash-трек не отказ и не рефайр.
        let now = 1_000_000_000_000u64;
        let (u, state) = cron_uc_scan(vec![sess("ses_1", "succeeded", false)], now);
        state.set_cron_row("тест", run_track("", now - 60_000, now - 60_000));
        u.tick().await.unwrap();
        let row = state.row("тест");
        assert!(row.run.is_some(), "crash-трек без сессии не сеттлится");
        assert_eq!(row.fails, 0, "ложной тревоги нет");
    }

    #[tokio::test]
    async fn silence_closes_crash_track_over_threshold() {
        // Реалистичный crash-таймлайн (#1480): файр умер между записью
        // state и спавном (last_fire = fired_ms = момент краша). Через
        // порог тишины эпизод закрывается отказом (UC-02), интервал к
        // этому моменту снова due — тот же тик перезапускает ран
        // (восстановление без ручного вмешательства).
        let now = 1_000_000_000_000u64;
        let (u, state) = cron_uc_scan(vec![sess("ses_1", "succeeded", false)], now);
        state.set_cron_row(
            "тест",
            run_track(
                "",
                now - crate::runtime_values::cron_run_silence_ms() - 1,
                now - crate::runtime_values::cron_run_silence_ms() - 1,
            ),
        );
        u.tick().await.unwrap();
        let row = state.row("тест");
        assert_eq!(row.fails, 1, "тишина закрыла crash-эпизод отказом");
        assert_eq!(
            row.last_fire_ms,
            Some(now),
            "интервал снова due — тот же тик перезапустил ран"
        );
        assert!(row.run.is_some(), "новый ран живёт в треке");
    }

    #[tokio::test]
    async fn silence_over_threshold_signals_and_closes() {
        // Тишина рана (UC-02): файр был, завершения нет > 6 ч → отказ +
        // эпизод закрыт. Сессия busy — сеттлмент держит, тишина закрывает;
        // last_fire свежий — интервал не рефайрится.
        let now = 1_000_000_000_000u64;
        let (u, state) = cron_uc_scan(vec![sess("ses_1", "", true)], now);
        state.set_cron_row(
            "тест",
            run_track(
                "ses_1",
                now - crate::runtime_values::cron_run_silence_ms() - 1,
                now - 60_000,
            ),
        );
        u.tick().await.unwrap();
        let row = state.row("тест");
        assert!(row.run.is_none(), "тишина закрывает эпизод");
        assert_eq!(row.fails, 1);
        // Причина тишины закреплена в учёте (#2828, ревью раунд 1, Low).
        let reason = row.last_fail_reason.as_deref().unwrap_or_default();
        assert!(reason.contains("тишина рана"), "{reason}");
        assert_eq!(row.last_fail_ms, Some(now));
    }

    #[tokio::test]
    async fn silence_below_threshold_holds() {
        let now = 1_000_000_000_000u64;
        let (u, state) = cron_uc_scan(vec![sess("ses_1", "", true)], now);
        state.set_cron_row(
            "тест",
            run_track(
                "ses_1",
                now - crate::runtime_values::cron_run_silence_ms() + 60_000,
                now - 60_000,
            ),
        );
        u.tick().await.unwrap();
        assert!(state.row("тест").run.is_some(), "до порога ран жив");
        assert_eq!(state.row("тест").fails, 0);
    }

    #[tokio::test]
    async fn missed_fire_over_threshold_signals() {
        // Пропущенный файр: крон с якорем (факт первой встречи) держится
        // due (CUP полон), отложение > 6 ч → отказ; метка эпизода
        // сбрасывается, state-запись файра не пишется.
        let now = 1_000_000_000_000u64;
        let sessions: crate::router::Gateway = Arc::new(MemSessions {
            busy: 1.into(),
            spawned: Mutex::default(),
            fail_create: false.into(),
        });
        let (u, state) = cron_uc_router(SessionRouter::uniform(sessions), now, 1);
        state.set_cron_row(
            "тест",
            CronRow {
                last_fire_ms: None,
                anchor_ms: Some(now - crate::runtime_values::cron_run_silence_ms() - 60_000),
                deferred_since_ms: Some(now - crate::runtime_values::cron_run_silence_ms() - 1),
                run: None,
                fails: 0,
                ..CronRow::default()
            },
        );
        let fired = u.tick().await.unwrap();
        assert!(fired.is_empty(), "CUP полон — файра нет");
        let row = state.row("тест");
        assert_eq!(row.fails, 1, "пропущенный файр — отказ");
        assert!(row.last_fire_ms.is_none(), "файр не состоялся — записи нет");
        // Сегмент перезапущен с «сейчас» (#2828, ревью раунд 2): метка
        // эпизода не сбрасывается в None — истечение окна после порога
        // всё равно обязано оставить запись потери.
        assert_eq!(row.deferred_since_ms, Some(now), "сегмент перезапущен");
        // Периодическая причина эпизода — в last_fail (#2828, ревью Low).
        let reason = row.last_fail_reason.as_deref().unwrap_or_default();
        assert!(reason.contains("отложение"), "{reason}");
    }

    #[tokio::test]
    async fn missed_fire_deferred_below_threshold_no_signal() {
        let now = 1_000_000_000_000u64;
        let sessions: crate::router::Gateway = Arc::new(MemSessions {
            busy: 1.into(),
            spawned: Mutex::default(),
            fail_create: false.into(),
        });
        let (u, state) = cron_uc_router(SessionRouter::uniform(sessions), now, 1);
        // Якорь 5 минут назад: интервал 5m — файр due, CUP полон держит.
        state.set_cron_row(
            "тест",
            CronRow {
                last_fire_ms: None,
                anchor_ms: Some(now - 300_000),
                deferred_since_ms: None,
                run: None,
                fails: 0,
                ..CronRow::default()
            },
        );
        let fired = u.tick().await.unwrap();
        assert!(fired.is_empty());
        let row = state.row("тест");
        assert_eq!(row.fails, 0, "свежее отложение — не отказ");
        assert!(row.deferred_since_ms.is_some(), "метка отложения стоит");
    }

    #[tokio::test]
    async fn signals_anti_repeat_within_cooldown() {
        // Анти-повтор (#1281-философия): два сбоя разных кронов в одном
        // тике (порог 1, cooldown) — один ТГ на эпизод, счётчики у обоих.
        let mut docs = std::collections::HashMap::new();
        for (name, title) in [("тест-1", "Тест 1"), ("тест-2", "Тест 2")] {
            docs.insert(
                format!("cron/{name}/README"),
                format!("---\ntitle: {title}\nschedule: 5m\nproject: uwuwu\n---\nТело"),
            );
        }
        let wiki = Arc::new(MemWiki(Mutex::new(docs)));
        let sessions = Arc::new(MemSessions {
            busy: 0.into(),
            spawned: Mutex::default(),
            fail_create: true.into(),
        });
        let clock = SettableClock::at(epoch_ms(20780, 1, 0, 0));
        let state = MemCronState::new();
        let u = cron_uc_clock(wiki, sessions, 7, clock.clone(), state.clone());
        u.tick().await.unwrap(); // якорь первой встречи (#1517)
        clock.set(epoch_ms(20780, 1, 5, 0)); // +5 минут — оба due, спавны падают
        let fired = u.tick().await.unwrap();
        assert!(fired.is_empty(), "спавны не удались");
        assert_eq!(state.row("тест-1").fails, 1);
        assert_eq!(state.row("тест-2").fails, 1);
    }

    #[tokio::test]
    async fn cron_failure_counts_without_send() {
        // Сигнал только в лог (#2349): счётчик отказов ведётся.
        let wiki = master_wiki();
        let sessions = Arc::new(MemSessions {
            busy: 0.into(),
            spawned: Mutex::default(),
            fail_create: true.into(),
        });
        let clock = SettableClock::at(epoch_ms(20780, 1, 0, 0));
        let state = MemCronState::new();
        let u = cron_uc_clock(wiki, sessions, 7, clock.clone(), state.clone());
        u.tick().await.unwrap(); // якорь первой встречи (#1517)
        clock.set(epoch_ms(20780, 1, 5, 0)); // +5 минут — файр, спавн падает
        let fired = u.tick().await.unwrap();
        assert!(fired.is_empty());
        let row = state.row("тест");
        assert_eq!(row.fails, 1, "отказ посчитан");
        // Видимая запись отказа (#2828): время + причина с текстом ошибки
        // исполнителя в state, не только префикс в ротируемом логе.
        assert_eq!(row.last_fail_ms, Some(epoch_ms(20780, 1, 5, 0)));
        let reason = row.last_fail_reason.as_deref().unwrap_or_default();
        assert!(reason.starts_with("спавн крон-рана не удался"), "{reason}");
        assert!(reason.contains("исполнитель недоступен"), "{reason}");
    }

    #[tokio::test]
    async fn superseded_deferred_minute_is_recorded_as_fail() {
        // #2828: файр `30 7 * * *` держится полным CUP дольше суток.
        // Окно позднего запуска на следующих сутках отдаёт свежую
        // минуту — прежняя (07:30 прошлых суток) потеряна навсегда и
        // обязана оставить отказ с причиной, а не гаснуть молча.
        let wiki = Arc::new(MemWiki(Mutex::new(std::collections::HashMap::from([(
            "cron/тест/README".into(),
            "---\ntitle: Тест\nschedule: 30 7 * * *\nproject: uwuwu\n---\nТело".into(),
        )]))));
        let sessions = Arc::new(MemSessions {
            busy: 1.into(),
            spawned: Mutex::default(),
            fail_create: false.into(),
        });
        // 07:31 JST = 22:31 UTC прошлых суток; факт — вчерашний файр.
        let t1 = epoch_ms(20780, 22, 31, 0);
        let clock = SettableClock::at(t1);
        let state = MemCronState::new();
        state.set_cron_row(
            "тест",
            CronRow {
                last_fire_ms: Some(epoch_ms(20779, 22, 31, 0)),
                ..CronRow::default()
            },
        );
        let u = cron_uc_clock(wiki, sessions, 1, clock.clone(), state.clone());
        let fired = u.tick().await.unwrap();
        assert!(fired.is_empty(), "CUP полон — файр отложен");
        let row1 = state.row("тест");
        assert_eq!(row1.fails, 0, "первое отложение — ещё не отказ");
        let minute1 = row1.deferred_minute.expect("плановая минута ведётся");
        // Следующие сутки, CUP по-прежнему полон.
        let t2 = epoch_ms(20781, 22, 31, 0);
        clock.set(t2);
        let fired = u.tick().await.unwrap();
        assert!(fired.is_empty());
        let row2 = state.row("тест");
        assert_eq!(
            row2.fails, 1,
            "вытесненная минута — один отказ (без дубля порога)"
        );
        // Запись потери — в слоте miss (#2828, ревью раунд 1): периодические
        // причины его не затирают.
        let reason = row2.last_miss_reason.as_deref().unwrap_or_default();
        assert!(reason.contains("вытеснена"), "{reason}");
        assert!(reason.contains("2026-11-24T07:30:00+09:00"), "{reason}");
        assert!(reason.contains("CUP полон"), "{reason}");
        assert!(reason.contains("потеряно минут: 1"), "{reason}");
        assert_eq!(row2.last_miss_ms, Some(t2));
        assert!(row2.last_fail_reason.is_none(), "порог в этом тике молчит");
        assert!(
            row2.deferred_minute.expect("минута переехала") > minute1,
            "deferred_minute — свежая плановая минута"
        );
        // Третий тик (+21 минута): пороговый детект эпизода срабатывает —
        // причина пишется в last_fail, запись потери переживает его.
        clock.set(epoch_ms(20781, 22, 52, 0));
        let fired = u.tick().await.unwrap();
        assert!(fired.is_empty());
        let row3 = state.row("тест");
        assert_eq!(row3.fails, 2, "пороговый отказ — второй");
        let fail_reason = row3.last_fail_reason.as_deref().unwrap_or_default();
        assert!(fail_reason.contains("отложение"), "{fail_reason}");
        let miss_reason = row3.last_miss_reason.as_deref().unwrap_or_default();
        assert!(
            miss_reason.contains("вытеснена"),
            "запись потери пережила пороговый детект: {miss_reason}"
        );
        assert_eq!(row3.last_miss_ms, Some(t2), "штамп потери не тронут");
    }

    #[tokio::test]
    async fn unreachable_executors_still_arm_and_record_miss() {
        // #2828 (ревью раунд 1): ветка «все исполнители недоступны» не
        // выходит до записи строк — отложение взводится, вытеснение
        // следующей минутой фиксируется потерей с причиной недоступности.
        let wiki = Arc::new(MemWiki(Mutex::new(std::collections::HashMap::from([(
            "cron/тест/README".into(),
            "---\ntitle: Тест\nschedule: 30 7 * * *\nproject: uwuwu\n---\nТело".into(),
        )]))));
        let clock = SettableClock::at(epoch_ms(20780, 22, 31, 0));
        let state = MemCronState::new();
        state.set_cron_row(
            "тест",
            CronRow {
                last_fire_ms: Some(epoch_ms(20779, 22, 31, 0)),
                ..CronRow::default()
            },
        );
        let failing: crate::router::Gateway = Arc::new(FailingSessions);
        let u = CronUseCase::new(
            wiki,
            Arc::new(SessionRouter::uniform(failing)),
            clock.clone(),
            Arc::new(crate::spawn_models::models_fixture()),
            std::collections::HashMap::from([("uwuwu".to_string(), "/tmp/checkout".to_string())]),
            7,
            state.clone(),
        );
        let fired = u.tick().await.unwrap();
        assert!(fired.is_empty(), "исполнители недоступны — файра нет");
        let row1 = state.row("тест");
        assert!(
            row1.deferred_since_ms.is_some(),
            "отложение взведено и без исполнителей"
        );
        assert!(row1.deferred_minute.is_some(), "плановая минута ведётся");
        assert_eq!(row1.fails, 0);
        clock.set(epoch_ms(20781, 22, 31, 0));
        u.tick().await.unwrap();
        let row2 = state.row("тест");
        assert_eq!(
            row2.fails, 1,
            "вытеснение под отказом исполнителей — потеря"
        );
        let reason = row2.last_miss_reason.as_deref().unwrap_or_default();
        assert!(reason.contains("исполнители недоступны"), "{reason}");
    }

    #[test]
    fn spawn_fail_reason_caps_error_text() {
        // Потолок причины спавна (#2828, ревью раунд 2): одна строка,
        // текст ошибки обрезан, переводы строки схлопнуты.
        let long = "x".repeat(500);
        let reason = spawn_fail_reason("спавн крон-рана не удался", &long.as_str());
        assert!(
            reason.starts_with("спавн крон-рана не удался: xxxx"),
            "{reason}"
        );
        assert!(
            reason.chars().count() <= 200 + 28,
            "потолок: {}",
            reason.len()
        );
        let multiline = spawn_fail_reason("префикс", &"строка1\nстрока2".to_string().as_str());
        assert_eq!(multiline, "префикс: строка1 строка2");
    }

    #[tokio::test]
    async fn window_expiry_after_threshold_reset_still_records_miss() {
        // #2828 (ревью раунд 2, проба R3): порог перезапускает сегмент;
        // окно Once, истёкшее после порогового тика, обязано оставить
        // запись потери в слоте miss, а не только пороговую причину.
        let wiki = Arc::new(MemWiki(Mutex::new(std::collections::HashMap::from([(
            "cron/тест/README".into(),
            "---\ntitle: Тест\nschedule: 06:00 15.11\nproject: uwuwu\n---\nТело".into(),
        )]))));
        let sessions = Arc::new(MemSessions {
            busy: 1.into(),
            spawned: Mutex::default(),
            fail_create: false.into(),
        });
        let clock = SettableClock::at(epoch_ms(20771, 21, 5, 0)); // 06:05 JST 15.11
        let state = MemCronState::new();
        let u = cron_uc_clock(wiki, sessions, 1, clock.clone(), state.clone());
        u.tick().await.unwrap();
        assert_eq!(state.row("тест").fails, 0, "отложение взведено");
        // Порог тишины спустя: эпизод не прерывается, сегмент перезапущен.
        let t_threshold =
            epoch_ms(20771, 21, 5, 0) + crate::runtime_values::cron_run_silence_ms() + 60_000;
        clock.set(t_threshold);
        u.tick().await.unwrap();
        let row = state.row("тест");
        assert_eq!(row.fails, 1, "пороговый отказ");
        assert!(
            row.deferred_since_ms.is_some(),
            "метка эпизода жива после порога"
        );
        // Следующий день: окно Once истекло — потеря обязана записаться.
        clock.set(epoch_ms(20772, 21, 5, 0));
        u.tick().await.unwrap();
        let row = state.row("тест");
        assert_eq!(row.fails, 2, "истечение окна — второй отказ");
        let reason = row.last_miss_reason.as_deref().unwrap_or_default();
        assert!(reason.contains("окно позднего запуска истекло"), "{reason}");
    }

    #[tokio::test]
    async fn supersede_reason_remembers_holder() {
        // #2828 (ревью раунд 2, проба R6): держатель запомнен при взводе;
        // в тик обнаружения вытеснения кап уже свободен — причина всё
        // равно называет CUP, а не голое «отложение».
        let wiki = Arc::new(MemWiki(Mutex::new(std::collections::HashMap::from([(
            "cron/тест/README".into(),
            "---\ntitle: Тест\nschedule: 30 7 * * *\nproject: uwuwu\n---\nТело".into(),
        )]))));
        let sessions = Arc::new(MemSessions {
            busy: 1.into(),
            spawned: Mutex::default(),
            fail_create: false.into(),
        });
        let clock = SettableClock::at(epoch_ms(20780, 22, 31, 0));
        let state = MemCronState::new();
        state.set_cron_row(
            "тест",
            CronRow {
                last_fire_ms: Some(epoch_ms(20779, 22, 31, 0)),
                ..CronRow::default()
            },
        );
        let u = cron_uc_clock(wiki, sessions.clone(), 1, clock.clone(), state.clone());
        u.tick().await.unwrap(); // CUP полон — эпизод взведён с держателем
        assert_eq!(state.row("тест").fails, 0);
        sessions.busy.store(0, std::sync::atomic::Ordering::SeqCst);
        clock.set(epoch_ms(20781, 22, 31, 0));
        let fired = u.tick().await.unwrap();
        assert_eq!(fired.len(), 1, "свежая минута файрит на свободном капе");
        let row = state.row("тест");
        let reason = row.last_miss_reason.as_deref().unwrap_or_default();
        assert!(
            reason.contains("CUP полон"),
            "держатель из взвода: {reason}"
        );
    }

    #[tokio::test]
    async fn expired_window_after_deferral_is_recorded_as_fail() {
        // #2828: отложенный файр, чьё окно истекло без новой плановой
        // минуты (Once: день прошёл при полном CUP) — потеря видна
        // отказом, а не тихим сбросом метки отложения.
        let wiki = Arc::new(MemWiki(Mutex::new(std::collections::HashMap::from([(
            "cron/тест/README".into(),
            "---\ntitle: Тест\nschedule: 06:00 15.11\nproject: uwuwu\n---\nТело".into(),
        )]))));
        let sessions = Arc::new(MemSessions {
            busy: 1.into(),
            spawned: Mutex::default(),
            fail_create: false.into(),
        });
        // 06:05 JST 15.11 = 21:05 UTC 14.11 (день 20771).
        let clock = SettableClock::at(epoch_ms(20771, 21, 5, 0));
        let state = MemCronState::new();
        let u = cron_uc_clock(wiki, sessions, 1, clock.clone(), state.clone());
        let fired = u.tick().await.unwrap();
        assert!(fired.is_empty(), "CUP полон — Once отложен");
        assert_eq!(state.row("тест").fails, 0);
        assert!(state.row("тест").deferred_since_ms.is_some());
        // Следующий день: окно Once истекло.
        clock.set(epoch_ms(20772, 21, 5, 0));
        let fired = u.tick().await.unwrap();
        assert!(fired.is_empty());
        let row = state.row("тест");
        assert_eq!(row.fails, 1, "истёкшее окно — отказ");
        let reason = row.last_miss_reason.as_deref().unwrap_or_default();
        assert!(reason.contains("окно позднего запуска истекло"), "{reason}");
        assert!(row.deferred_since_ms.is_none(), "эпизод закрыт");
    }

    #[tokio::test]
    async fn cron_multi_fire_no_oversell_within_tick() {
        // Оверселл внутри прохода (#1244-класс, ревью #1231): два due-мастера
        // при cup=1 — первый файр занимает слот, второй откладывается;
        // без инкремента busy между файрами оба улетают (cap+1 ход).
        let mut docs = std::collections::HashMap::new();
        for (name, title) in [("тест-1", "Тест 1"), ("тест-2", "Тест 2")] {
            let slug = format!("cron/{name}/README");
            docs.insert(
                slug,
                format!("---\ntitle: {title}\nschedule: 5m\nproject: uwuwu\n---\nТело"),
            );
        }
        let wiki = Arc::new(MemWiki(Mutex::new(docs)));
        let sessions = Arc::new(MemSessions {
            busy: 0.into(),
            spawned: Mutex::default(),
            fail_create: false.into(),
        });
        let clock = SettableClock::at(epoch_ms(20780, 1, 0, 0));
        let state = MemCronState::new();
        let u = cron_uc_clock(wiki, sessions.clone(), 1, clock.clone(), state);
        u.tick().await.unwrap(); // первая встреча — якорь обоих (#1517)
        clock.set(epoch_ms(20780, 1, 5, 0)); // +5 минут — оба due
        let fired = u.tick().await.unwrap();
        assert_eq!(fired.len(), 1, "второй файр отложен занятым первым слотом");
        assert_eq!(sessions.spawned.lock().unwrap().len(), 1);
    }
    #[tokio::test]
    async fn spawn_failure_isolates_single_cron() {
        // Ревью #1214: сбой спавна одного мастера не обрывает тик —
        // остальные мастера файрятся при свободных слотах. last_fire у
        // несостоявшегося рана стоит (state до спавна), run-трек сброшен,
        // отказ посчитан; Outcome в тик не попадает (#1480).
        let mut docs = std::collections::HashMap::new();
        for (name, title) in [("тест-1", "Тест 1"), ("тест-2", "Тест 2")] {
            let slug = format!("cron/{name}/README");
            docs.insert(
                slug,
                format!("---\ntitle: {title}\nschedule: 5m\nproject: uwuwu\n---\nТело"),
            );
        }
        let wiki = Arc::new(MemWiki(Mutex::new(docs)));
        let sessions = Arc::new(MemSessions {
            busy: 0.into(),
            spawned: Mutex::default(),
            fail_create: true.into(),
        });
        let clock = SettableClock::at(epoch_ms(20780, 1, 0, 0));
        let state = MemCronState::new();
        let u = cron_uc_clock(wiki, sessions, 7, clock.clone(), state.clone());
        u.tick().await.unwrap(); // первая встреча — якорь обоих (#1517)
        clock.set(epoch_ms(20780, 1, 5, 0)); // +5 минут — оба due
        let fired = u.tick().await.unwrap();
        assert!(fired.is_empty(), "спавны не удались — outcome нет");
        for name in ["тест-1", "тест-2"] {
            let row = state.row(name);
            assert!(row.last_fire_ms.is_some(), "{name}: файр записан до спавна");
            assert!(row.run.is_none(), "{name}: run-трек сброшен");
            assert_eq!(row.fails, 1, "{name}: отказ посчитан");
        }
    }

    #[tokio::test]
    async fn masters_inventory_filter_and_journal_exclusion() {
        // Инвентарь /cron: не-README пути (легаси-журналы замороженных
        // кронов, ассеты) — не мастера; project — опциональный фильтр
        // (cron_list без проекта — все кроны).
        let mut docs = std::collections::HashMap::new();
        for (name, project) in [("крон-а", "uwuwu"), ("крон-б", "demo-project")] {
            docs.insert(
                format!("cron/{name}/README"),
                format!("---\ntitle: {name}\nschedule: 1h\nproject: {project}\n---\nТело"),
            );
        }
        docs.insert("cron/крон-а/Журнал".into(), "- замороженная история".into());
        docs.insert("cron/крон-а/скрин.png.txt".into(), "не-мастер".into());
        // Мастер — только README внутри подпапки (#1214, план): loose-файл
        // на верхнем уровне cron/ и вложенный сегмент — вне инвентаря.
        docs.insert("cron/заметка.md".into(), "не подпапка".into());
        docs.insert(
            "cron/а/б/README".into(),
            "---\nschedule: 1h\nproject: uwuwu\n---".into(),
        );
        let wiki = Arc::new(MemWiki(Mutex::new(docs)));
        let sessions = Arc::new(MemSessions {
            busy: 0.into(),
            spawned: Mutex::default(),
            fail_create: false.into(),
        });
        let (u, _state) = cron_uc(wiki, sessions, 1);
        let all = u.masters(None).await.unwrap();
        assert_eq!(
            all.len(),
            2,
            "журнал, не-README и вложенные пути — вне инвентаря"
        );
        let uwuwu_only = u.masters(Some("uwuwu")).await.unwrap();
        assert_eq!(uwuwu_only.len(), 1);
        assert_eq!(uwuwu_only[0].project, "uwuwu");
    }

    /// Транспортный отказ create/prompt (#1980, NFT-2): контрольное чтение
    /// списка сессий и ленты решает, продолжать ли файр в найденной сессии.
    struct TransportSessions {
        existing: Mutex<Vec<crate::ports::SessionInfo>>,
        transcript: Mutex<String>,
        fail_create: AtomicBool,
        fail_prompt: AtomicBool,
        /// Сессия создана, ответ потерян: точное совпадение заголовка
        /// текущего файра должно найти её контрольным чтением.
        created_but_lost: AtomicBool,
        /// `updated_ms` создаваемых сессий: часы теста в момент файра,
        /// тест прошлого файра ставит старое значение.
        session_updated_ms: Mutex<u64>,
        /// Фактическая доставка: (сессия, промпт).
        prompts: Mutex<Vec<(String, String)>>,
    }
    #[async_trait::async_trait]
    impl crate::ports::AgentSessionGateway for TransportSessions {
        async fn create_session(&self, spec: &crate::ports::SessionSpec) -> UsecaseResult<String> {
            let fail = self.fail_create.load(Ordering::SeqCst);
            let id = "ses_transport".to_string();
            let title: String = spec.title.chars().take(64).collect();
            if fail {
                // Ответ потерян после применения: сессия есть, id нет.
                if self.created_but_lost.load(Ordering::SeqCst) {
                    self.existing
                        .lock()
                        .unwrap()
                        .push(crate::ports::SessionInfo {
                            id: id.clone(),
                            parent_id: None,
                            title,
                            agent: String::new(),
                            directory: String::new(),
                            updated_ms: *self.session_updated_ms.lock().unwrap(),
                            outcome: String::new(),
                            total_tokens: 0,
                            busy: true,
                        });
                }
                return Err(crate::error::UsecaseError::ExecutorTransport(
                    if self.created_but_lost.load(Ordering::SeqCst) {
                        "create_session: response lost"
                    } else {
                        "create_session: transport error"
                    }
                    .into(),
                ));
            }
            self.existing
                .lock()
                .unwrap()
                .push(crate::ports::SessionInfo {
                    id: id.clone(),
                    parent_id: None,
                    title,
                    agent: String::new(),
                    directory: String::new(),
                    updated_ms: *self.session_updated_ms.lock().unwrap(),
                    outcome: String::new(),
                    total_tokens: 0,
                    busy: true,
                });
            Ok(id)
        }
        async fn prompt(&self, s: &str, text: &str) -> UsecaseResult<()> {
            self.prompts
                .lock()
                .unwrap()
                .push((s.to_string(), text.to_string()));
            if self.fail_prompt.load(Ordering::SeqCst) {
                Err(crate::error::UsecaseError::ExecutorTransport(
                    "prompt s: transport error".into(),
                ))
            } else {
                Ok(())
            }
        }
        async fn run_command(&self, _s: &str, _n: &str, _a: &str, _b: u64) -> UsecaseResult<()> {
            Ok(())
        }
        async fn liveness(&self, _s: &str) -> crate::ports::Liveness {
            crate::ports::Liveness::Alive
        }
        async fn delete_session(&self, _s: &str) -> UsecaseResult<()> {
            Ok(())
        }
        async fn last_activity_ms(&self, _s: &str) -> UsecaseResult<Option<u64>> {
            Ok(None)
        }
        async fn last_assistant_reply(
            &self,
            _s: &str,
        ) -> UsecaseResult<Option<crate::ports::AssistantReply>> {
            Ok(None)
        }
        async fn list_sessions(&self) -> UsecaseResult<Vec<crate::ports::SessionInfo>> {
            Ok(self.existing.lock().unwrap().clone())
        }
        async fn export_session(&self, _s: &str) -> UsecaseResult<String> {
            Ok(self.transcript.lock().unwrap().clone())
        }
    }

    fn transport_uc(
        sessions: Arc<TransportSessions>,
        clock: Arc<SettableClock>,
        state: Arc<MemCronState>,
    ) -> CronUseCase {
        CronUseCase::new(
            master_wiki(),
            Arc::new(SessionRouter::uniform(sessions)),
            clock,
            Arc::new(crate::spawn_models::models_fixture()),
            std::collections::HashMap::from([("uwuwu".to_string(), "/tmp/checkout".to_string())]),
            7,
            state,
        )
    }

    fn transport_uc_with_wiki(
        wiki: Arc<MemWiki>,
        sessions: Arc<TransportSessions>,
        clock: Arc<SettableClock>,
        state: Arc<MemCronState>,
    ) -> CronUseCase {
        CronUseCase::new(
            wiki,
            Arc::new(SessionRouter::uniform(sessions)),
            clock,
            Arc::new(crate::spawn_models::models_fixture()),
            std::collections::HashMap::from([("uwuwu".to_string(), "/tmp/checkout".to_string())]),
            7,
            state,
        )
    }

    fn transport_sessions(fail_create: bool, fail_prompt: bool) -> Arc<TransportSessions> {
        Arc::new(TransportSessions {
            existing: Mutex::new(Vec::new()),
            transcript: Mutex::new(String::new()),
            fail_create: fail_create.into(),
            fail_prompt: fail_prompt.into(),
            created_but_lost: false.into(),
            session_updated_ms: Mutex::new(epoch_ms(20780, 1, 5, 0)),
            prompts: Mutex::new(Vec::new()),
        })
    }

    #[tokio::test]
    async fn create_transport_failure_without_session_rearms_and_refires_next_tick() {
        let sessions = transport_sessions(true, false);
        let clock = SettableClock::at(epoch_ms(20780, 1, 0, 0));
        let state = MemCronState::new();
        let u = transport_uc(sessions.clone(), clock.clone(), state.clone());
        u.tick().await.unwrap();
        let before = state.row("тест").last_fire_ms;
        clock.set(epoch_ms(20780, 1, 5, 0));
        assert!(u.tick().await.unwrap().is_empty());
        assert_eq!(state.row("тест").last_fire_ms, before, "слот возвращён");
        sessions.fail_create.store(false, Ordering::SeqCst);
        clock.set(epoch_ms(20780, 1, 10, 0));
        assert_eq!(u.tick().await.unwrap().len(), 1, "следующий тик файрит ран");
    }

    #[tokio::test]
    async fn create_transport_failure_adopts_found_session_and_delivers_prompt() {
        let sessions = transport_sessions(false, false);
        let clock = SettableClock::at(epoch_ms(20780, 1, 0, 0));
        let state = MemCronState::new();
        let u = transport_uc(sessions.clone(), clock.clone(), state.clone());
        u.tick().await.unwrap(); // якорь первой встречи
        sessions.fail_create.store(true, Ordering::SeqCst);
        sessions.created_but_lost.store(true, Ordering::SeqCst);
        clock.set(epoch_ms(20780, 1, 5, 0));
        let fired = u.tick().await.unwrap();
        assert_eq!(fired.len(), 1, "сессия текущего файра найдена и принята");
        assert_eq!(fired[0].session, "ses_transport");
        assert_eq!(sessions.existing.lock().unwrap().len(), 1, "сироты нет");
        let delivered = sessions.prompts.lock().unwrap();
        assert_eq!(delivered.len(), 1, "промпт доставлен ровно один раз");
        assert_eq!(delivered[0].0, "ses_transport");
        assert!(
            delivered[0]
                .1
                .contains(&run_marker("cron/тест/README", None)),
            "в промпте маркер текущего файра"
        );
    }

    #[tokio::test]
    async fn long_master_title_is_matched_by_the_same_64_char_truncation() {
        let title = "QA: еженедельный аудит кода ai-toolbox на всех проектах";
        let docs = std::collections::HashMap::from([(
            "cron/тест/README".to_string(),
            format!("---\ntitle: {title}\nschedule: 5m\nproject: uwuwu\n---\nТело"),
        )]);
        let wiki = Arc::new(MemWiki(Mutex::new(docs)));
        let sessions = transport_sessions(false, false);
        let clock = SettableClock::at(epoch_ms(20780, 1, 0, 0));
        let state = MemCronState::new();
        let u = transport_uc_with_wiki(wiki, sessions.clone(), clock.clone(), state);
        u.tick().await.unwrap();
        sessions.fail_create.store(true, Ordering::SeqCst);
        sessions.created_but_lost.store(true, Ordering::SeqCst);
        clock.set(epoch_ms(20780, 1, 5, 0));
        assert_eq!(
            u.tick().await.unwrap().len(),
            1,
            "заголовок длиннее 64 символов находится по усечённой форме"
        );
    }

    #[tokio::test]
    async fn freshness_window_uses_milliseconds_and_rejects_stale_session() {
        let sessions = transport_sessions(false, false);
        let now = epoch_ms(20780, 1, 5, 0);
        let state = MemCronState::new();
        let u = transport_uc(sessions.clone(), SettableClock::at(now), state.clone());
        let title = "⏰ Тест · stamp";
        sessions
            .existing
            .lock()
            .unwrap()
            .push(crate::ports::SessionInfo {
                id: "ses_fresh".into(),
                parent_id: None,
                title: title.into(),
                agent: String::new(),
                directory: String::new(),
                updated_ms: now - 59_000,
                outcome: String::new(),
                total_tokens: 0,
                busy: true,
            });

        assert_eq!(
            u.created_session("uwuwu", "cron/тест/README", title, now - 60_000)
                .await,
            Some(Some("ses_fresh".into())),
            "59 с — свежая (миллисекунды, не секунды)"
        );
        sessions.existing.lock().unwrap()[0].updated_ms = now - 61_000;
        assert_eq!(
            u.created_session("uwuwu", "cron/тест/README", title, now - 60_000)
                .await,
            Some(None),
            "61 с — прошлая сессия, слот возвращается"
        );
    }

    #[tokio::test]
    async fn previous_run_session_is_not_adopted_for_short_title() {
        let sessions = transport_sessions(false, false);
        let clock = SettableClock::at(epoch_ms(20780, 1, 0, 0));
        let state = MemCronState::new();
        let u = transport_uc(sessions.clone(), clock.clone(), state.clone());
        u.tick().await.unwrap();
        clock.set(epoch_ms(20780, 1, 5, 0));
        u.tick().await.unwrap(); // сессия прошлого файра
        let before = state.row("тест").last_fire_ms;
        sessions.fail_create.store(true, Ordering::SeqCst);
        clock.set(epoch_ms(20780, 1, 10, 0));
        assert!(u.tick().await.unwrap().is_empty());
        assert_eq!(
            state.row("тест").last_fire_ms,
            before,
            "прошлый файр не принимается"
        );
    }

    #[tokio::test]
    async fn long_title_previous_session_is_not_adopted_when_stale() {
        let title = "QA: еженедельный аудит кода ai-toolbox на всех проектах";
        let docs = std::collections::HashMap::from([(
            "cron/тест/README".to_string(),
            format!("---\ntitle: {title}\nschedule: 5m\nproject: uwuwu\n---\nТело"),
        )]);
        let wiki = Arc::new(MemWiki(Mutex::new(docs)));
        let sessions = transport_sessions(false, false);
        let clock = SettableClock::at(epoch_ms(20780, 1, 0, 0));
        let state = MemCronState::new();
        let u = transport_uc_with_wiki(wiki, sessions.clone(), clock.clone(), state.clone());
        u.tick().await.unwrap();
        clock.set(epoch_ms(20780, 1, 5, 0));
        u.tick().await.unwrap(); // сессия прошлого файра
        let before = state.row("тест").last_fire_ms;
        for session in sessions.existing.lock().unwrap().iter_mut() {
            session.updated_ms = epoch_ms(20780, 1, 5, 0);
        }
        sessions.fail_create.store(true, Ordering::SeqCst);
        clock.set(epoch_ms(20780, 1, 10, 0));
        assert!(u.tick().await.unwrap().is_empty());
        assert_eq!(state.row("тест").last_fire_ms, before, "слот возвращён");
        assert!(
            sessions.prompts.lock().unwrap().len() <= 2,
            "промпт не ушёл в сессию прошлого файра"
        );
    }

    #[tokio::test]
    async fn prompt_transport_failure_with_marker_keeps_slot_consumed() {
        let sessions = transport_sessions(false, true);
        let clock = SettableClock::at(epoch_ms(20780, 1, 0, 0));
        let state = MemCronState::new();
        let u = transport_uc(sessions.clone(), clock.clone(), state.clone());
        u.tick().await.unwrap();
        let prev = state.row("тест").last_fire_ms;
        *sessions.transcript.lock().unwrap() = run_marker("cron/тест/README", prev)
            + "\n"
            + &run_prompt(
                "uwuwu",
                &parse_master(
                    "cron/тест/README",
                    "---\ntitle: Тест\nschedule: 5m\nproject: uwuwu\n---\nТело",
                )
                .unwrap(),
                prev,
            );
        clock.set(epoch_ms(20780, 1, 5, 0));
        assert!(u.tick().await.unwrap().is_empty());
        assert!(
            state.row("тест").last_fire_ms > prev,
            "маркер в ленте — промпт применён, повтор не делается"
        );
    }

    #[tokio::test]
    async fn prompt_transport_failure_without_marker_rearms_and_refires() {
        let sessions = transport_sessions(false, true);
        let clock = SettableClock::at(epoch_ms(20780, 1, 0, 0));
        let state = MemCronState::new();
        let u = transport_uc(sessions.clone(), clock.clone(), state.clone());
        u.tick().await.unwrap();
        let prev = state.row("тест").last_fire_ms;
        clock.set(epoch_ms(20780, 1, 5, 0));
        assert!(u.tick().await.unwrap().is_empty());
        assert_eq!(
            state.row("тест").last_fire_ms,
            prev,
            "маркера нет — слот возвращён"
        );
        sessions.fail_prompt.store(false, Ordering::SeqCst);
        clock.set(epoch_ms(20780, 1, 10, 0));
        assert_eq!(u.tick().await.unwrap().len(), 1, "ран файрится заново");
    }

    /// #3254: create мастера — roundtrip тем же парсером, что читает демон;
    /// мастер виден в инвентаре `masters`.
    #[tokio::test]
    async fn cron_write_create_roundtrips_and_lists() {
        let wiki = Arc::new(MemWiki(Mutex::default()));
        let sessions = Arc::new(MemSessions {
            busy: 0.into(),
            spawned: Mutex::default(),
            fail_create: false.into(),
        });
        let (u, _state) = cron_uc(wiki.clone(), sessions, 7);
        let slug = u
            .create_master(
                "ночной",
                &crate::CronMasterWrite {
                    title: Some("Ночной".into()),
                    schedule: "0 2 * * *".into(),
                    project: "uwuwu".into(),
                    agent: None,
                    body: Some("Тело рана".into()),
                },
            )
            .await
            .unwrap();
        assert_eq!(slug, "cron/ночной/README");
        let m = u.master_by_name("ночной").await.unwrap().expect("мастер");
        assert_eq!(m.title, "Ночной");
        assert_eq!(m.project, "uwuwu");
        assert_eq!(m.body.trim(), "Тело рана");
        let names: Vec<String> = u
            .masters(Some("uwuwu"))
            .await
            .unwrap()
            .iter()
            .map(|m| crate::crons::cron_name(&m.slug).to_string())
            .collect();
        assert_eq!(names, vec!["ночной".to_string()]);
    }

    /// #3254: дубликат и невалидное расписание — отказ до записи, носитель чист.
    #[tokio::test]
    async fn cron_write_create_refusals_leave_carrier_untouched() {
        let wiki = master_wiki();
        let sessions = Arc::new(MemSessions {
            busy: 0.into(),
            spawned: Mutex::default(),
            fail_create: false.into(),
        });
        let (u, _state) = cron_uc(wiki.clone(), sessions, 7);
        let w = crate::CronMasterWrite {
            title: None,
            schedule: "5m".into(),
            project: "uwuwu".into(),
            agent: None,
            body: None,
        };
        let err = u.create_master("тест", &w).await.unwrap_err();
        assert!(err.to_string().contains("уже существует"), "{err}");
        let bad = crate::CronMasterWrite {
            schedule: "не расписание".into(),
            ..w.clone()
        };
        let err = u.create_master("новый-крон", &bad).await.unwrap_err();
        assert!(err.to_string().contains("невалидное расписание"), "{err}");
        assert!(
            wiki.0
                .lock()
                .unwrap()
                .get("cron/новый-крон/README")
                .is_none(),
            "отказ до записи: мастера на носителе нет"
        );
    }

    /// #3254: edit-патч меняет только заданное; delete сносит мастера,
    /// повторные delete/edit несуществующего — громкий отказ.
    #[tokio::test]
    async fn cron_write_edit_patch_and_delete() {
        let wiki = master_wiki();
        let sessions = Arc::new(MemSessions {
            busy: 0.into(),
            spawned: Mutex::default(),
            fail_create: false.into(),
        });
        let (u, _state) = cron_uc(wiki.clone(), sessions, 7);
        u.edit_master(
            "тест",
            &crate::CronMasterPatch {
                schedule: Some("10m".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let m = u.master_by_name("тест").await.unwrap().expect("мастер");
        assert_eq!(
            m.schedule,
            crate::crons::parse_schedule_text("10m").unwrap()
        );
        assert_eq!(m.title, "Тест", "тайтл сохранён патчем без поля");
        assert_eq!(m.body.trim(), "Тело", "тело сохранено патчем без поля");
        assert_eq!(m.agent, AgentSlot::Default, "агент без fm-строки прежний");

        let err = u
            .edit_master("нет-такого", &crate::CronMasterPatch::default())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("не найден"), "{err}");

        u.delete_master("тест").await.unwrap();
        assert!(wiki.0.lock().unwrap().get("cron/тест/README").is_none());
        let err = u.delete_master("тест").await.unwrap_err();
        assert!(err.to_string().contains("не найден"), "{err}");
    }
}
