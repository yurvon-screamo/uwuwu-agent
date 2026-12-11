use super::*;

/// Контрольное чтение носителя после успешной мутации (честная квитанция
/// #1331, ADR-093): мутация отвечает успехом только как факт доставки.
/// В аномальных окнах носителя (18.44–18.52Z 18.11) эхо-PATCH проходило
/// при неприменившейся записи — контрольное чтение ловит то, что эхо
/// пропускает; сильнее на Issues API ничего нет (If-Match не поддерживается).
pub(crate) enum Delivery<T> {
    /// Носитель прочитан и содержит ожидаемое — факт доставки.
    Verified(T),
    /// Носитель читается, но ожидаемого нет ни в одной из попыток —
    /// фантом либо экстремальный лаг; квитанция громко отказывает
    /// (агенту: не ретраить слепо — сверить task_get).
    Stale,
    /// Носитель не прочитан ни разу (сеть, GraphQL-бэкофф) — верификация
    /// невозможна; квитанция строится от отправленного + warning
    /// (канон ADR-093: применённую мутацию не ретраят).
    Blind,
}

/// До `[api] verify_attempts` попыток чтения носителя с паузой
/// `[api] verify_pause_ms` между ними (прецедент verify_status): пауза
/// смягчает ложные Stale-отказы на секундном лаге видимости носителя —
/// минутные аномальные окна инцидента #1331 не покрываются ни паузой,
/// ни ретраями, но и не осложняются ими. Последняя попытка решает исход:
/// Ok-мимо — Stale, Err — Blind.
pub(crate) async fn verify_carrier<T, Fut, F, M>(
    clock: &dyn Clock,
    mut read: F,
    matches: M,
) -> Delivery<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, UsecaseError>>,
    M: Fn(&T) -> bool,
{
    let mut stale = false;
    let attempts = crate::runtime_values::verify_attempts();
    let pause_ms = crate::runtime_values::verify_pause_ms();
    for attempt in 0..attempts {
        if attempt > 0 {
            clock.sleep_ms(pause_ms);
        }
        match read().await {
            Ok(v) if matches(&v) => return Delivery::Verified(v),
            Ok(_) => stale = true,
            Err(_) => stale = false,
        }
    }
    if stale {
        Delivery::Stale
    } else {
        Delivery::Blind
    }
}

impl TaskWriteUseCase {
    /// Контрольное чтение носителя после успешного edit (#1331): одно
    /// read_issue сверяет все записанные значения (тайтл/ветка/PR/приоритет/
    /// automerge/fact_track). Stale — громкая ошибка с перечнем несошедших; Blind —
    /// warning (канон ADR-093: применённую мутацию не ретраят).
    pub(super) async fn verify_edit_delivery(
        &self,
        board: &str,
        number: u64,
        want: EditExpectations,
    ) -> UsecaseResult<()> {
        if want.is_empty() {
            return Ok(());
        }
        let repo = self.board.clone();
        let bd = board.to_string();
        let matches_want = want.clone();
        let matches = move |v: &crate::ports::IssueView| matches_want.mismatches(v).is_empty();
        match verify_carrier(
            self.clock.as_ref(),
            move || {
                let repo = repo.clone();
                let bd = bd.clone();
                async move { repo.read_issue(&bd, number).await }
            },
            matches,
        )
        .await
        {
            Delivery::Verified(_) => Ok(()),
            Delivery::Stale => {
                // перечень несошедших — контрольное перечитывание носителя:
                // редкая ветка, точный текст громкой ошибки стоит чтения
                let detail = match self.board.read_issue(board, number).await {
                    Ok(view) => {
                        let m = want.mismatches(&view);
                        if m.is_empty() {
                            String::new()
                        } else {
                            format!("mismatched: {} — ", m.join(", "))
                        }
                    }
                    Err(_) => String::new(),
                };
                tracing::error!(
                    event = "write.delivery_mismatch",
                    kind = "edit",
                    number,
                    "Запись edit не подтвердилась контрольным чтением носителя"
                );
                Err(UsecaseError::Board(format!(
                    "edit #{number}: the write was not confirmed by reading the carrier ({detail}\
                     title/branch/PR/priority/automerge/depth) — do not retry blindly, verify via task_get"
                )))
            }
            Delivery::Blind => {
                tracing::warn!(
                    event = "write.delivery_unverified",
                    kind = "edit",
                    number,
                    "Контрольное чтение носителя не удалось — значения не верифицированы"
                );
                Ok(())
            }
        }
    }
}
