//! Вопрос агента роли задачи (#2007): два структурных тула `task_ask` /
//! `task_answer`. Носитель вопроса — коммент карточки; адресация —
//! пара (строка × роль), сессия адресата резолвится здесь и только здесь
//! и живёт в записи состояния. Доставка промптов — `pipeline::questions`.

use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uwuwu_domain::{
    AnswerBy, QuestionRole, QuestionState, SessionRef, Status, TransitionError, UnansweredReason,
};

use crate::error::{UsecaseError, UsecaseResult};
use crate::ports::{Clock, Liveness, TaskBoardRepo, TickStateStore};
use crate::router::SessionRouter;
use crate::runtime_cfg;
use crate::tasks::write::TaskWriteUseCase;

/// Состояние вопроса в state: serde-зеркало доменного `QuestionState`
/// (домен без зависимостей — сериализация живёт в юзкейсе).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum QuestionStateWire {
    Queued {
        target: String,
    },
    Delivered {
        target: String,
        at: u64,
        target_was_holder: bool,
    },
    Unanswered {
        reason: UnansweredReasonWire,
        at: u64,
    },
    Answered {
        comment_id: String,
        by: String,
        at: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum UnansweredReasonWire {
    NoSession,
    TargetGone,
    Undelivered { target: String },
    Silent { target: String },
}

impl From<QuestionState> for QuestionStateWire {
    fn from(state: QuestionState) -> Self {
        match state {
            QuestionState::Queued { target } => Self::Queued { target },
            QuestionState::Delivered {
                target,
                at,
                target_was_holder,
            } => Self::Delivered {
                target,
                at,
                target_was_holder,
            },
            QuestionState::Unanswered { reason, at } => Self::Unanswered {
                reason: reason.into(),
                at,
            },
            QuestionState::Answered { comment_id, by, at } => Self::Answered {
                comment_id,
                by: by.wire().to_string(),
                at,
            },
        }
    }
}

impl From<UnansweredReason> for UnansweredReasonWire {
    fn from(reason: UnansweredReason) -> Self {
        match reason {
            UnansweredReason::NoSession => Self::NoSession,
            UnansweredReason::TargetGone => Self::TargetGone,
            UnansweredReason::Undelivered { target } => Self::Undelivered { target },
            UnansweredReason::Silent { target } => Self::Silent { target },
        }
    }
}

impl From<&QuestionStateWire> for QuestionState {
    fn from(state: &QuestionStateWire) -> Self {
        match state.clone() {
            QuestionStateWire::Queued { target } => Self::Queued { target },
            QuestionStateWire::Delivered {
                target,
                at,
                target_was_holder,
            } => Self::Delivered {
                target,
                at,
                target_was_holder,
            },
            QuestionStateWire::Unanswered { reason, at } => Self::Unanswered {
                reason: UnansweredReason::from(&reason),
                at,
            },
            QuestionStateWire::Answered { comment_id, by, at } => Self::Answered {
                comment_id,
                by: AnswerBy::parse(&by).unwrap_or(AnswerBy::Role),
                at,
            },
        }
    }
}

impl From<&UnansweredReasonWire> for UnansweredReason {
    fn from(reason: &UnansweredReasonWire) -> Self {
        match reason.clone() {
            UnansweredReasonWire::NoSession => Self::NoSession,
            UnansweredReasonWire::TargetGone => Self::TargetGone,
            UnansweredReasonWire::Undelivered { target } => Self::Undelivered { target },
            UnansweredReasonWire::Silent { target } => Self::Silent { target },
        }
    }
}

/// Запись вопроса: вход капа, доставки и обратной ноги.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionRecord {
    pub qid: String,
    /// Роль-адресат словом провода (`QuestionRole::wire`).
    pub role: String,
    /// Коммент-носитель вопроса в карточке.
    pub comment_id: String,
    pub asked_ms: u64,
    /// Статус строки на момент вопроса: ключ раунда капа и база эвристики
    /// дрейфа статуса.
    pub round_status: String,
    pub asker_session: String,
    /// Имя исполнителя спрашивающего: обратная нога идёт его шлюзом.
    pub asker_executor: String,
    /// Входы модели/пика на момент вопроса (`naming`-словами).
    pub complexity: String,
    pub priority: String,
    pub state: QuestionStateWire,
    /// Цель держала стадию строки на момент доставки (вход эвристики
    /// дрейфа статуса; переживает переход в `Answered`).
    #[serde(default)]
    pub target_was_holder: bool,
    /// Обратная нога доставлена (ответ или исход «ответа нет»).
    #[serde(default)]
    pub answer_notified: bool,
    /// Спрашивающий мёртв — доставка невозможна, ретраев нет.
    #[serde(default)]
    pub answer_undelivered: bool,
}

impl QuestionRecord {
    pub fn role(&self) -> Option<QuestionRole> {
        QuestionRole::parse(&self.role)
    }

    pub fn state(&self) -> QuestionState {
        QuestionState::from(&self.state)
    }

    pub fn set_state(&mut self, state: QuestionState) {
        self.state = state.into();
    }

    /// Сессия цели, если состояние её знает.
    pub fn target(&self) -> Option<&str> {
        match &self.state {
            QuestionStateWire::Queued { target } | QuestionStateWire::Delivered { target, .. } => {
                Some(target)
            }
            QuestionStateWire::Unanswered { reason, .. } => match reason {
                UnansweredReasonWire::Undelivered { target }
                | UnansweredReasonWire::Silent { target } => Some(target),
                _ => None,
            },
            QuestionStateWire::Answered { .. } => None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.state().is_open()
    }

    pub fn is_closed(&self) -> bool {
        self.state().is_closed()
    }

    pub fn accepts_role_answer(&self) -> bool {
        self.state().accepts_role_answer()
    }

    pub fn accepts_fresh_read(&self) -> bool {
        self.state().accepts_fresh_read()
    }

    /// Спрашивающий ещё ждёт чего-то от контура: вопрос открыт или
    /// обратная нога (ответ/исход) не доставлена. Гейт подавления пинга.
    pub fn awaits_asker(&self) -> bool {
        self.is_open() || (!self.answer_notified && !self.answer_undelivered)
    }

    /// Поздний ответ роли: вопрос уже в исходе «ответа нет».
    pub fn is_late_answer(&self) -> bool {
        matches!(self.state, QuestionStateWire::Unanswered { .. })
    }

    /// Цель держала стадию строки на момент доставки (вход эвристики
    /// дрейфа статуса).
    pub fn target_was_holder(&self) -> bool {
        self.target_was_holder
    }
}

/// Чем закрыть вопрос: слово `by` тула `task_answer`.
pub struct AnswerRequest<'a> {
    pub project: &'a str,
    pub number: u64,
    pub qid: &'a str,
    pub text: &'a str,
    pub session: &'a str,
    pub by: Option<&'a str>,
}

pub struct AskRequest<'a> {
    pub project: &'a str,
    pub number: u64,
    pub role: &'a str,
    pub text: &'a str,
    pub session: &'a str,
}

/// Юзкейс вопросов: контракт адресации и носитель записи. Доставку
/// промптов ведёт проход тика (`pipeline::questions`).
pub struct QuestionsUseCase {
    pub board: Arc<dyn TaskBoardRepo>,
    pub boards: Vec<(String, String)>,
    pub sessions: Arc<SessionRouter>,
    pub state: Arc<dyn TickStateStore>,
    pub clock: Arc<dyn Clock>,
    /// Публикация коммента — существующий write-путь (контрольное чтение,
    /// маркировка своего поста).
    pub writer: Arc<TaskWriteUseCase>,
}

impl QuestionsUseCase {
    fn board_of(&self, project: &str) -> UsecaseResult<String> {
        self.boards
            .iter()
            .find(|(p, _)| p == project)
            .map(|(_, b)| b.clone())
            .ok_or_else(|| {
                let known: Vec<&str> = self.boards.iter().map(|(p, _)| p.as_str()).collect();
                UsecaseError::Board(format!(
                    "unknown project «{project}» — boards: {}",
                    known.join(", ")
                ))
            })
    }

    /// Исполнитель, видящий сессию: union-скан по живым исполнителям.
    /// None — сессия мертва или живёт у чужого исполнителя: ответ
    /// возвращать некуда, вопрос не принимается.
    async fn executor_of(&self, session: &str) -> Option<String> {
        for (name, result) in self.sessions.list_sessions_per_executor().await {
            if let Ok(list) = result {
                if list.iter().any(|s| s.id == session) {
                    return Some(name);
                }
            }
        }
        None
    }

    /// `task_ask`: вопрос роли конкретной задачи. Отказы громкие, без
    /// поста в карточку; квитанция называет адресата и остаток раунда.
    pub async fn ask(&self, req: AskRequest<'_>) -> UsecaseResult<String> {
        if !runtime_cfg::pipeline::questions_enabled() {
            return Err(UsecaseError::Board(
                "questions between agents are disabled on this server \
                 ([pipeline] questions_enabled = false) — ask the owner via Needs attention"
                    .into(),
            ));
        }
        let Some(role) = QuestionRole::parse(req.role) else {
            let known: Vec<&str> = QuestionRole::ALL.iter().map(|r| r.wire()).collect();
            return Err(UsecaseError::Board(format!(
                "unknown role «{}» — roles: {}",
                req.role,
                known.join(", ")
            )));
        };
        if req.text.trim().is_empty() {
            return Err(UsecaseError::Board("the question is empty".into()));
        }
        if SessionRef::parse(req.session).is_none() {
            return Err(UsecaseError::Board(
                "session must be ses_… (your opencode id from the shell: echo $OPENCODE_SESSION_ID)"
                    .into(),
            ));
        }
        let board = self.board_of(req.project)?;
        let number = req.number;
        let status = self.board.row_status(&board, number).await?;
        if status == Some(Status::Deleted) {
            return Err(UsecaseError::Board(
                "the row is deleted — no role to ask; the owner is the only addressee".into(),
            ));
        }
        let fields = self.board.issue_fields(number).await?;
        if fields.direct() {
            return Err(UsecaseError::Board(
                "a direct row has no stage roles — the only agent is the owner; \
                 use Needs attention"
                    .into(),
            ));
        }
        // Спрашивающий обязан быть видимым: ответ возвращать в живую сессию.
        let Some(asker_executor) = self.executor_of(req.session).await else {
            return Err(UsecaseError::Board(
                "your session is not visible to the pipeline (dead / foreign executor) — \
                 a live asker is required to receive the answer"
                    .into(),
            ));
        };
        let target = fields.session(role.slot()).map(|s| s.as_str().to_string());
        if target.as_deref() == Some(req.session) {
            return Err(UsecaseError::Board(
                "you are the addressed role of this row — ask yourself is not a question".into(),
            ));
        }
        // Раунд капа = статус строки: смена статуса сбрасывает счёт пары.
        let round = status.map(crate::naming::status_name).unwrap_or("Empty");
        let cap = runtime_cfg::pipeline::questions_round_cap();
        let used = self
            .state
            .question_cap(&board, number, role.wire())
            .filter(|(stored, _)| stored == round)
            .map(|(_, count)| count)
            .unwrap_or(0);
        if used >= cap {
            return Err(UsecaseError::Board(format!(
                "{cap} questions to role «{}» on #{number} in this stage round are exhausted — \
                 escalate to the owner with the digest (Needs attention)",
                role.wire()
            )));
        }
        let liveness = match target.as_deref() {
            Some(session) => Some(self.sessions.project(req.project).liveness(session).await),
            None => None,
        };
        let qid = format!("q-{}", self.state.next_qid(&board, number));
        let headline = format!("**Вопрос {qid} к роли {}**", role.wire());
        let body = format!(
            "{headline} (спрашивающий: {})\n\n{}\n\n_Ответ: \
             tools.uwuwu.task_answer({{number: {number}, project: \"{}\", qid: \"{qid}\", text: …}}) \
             — коммент цитирует вопрос. Решения по задаче — владельцу через Needs attention._",
            req.session,
            req.text.trim(),
            req.project
        );
        let comment_id = self.writer.comment_verified(number, &body, None).await?;
        self.state
            .mark_addressed_comment(&board, number, &comment_id);
        let now = self.clock.now_ms();
        let mut record = QuestionRecord {
            qid: qid.clone(),
            role: role.wire().to_string(),
            comment_id,
            asked_ms: now,
            round_status: round.to_string(),
            asker_session: req.session.to_string(),
            asker_executor,
            complexity: crate::naming::complexity_name(fields.complexity()).to_string(),
            priority: crate::naming::priority_name(fields.priority()).to_string(),
            state: QuestionStateWire::Queued {
                target: target.clone().unwrap_or_default(),
            },
            target_was_holder: false,
            answer_notified: false,
            answer_undelivered: false,
        };
        // Цели нет — вопрос остаётся в карточке без расхода капа: свежее
        // прочтение делает спрашивающий сам.
        let (state, receipt) = match (&target, &liveness) {
            (None, _) => (
                QuestionState::Unanswered {
                    reason: UnansweredReason::NoSession,
                    at: now,
                },
                format!(
                    "question {qid} on #{number} → role {}: no session on #{number} — answer it \
                     with a fresh read (tools.uwuwu.task_answer({{number: {number}, project: \"{}\", \
                     qid: \"{qid}\", by: \"fresh-read\", text: …}})) or escalate to the owner",
                    role.wire(),
                    req.project
                ),
            ),
            (Some(session), Some(Liveness::Dead)) => (
                QuestionState::Unanswered {
                    reason: UnansweredReason::TargetGone,
                    at: now,
                },
                format!(
                    "question {qid} on #{number} → role {}: the role session {session} is gone — \
                     answer it with a fresh read (by: \"fresh-read\") or escalate to the owner",
                    role.wire()
                ),
            ),
            (Some(session), Some(Liveness::Unknown)) => (
                QuestionState::Queued {
                    target: session.clone(),
                },
                format!(
                    "question {qid} on #{number} → role {}: target {session} liveness unknown \
                     (executor unreachable) — delivery retries on the next tick; the answer loop \
                     is not lost",
                    role.wire()
                ),
            ),
            (Some(session), Some(Liveness::Alive)) => {
                let left = cap.saturating_sub(used + 1);
                (
                    QuestionState::Queued {
                        target: session.clone(),
                    },
                    format!(
                        "question {qid} on #{number} → role {}: target {session} (live); delivery \
                         on a live tick; rounds left {left}",
                        role.wire()
                    ),
                )
            }
            (Some(_), None) => unreachable!("target implies liveness probe"),
        };
        let bumped = !matches!(
            state,
            QuestionState::Unanswered {
                reason: UnansweredReason::NoSession | UnansweredReason::TargetGone,
                ..
            }
        );
        record.set_state(state);
        self.state.append_question(&board, number, record);
        if bumped {
            self.state
                .set_question_cap(&board, number, role.wire(), round, used + 1);
        }
        tracing::info!(
            event = "question.asked",
            number,
            qid = %qid,
            role = role.wire(),
            asker = %req.session,
            "Вопрос агента роли задачи принят"
        );
        Ok(receipt)
    }

    /// `task_answer`: ответ роли или свежее прочтение спрашивающего.
    /// Работает и при выключенном механизме: уже заданный вопрос надо
    /// закрывать.
    pub async fn answer(&self, req: AnswerRequest<'_>) -> UsecaseResult<String> {
        if req.text.trim().is_empty() {
            return Err(UsecaseError::Board("the answer is empty".into()));
        }
        if SessionRef::parse(req.session).is_none() {
            return Err(UsecaseError::Board(
                "session must be ses_… (your opencode id from the shell: echo $OPENCODE_SESSION_ID)"
                    .into(),
            ));
        }
        let board = self.board_of(req.project)?;
        let number = req.number;
        let by = match req.by {
            None => AnswerBy::Role,
            Some(raw) => AnswerBy::parse(raw).ok_or_else(|| {
                UsecaseError::Board(format!("unknown by «{raw}» — role (default) | fresh-read"))
            })?,
        };
        let mut records = self.state.questions(&board, number);
        let Some(record) = records.iter_mut().find(|r| r.qid == req.qid) else {
            return Err(UsecaseError::Board(format!(
                "unknown question {} on #{number} — see the task feed",
                req.qid
            )));
        };
        if record.is_closed() {
            return Err(UsecaseError::Board(format!(
                "question {} on #{number} is already answered — open a new question if the fact \
                 is still missing",
                req.qid
            )));
        }
        let late = record.is_late_answer();
        match by {
            AnswerBy::Role => {
                let target = record.target();
                if !record.accepts_role_answer() || target != Some(req.session) {
                    return Err(UsecaseError::Board(format!(
                        "you are not the addressed role of {} on #{number} — the answer would \
                         misattribute; the asker closes it with by=\"fresh-read\" instead",
                        req.qid
                    )));
                }
            }
            AnswerBy::FreshRead => {
                if record.asker_session != req.session {
                    return Err(UsecaseError::Board(format!(
                        "a fresh read is closed by the asker of {} ({}), not by another session",
                        req.qid, record.asker_session
                    )));
                }
            }
        }
        let role = record.role().map(|r| r.wire()).unwrap_or("role");
        let mark = match by {
            AnswerBy::Role if late => " (late answer)",
            AnswerBy::Role => "",
            AnswerBy::FreshRead => " (fresh read by the asker)",
        };
        let headline = format!("**Answer to {}**{mark}", req.qid);
        let anchor = format!("**Вопрос {} к роли {role}**", req.qid);
        let body = format!(
            "{headline}\n\n{}\n\n_Closed by: {} ({})_",
            req.text.trim(),
            by.wire(),
            req.session
        );
        let comment_id = self
            .writer
            .comment_verified(number, &body, Some(&anchor))
            .await?;
        self.state
            .mark_addressed_comment(&board, number, &comment_id);
        let now = self.clock.now_ms();
        let next = record
            .state()
            .answer(&comment_id, by, now)
            .map_err(|e| match e {
                TransitionError::Closed => UsecaseError::Board(format!(
                    "question {} on #{number} is already answered",
                    req.qid
                )),
                TransitionError::NotQueued => UsecaseError::Board(format!(
                    "question {} on #{number} cannot be closed in its current state",
                    req.qid
                )),
            })?;
        record.set_state(next);
        record.answer_notified = by == AnswerBy::FreshRead;
        record.answer_undelivered = false;
        self.state.update_question(&board, number, record.clone());
        tracing::info!(
            event = "question.answered",
            number,
            qid = %req.qid,
            by = by.wire(),
            late,
            session = %req.session,
            "Ответ на вопрос агента опубликован"
        );
        let receipt = match by {
            AnswerBy::FreshRead => format!(
                "answer to {} on #{number} posted (fresh read) — the question is closed, \
                 no wakeup is sent",
                req.qid
            ),
            AnswerBy::Role if late => format!(
                "answer to {} on #{number} posted (late) — the asker is notified on a live tick",
                req.qid
            ),
            AnswerBy::Role => format!(
                "answer to {} on #{number} posted — the asker is notified on a live tick",
                req.qid
            ),
        };
        Ok(receipt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(state: QuestionState) -> QuestionRecord {
        QuestionRecord {
            qid: "q-1".into(),
            role: "author".into(),
            comment_id: "c_1".into(),
            asked_ms: 1,
            round_status: "Testing".into(),
            asker_session: "ses_asker".into(),
            asker_executor: "default".into(),
            complexity: "regular".into(),
            priority: "medium".into(),
            state: state.into(),
            target_was_holder: false,
            answer_notified: false,
            answer_undelivered: false,
        }
    }

    #[test]
    fn wire_state_round_trips_through_serde() {
        for state in [
            QuestionState::Queued {
                target: "ses_t".into(),
            },
            QuestionState::Delivered {
                target: "ses_t".into(),
                at: 5,
                target_was_holder: true,
            },
            QuestionState::Unanswered {
                reason: UnansweredReason::Silent {
                    target: "ses_t".into(),
                },
                at: 9,
            },
            QuestionState::Answered {
                comment_id: "c_2".into(),
                by: AnswerBy::FreshRead,
                at: 11,
            },
        ] {
            let row = record(state.clone());
            let raw = serde_json::to_string(&row).expect("serialise");
            let back: QuestionRecord = serde_json::from_str(&raw).expect("deserialise");
            assert_eq!(back, row);
            assert_eq!(back.state(), state);
        }
    }

    #[test]
    fn target_and_awaits_asker_follow_state() {
        let queued = record(QuestionState::Queued {
            target: "ses_t".into(),
        });
        assert_eq!(queued.target(), Some("ses_t"));
        assert!(queued.awaits_asker());

        let mut answered = record(QuestionState::Answered {
            comment_id: "c_2".into(),
            by: AnswerBy::Role,
            at: 5,
        });
        assert_eq!(answered.target(), None);
        assert!(answered.awaits_asker(), "ответ ещё не доставлен");
        answered.answer_notified = true;
        assert!(!answered.awaits_asker());

        let no_session = record(QuestionState::Unanswered {
            reason: UnansweredReason::NoSession,
            at: 5,
        });
        assert_eq!(no_session.target(), None);
        assert!(!no_session.accepts_role_answer());
        assert!(no_session.accepts_fresh_read());
        assert!(
            no_session.is_late_answer(),
            "исход — поздний ответ возможен"
        );
    }
}
