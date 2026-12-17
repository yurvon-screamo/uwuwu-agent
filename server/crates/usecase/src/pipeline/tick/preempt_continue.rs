//! Continuation пик-жертвы на фолбэк-модели (#2742): switch +
//! continuation-промпт в ту же сессию после abort хода.
//! Вынесено из preempt.rs под лимит размера.

use super::state::PeakAbortCandidate;
use super::*;

impl TickUseCase {
    /// Продолжение пик-жертвы на фолбэк-модели (#2742): switch +
    /// continuation-промпт в ту же сессию. Успех возвращает слот CUP
    /// (ход снова в полёте) и сбрасывает streak; ошибка — громкий
    /// warn, следующий wakeup актуализирует сессию штатно.
    pub(crate) async fn continue_peak_fallback(
        &self,
        victim: &PeakAbortCandidate,
        fb: &uwuwu_domain::SpawnModel,
        active_now: &mut usize,
    ) {
        let gateway = self.sessions.project(&victim.project);
        let prompt = format!(
            "Пик-окно провайдера основной модели: ход прерван, модель \
             переключена на резервную. Продолжи задачу #{} с места \
             остановки по контексту выше; если последнее действие уже \
             выполнено — проверь его результат и продолжай со \
             следующего шага.",
            victim.number
        );
        let outcome = async {
            gateway.switch_model(&victim.session, fb.clone()).await?;
            gateway.prompt(&victim.session, &prompt).await
        }
        .await;
        match outcome {
            Ok(()) => {
                *active_now += 1;
                // #2745: одноразовость на окно — отбор жертв эту сессию
                // больше не тронет, ход на фолбэке идёт до конца.
                self.peak_continued_sessions
                    .lock()
                    .expect("peak continued sessions")
                    .insert(victim.session.clone());
                self.clear_rate_limit_streak(&victim.board, victim.number, victim.slot);
                self.state.clear_lost_session(&victim.board, victim.number);
                tracing::info!(
                    event = "peak.fallback_continued",
                    number = victim.number,
                    slot = naming::slot_key(victim.slot),
                    session = %victim.session,
                    fallback = %format!("{}/{}", fb.model.provider(), fb.model.id()),
                    "Пик: сессия продолжена на фолбэк-модели в том же контексте"
                );
            }
            Err(e) => {
                if e.is_rate_limited() {
                    self.note_rate_limit(&victim.board, victim.number, victim.slot);
                }
                tracing::warn!(
                    event = "peak.fallback_failed",
                    number = victim.number,
                    slot = naming::slot_key(victim.slot),
                    session = %victim.session,
                    fallback = %format!("{}/{}", fb.model.provider(), fb.model.id()),
                    error = %e,
                    "Пик: перевод сессии на фолбэк не доведён — следующий wakeup актуализирует её"
                );
            }
        }
    }
}
