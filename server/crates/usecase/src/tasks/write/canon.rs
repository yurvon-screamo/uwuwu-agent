use super::guards::{canon_verdict, owner_word_fresh_trigger, warn_guard_stale_cache};
use super::*;

/// Вход отказа канона (#1933, #2163): свежий носитель, кеш-вид, целевой
/// статус и глубина строки. Value-объект вместо шести параметров — qlty-порог.
pub(super) struct CanonReject<'a> {
    pub(super) number: u64,
    pub(super) fresh: Status,
    pub(super) cached: Option<Status>,
    pub(super) to: Status,
    pub(super) owner_answer: Option<&'a str>,
    /// Глубина строки: укороченная закрывает тест-контур, отказ называет
    /// рецепт ребра.
    pub(super) depth: Depth,
    /// Стадия-источник ухода в Needs attention (#2373): отказ называет её.
    pub(super) prev: Option<Status>,
}

impl TaskWriteUseCase {
    /// Гард канона перехода edit(): попытка по кеш-виду (wt-щит #1346,
    /// fast path — fresh-рид не тратится на легальные переходы вне
    /// owner-word триггера); грядущий отказ сверяется со свежим носителем
    /// (#1615), а переданный ответ или owner-word-способная цель — всегда
    /// судятся по свежему носителю (#2325 вариант А): легальный по кешу
    /// переход может прятать носитель Needs attention/Draft, чьё ребро без
    /// ответа запрещено. Кеш-вид за пределами wt-окна мог отстать от
    /// носителя — REST items-индекс
    /// пере-фетчится внутри wt-окна и при read-лаге листа минутного
    /// масштаба несёт до-записный статус ещё минуты (инстанс #1612:
    /// честный носитель «Review Analys», кеш показывал «Analys»,
    /// легальное ребро Review Analys → Todo трижды умерло отказом
    /// «вне канона», вердикт ревьювера висел в воздухе). Отказ
    /// конвейерной стадии дорог (ложная эскалация живой строки).
    /// Квотная дисциплина ADR-113/#1437: точечный GraphQL-рид только
    /// на редких ветках — отказная, идемпотентная, нечитаемый кеш-вид,
    /// owner-word триггер #2325 (один рид на вызов, без повторов).
    /// Стадия-источник ухода в Needs attention (#2373): читается только на
    /// NA-выходах (редкий путь), с носителя через поля задачи.
    async fn prev_status_of(&self, board: &str, number: u64, current: Status) -> Option<Status> {
        if current != Status::NeedsAttention {
            return None;
        }
        self.board
            .read_issue(board, number)
            .await
            .ok()
            .and_then(|view| view.task.prev_status())
    }

    pub(super) async fn guard_canon(
        &self,
        board: &str,
        number: u64,
        status: Status,
        owner_answer: Option<&str>,
        patch: &TaskPatch,
    ) -> UsecaseResult<(Status, bool)> {
        let verdict = patch.verdict;
        // bool — ответ владельца реально понадобился для ребра; квитанция
        // обязана отличать его от ключа, переданного по привычке (#1619).
        // Эффективный класс (#1989): патч, иначе носитель — как в
        // ensure_analys_exit_complete. Иначе составная правка «флаг +
        // статус» судилась бы по старому флагу и проводила строку в
        // тест-контур, который новый флаг запрещает.
        match self.guard_current(board, number, status).await? {
            // Свежий носитель уже оплачен (рид #1437/нечитаемый кеш-вид):
            // повторной fresh-сверки нет — канон-проверка по нему
            GuardView::Fresh(current) => {
                let (carrier_direct, carrier_depth, carrier_fields) =
                    self.carrier_classes(number, current, status).await;
                let direct = patch.direct.unwrap_or(carrier_direct);
                let depth = patch.depth.unwrap_or(carrier_depth);
                let prev = self.prev_status_of(board, number, current).await;
                if let Some(used) =
                    canon_verdict(current, status, direct, depth, owner_answer, prev)
                {
                    if let Some(err) =
                        Self::short_review_verdict_refusal(current, status, depth, verdict)
                    {
                        return Err(err);
                    }
                    self.review_entry_guard(number, current, status, patch, carrier_fields)
                        .await?;
                    return Ok((current, used));
                }
                // отказ: кеш-вида как источника здесь нет (рид был свежим
                // или кеш нечитаем) — расхождению докладывать нечего
                Err(Self::reject_canon(CanonReject {
                    number,
                    fresh: current,
                    cached: None,
                    to: status,
                    owner_answer,
                    depth,
                    prev,
                }))
            }
            GuardView::Cached(cached) => {
                // #2325 вариант А: ответ передан или цель owner-word-способна
                // (возврат из Needs attention в стадию-источник, подъём драфта
                // в Todo) — кеш-вердикт недостоверен: легальный по кешу
                // переход может прятать носитель Needs attention/Draft, чьё
                // ребро без ответа запрещено, а вердикт с ответом ошибочно
                // метится ignored. Такие переходы судятся по свежему носителю
                // блоком ниже; быстрый путь без свежего рида сохраняется для
                // прочих целей без ответа и для отказной сверки по кешу.
                if !owner_word_fresh_trigger(status, owner_answer) {
                    let (carrier_direct, carrier_depth, carrier_fields) =
                        self.carrier_classes(number, cached, status).await;
                    let direct = patch.direct.unwrap_or(carrier_direct);
                    let depth = patch.depth.unwrap_or(carrier_depth);
                    if let Some(used) =
                        canon_verdict(cached, status, direct, depth, owner_answer, None)
                    {
                        if let Some(err) =
                            Self::short_review_verdict_refusal(cached, status, depth, verdict)
                        {
                            return Err(err);
                        }
                        self.review_entry_guard(number, cached, status, patch, carrier_fields)
                            .await?;
                        return Ok((cached, used));
                    }
                }
                let fresh = verifiable_current(
                    board,
                    number,
                    self.board.fresh_row_status(board, number).await?,
                )?;
                let (carrier_direct, carrier_depth, carrier_fields) =
                    self.carrier_classes(number, fresh, status).await;
                let direct = patch.direct.unwrap_or(carrier_direct);
                let depth = patch.depth.unwrap_or(carrier_depth);
                let prev = self.prev_status_of(board, number, fresh).await;
                let canon_used = canon_verdict(fresh, status, direct, depth, owner_answer, prev);
                let answer_used = canon_used == Some(true);
                if canon_used.is_none() {
                    return Err(Self::reject_canon(CanonReject {
                        number,
                        fresh,
                        cached: Some(cached),
                        to: status,
                        owner_answer,
                        depth,
                        prev,
                    }));
                }
                if let Some(err) = Self::short_review_verdict_refusal(fresh, status, depth, verdict)
                {
                    return Err(err);
                }
                self.review_entry_guard(number, fresh, status, patch, carrier_fields)
                    .await?;
                warn_guard_stale_cache(number, cached, fresh);
                Ok((fresh, answer_used))
            }
        }
    }

    /// Вердиктный гейт короткой глубины (#2279, профилактика #1998):
    /// ребро ReviewResult → Review доменом открыто для lite/fast, но
    /// Review на этом ребре ставит ревьюер результатом раунда — без
    /// `verdict: approve` в том же вызове переход отказывается здесь,
    /// на пути записи; доменный `can_transition_with` не трогается.
    /// Полная глубина гейтом не затронута (ребро доменом закрыто).
    /// Остаток принят владельцем: гейт актора не различает, подделанный
    /// approve сессия разработчика передать может — закрывается
    /// видимая форма обхода, не подделка.
    fn short_review_verdict_refusal(
        current: Status,
        to: Status,
        depth: Depth,
        verdict: Option<ReviewVerdict>,
    ) -> Option<UsecaseError> {
        if depth.is_short()
            && current == Status::ReviewResult
            && to == Status::UserReview
            && verdict != Some(ReviewVerdict::Approve)
        {
            Some(UsecaseError::Board(format!(
                "transition {:?} → {:?} on a lite/fast row requires verdict: approve in the same call (#2279) — one write = transition + verdict; Review is set by the reviewer as the round verdict",
                current, to
            )))
        } else {
            None
        }
    }

    /// Гард перехода в Review для no-PR строк (#2352): строка с веткой,
    /// пустой PR-ячейкой и включённым automerge в Review не пускается —
    /// веточная проба демона заведомо даст Missing и отскочит строку в
    /// работу («branch set, PR not found», инстансы origa#2334/#2298).
    /// Судятся effective-значения (патч сильнее носителя, составной
    /// вызов «статус + automerge:false/PR» легален); носитель непарсящихся
    /// ветки/PR трактуется как отсутствие значения — ровно как обогащение
    /// демона, условие берётся из общего доменного предиката
    /// `automerge_candidate`. Отказ до записи = атомарность вызова
    /// (статусная фаза раньше полевой). Идемпотентная переустановка
    /// Review → Review не судится. Карту полей на direct/short рёбрах
    /// даёт `carrier_classes` (одно чтение); иначе — одно своё чтение,
    /// его отказ fail-closed явной ошибкой, не рецептом про PR.
    async fn review_entry_guard(
        &self,
        number: u64,
        current: Status,
        to: Status,
        patch: &TaskPatch,
        carrier: Option<std::collections::HashMap<String, String>>,
    ) -> UsecaseResult<()> {
        if to != Status::UserReview || current == Status::UserReview {
            return Ok(());
        }
        // Непарсящийся патч — отказ формулировкой полевой фазы (edit.rs),
        // а не рецепт: значение всё равно не ляжет на носитель.
        let patch_branch = match patch.branch.as_deref() {
            Some(b) => Some(uwuwu_domain::BranchName::parse(b).ok_or_else(|| {
                UsecaseError::Board(format!("branch «{b}» is invalid (spaces/glob characters)"))
            })?),
            None => None,
        };
        let patch_pr =
            match patch.pr.as_deref() {
                Some(p) => Some(uwuwu_domain::PrUrl::parse(p).ok_or_else(|| {
                    UsecaseError::Board(format!("PR «{p}» is not an http(s) URL"))
                })?),
                None => None,
            };
        let need_carrier =
            patch.branch.is_none() || patch.pr.is_none() || patch.automerge.is_none();
        let carrier = match carrier {
            Some(fields) => fields,
            None if !need_carrier => std::collections::HashMap::new(),
            None => self.fields.load(number).await.map_err(|e| {
                UsecaseError::Board(format!(
                    "edit #{number}: review-entry fields unreadable — {e}"
                ))
            })?,
        };
        let branch = patch_branch.or_else(|| {
            carrier
                .get("Branch")
                .and_then(|v| uwuwu_domain::BranchName::parse(v))
        });
        let pr = patch_pr.or_else(|| {
            carrier
                .get("PR")
                .and_then(|v| uwuwu_domain::PrUrl::parse(v))
        });
        // Carrier automerge включён ⇔ значение под F_AUTOMERGE равно
        // `on` или `true` — зеркало обогащения демона (hub.rs:1076,
        // :1453-1457); только `on` (прецедент direct) пропускало бы
        // легаси-когорту `true` в петлю демона.
        let automerge = patch.automerge.unwrap_or_else(|| {
            carrier
                .get(naming::F_AUTOMERGE)
                .is_some_and(|v| v == "on" || v == "true")
        });
        let vcs = match (branch, pr) {
            (Some(branch), Some(url)) => uwuwu_domain::Vcs::PullRequest { branch, url },
            (Some(branch), None) => uwuwu_domain::Vcs::Branch(branch),
            (None, Some(url)) => uwuwu_domain::Vcs::Artifact { url },
            (None, None) => uwuwu_domain::Vcs::Local,
        };
        let fields = uwuwu_domain::TaskFields::new(
            std::collections::BTreeMap::new(),
            vcs,
            uwuwu_domain::Priority::Empty,
            false,
        );
        if fields.automerge_candidate(automerge) && fields.pr().is_none() {
            return Err(UsecaseError::Board(format!(
                "transition {:?} → {:?} refused (#2352): branch is set, the PR cell is empty \
                 and automerge is on — the automerge daemon would bounce this row \
                 («branch set, PR not found»); fill the PR cell, or consciously set \
                 automerge: false (in this call or separately), or for a docs-only row put \
                 the wiki artifact URL in the PR cell",
                current, to
            )));
        }
        Ok(())
    }

    /// Честный отказ канона: текст по свежему значению носителя, а не по
    /// кеш-виду; расхождение кеш-вида — в событие лога (догфуд, Low
    /// дельта-раунда #1615: в квадранте «расходятся, носитель тоже
    /// запрещает» кеш-видимое значение было невидимо).
    fn reject_canon(reject: CanonReject<'_>) -> UsecaseError {
        let CanonReject {
            number,
            fresh,
            cached,
            to,
            owner_answer,
            depth,
            prev,
        } = reject;
        match cached {
            Some(cached) => tracing::warn!(
                event = "board.guard_rejected",
                number,
                cached = %naming::status_name(cached),
                from = %naming::status_name(fresh),
                to = %naming::status_name(to),
                "Гард канона: переход запрещён (свежий носитель подтвердил отказ)"
            ),
            None => tracing::warn!(
                event = "board.guard_rejected",
                number,
                from = %naming::status_name(fresh),
                to = %naming::status_name(to),
                "Гард канона: переход запрещён (свежий носитель подтвердил отказ)"
            ),
        }
        let no_owner_word = owner_answer.is_none_or(|answer| answer.trim().is_empty());
        let hint = if depth.is_short()
            && to == Status::Testing
            && matches!(fresh, Status::InProgress | Status::ReviewResult)
        {
            // #1933/#2163: у строки с укороченной глубиной тест-контур
            // закрыт, рецепт у каждого ребра свой — иначе agent пробует то
            // же ребро снова.
            if fresh == Status::ReviewResult {
                "; lite/fast row: the test contour is closed — a clean approve goes to Review (Result review → Review)"
            } else {
                "; lite/fast row: the test contour is closed — the next stage is Result review; the jump to Review is direct-only"
            }
        } else if fresh == Status::NeedsAttention
            && !uwuwu_domain::Status::can_transition(fresh, to)
            && no_owner_word
        {
            // #1619: самообучающий отказ доезжает до живого агента, даже
            // если его сессия заспавнена до деплоя новой клаузы промпта.
            "; Needs attention → source stage requires owner_answer (the verbatim owner reply, fixed in the body/thread first)"
        } else if fresh == Status::Draft
            && matches!(to, Status::Analys | Status::Todo | Status::InProgress)
            && no_owner_word
        {
            // #1922: драфт вне пайплайна — отказ называет рецепт подъёма.
            "; Draft → pipeline stage requires owner_answer (the verbatim owner word, fixed in the body/thread first)"
        } else {
            ""
        };
        let resume_hint = if fresh == Status::NeedsAttention
            && !no_owner_word
            && prev.is_some_and(|source| source != to)
        {
            format!(
                "; Needs attention resumes only to its source stage {} — target {:?} rejected",
                naming::status_name(prev.unwrap()),
                to
            )
        } else {
            String::new()
        };
        UsecaseError::Board(format!(
            "transition {:?} → {:?} outside the pipeline canon{}{}",
            fresh, to, hint, resume_hint
        ))
    }
}
