//! Сцены контракта адресации вопросов (#2007): `task_ask` / `task_answer`
//! на живом стенде-хабе. Носитель — коммент карточки, адресат — сессия
//! роли из ячейки строки, резолв — в юзкейсе.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use uwuwu_domain::{Slot, Status};
use uwuwu_usecase::{
    AgentSessionGateway, AnswerRequest, AskRequest, AssistantReply, Clock, Liveness,
    QuestionsUseCase, SessionInfo, SessionRouter, SessionSpec, TaskBoardRepo, TaskWriteUseCase,
    UsecaseError, UsecaseResult,
};

use crate::clock::SystemClock;
use crate::mockhub::MemoryHub;

/// Сессии стенда: список видимых + живая проба.
struct AskSessions {
    alive: Vec<&'static str>,
}

#[async_trait]
impl AgentSessionGateway for AskSessions {
    async fn create_session(&self, _spec: &SessionSpec) -> UsecaseResult<String> {
        Err(UsecaseError::Session(
            "create_session в пробе не нужен".into(),
        ))
    }
    async fn prompt(&self, _session: &str, _text: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn run_command(
        &self,
        _session: &str,
        _name: &str,
        _args: &str,
        _budget_ms: u64,
    ) -> UsecaseResult<()> {
        Ok(())
    }
    async fn liveness(&self, session: &str) -> Liveness {
        if self.alive.contains(&session) {
            Liveness::Alive
        } else {
            Liveness::Dead
        }
    }
    async fn delete_session(&self, _session: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn last_activity_ms(&self, _session: &str) -> UsecaseResult<Option<u64>> {
        Ok(None)
    }
    async fn last_assistant_reply(&self, _session: &str) -> UsecaseResult<Option<AssistantReply>> {
        Ok(None)
    }
    async fn list_sessions(&self) -> UsecaseResult<Vec<SessionInfo>> {
        Ok(self
            .alive
            .iter()
            .map(|id| SessionInfo {
                id: (*id).to_string(),
                parent_id: None,
                title: String::new(),
                agent: String::new(),
                directory: String::new(),
                updated_ms: 0,
                outcome: "succeeded".into(),
                total_tokens: 0,
                busy: false,
            })
            .collect())
    }
    async fn export_session(&self, _session: &str) -> UsecaseResult<String> {
        Ok(String::new())
    }
}

const BOARD: &str = "Задачи uwuwu";

fn state_path() -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "uwuwu-question-state-{}-{}.json",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ))
}

fn fixture(memory: Arc<MemoryHub>, alive: Vec<&'static str>) -> QuestionsUseCase {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let state = Arc::new(crate::state::StateStore::load(state_path(), clock.clone()));
    let writer = Arc::new(TaskWriteUseCase {
        board: memory.clone(),
        fields: memory.clone(),
        boards: vec![("uwuwu".to_string(), BOARD.to_string())],
        clock: clock.clone(),
        state: state.clone(),
    });
    QuestionsUseCase {
        board: memory,
        boards: vec![("uwuwu".to_string(), BOARD.to_string())],
        sessions: Arc::new(SessionRouter::uniform(Arc::new(AskSessions { alive }))),
        state,
        clock,
        writer,
    }
}

async fn closed_row_with_author() -> Arc<MemoryHub> {
    let memory = Arc::new(MemoryHub::with_seed(Some((1, Status::Done))));
    memory
        .set_session(BOARD, 1, Slot::Dev, "ses_author")
        .await
        .expect("сессия автора в ячейке");
    memory
}

#[tokio::test]
async fn question_on_a_closed_row_reaches_the_role_session() {
    let memory = closed_row_with_author().await;
    let q = fixture(memory.clone(), vec!["ses_author", "ses_asker"]);
    let receipt = q
        .ask(AskRequest {
            project: "uwuwu",
            number: 1,
            role: "author",
            text: "Что с грамматикой в отчёте?",
            session: "ses_asker",
        })
        .await
        .expect("вопрос на закрытой строке принимается");
    assert!(receipt.contains("q-1"), "квитанция называет qid: {receipt}");
    assert!(
        receipt.contains("target ses_author (live)"),
        "квитанция называет адресата: {receipt}"
    );
    assert!(
        receipt.contains("rounds left 2"),
        "остаток раунда: {receipt}"
    );
    let comments = memory.latest_comments(1).await.expect("лента");
    assert!(
        comments
            .iter()
            .any(|c| c.body.contains("Вопрос q-1 к роли author") && c.body.contains("грамматикой")),
        "вопрос лежит в карточке"
    );
    // #2682: образец ответа в теле вопроса несёт session адресата —
    // `answer` без валидного session отказывает, роль не тратит вызов.
    assert!(
        comments.iter().any(|c| c.body.contains(
            "task_answer({number: 1, project: \"uwuwu\", qid: \"q-1\", session: \"ses_author\""
        )),
        "образец task_answer в теле вопроса несёт session адресата: {:?}",
        comments.iter().map(|c| &c.body).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn cap_is_per_row_and_role_round() {
    let memory = closed_row_with_author().await;
    let q = fixture(memory.clone(), vec!["ses_author", "ses_asker"]);
    for i in 1..=3 {
        q.ask(AskRequest {
            project: "uwuwu",
            number: 1,
            role: "author",
            text: &format!("вопрос {i}"),
            session: "ses_asker",
        })
        .await
        .unwrap_or_else(|e| panic!("вопрос {i}: {e}"));
    }
    let err = q
        .ask(AskRequest {
            project: "uwuwu",
            number: 1,
            role: "author",
            text: "четвёртый",
            session: "ses_asker",
        })
        .await
        .expect_err("кап пары исчерпан");
    let text = err.to_string();
    assert!(text.contains("exhausted"), "кап назван: {text}");
    assert!(
        text.contains("owner"),
        "эскалация владельцу названа: {text}"
    );
}

#[tokio::test]
async fn role_answer_is_checked_against_the_target_session() {
    let memory = closed_row_with_author().await;
    let q = fixture(memory.clone(), vec!["ses_author", "ses_asker", "ses_other"]);
    q.ask(AskRequest {
        project: "uwuwu",
        number: 1,
        role: "author",
        text: "Что с грамматикой?",
        session: "ses_asker",
    })
    .await
    .expect("вопрос принят");
    let err = q
        .answer(AnswerRequest {
            project: "uwuwu",
            number: 1,
            qid: "q-1",
            text: "ответ не той сессии",
            session: "ses_other",
            by: None,
        })
        .await
        .expect_err("чужая сессия не отвечает за роль");
    assert!(err.to_string().contains("not the addressed role"), "{err}");
    let receipt = q
        .answer(AnswerRequest {
            project: "uwuwu",
            number: 1,
            qid: "q-1",
            text: "Грамматика покрыта в §4.",
            session: "ses_author",
            by: None,
        })
        .await
        .expect("роль отвечает");
    assert!(receipt.contains("posted"), "{receipt}");
    let comments = memory.latest_comments(1).await.expect("лента");
    let answer = comments
        .iter()
        .find(|c| c.body.contains("Answer to q-1"))
        .expect("ответ в карточке");
    assert!(
        answer.body.starts_with("> **Вопрос q-1 к роли author**"),
        "ответ цитирует вопрос: {}",
        answer.body
    );
    let err = q
        .answer(AnswerRequest {
            project: "uwuwu",
            number: 1,
            qid: "q-1",
            text: "ещё раз",
            session: "ses_author",
            by: None,
        })
        .await
        .expect_err("закрытый вопрос не отвечается дважды");
    assert!(err.to_string().contains("already answered"), "{err}");
}

/// #2399 ревью: вопрос роли и ответ на него пишутся в парный канал
/// пары (author — канал Dev), а не в пользовательский по дефолту.
#[tokio::test]
async fn question_and_answer_live_in_the_pair_channel() {
    let memory = closed_row_with_author().await;
    let q = fixture(memory.clone(), vec!["ses_author", "ses_asker"]);
    q.ask(AskRequest {
        project: "uwuwu",
        number: 1,
        role: "author",
        text: "Что с грамматикой?",
        session: "ses_asker",
    })
    .await
    .expect("вопрос принят");
    q.answer(AnswerRequest {
        project: "uwuwu",
        number: 1,
        qid: "q-1",
        text: "Грамматика покрыта.",
        session: "ses_author",
        by: None,
    })
    .await
    .expect("роль отвечает");
    let comments = memory.latest_comments(1).await.expect("лента");
    let question = comments
        .iter()
        .find(|c| c.body.contains("Вопрос q-1 к роли author"))
        .expect("вопрос в ленте");
    let answer = comments
        .iter()
        .find(|c| c.body.contains("Answer to q-1"))
        .expect("ответ в ленте");
    assert_eq!(
        question.channel,
        uwuwu_usecase::CommentChannel::Dev,
        "вопрос — в канале пары автора: {}",
        question.body
    );
    assert_eq!(
        answer.channel,
        uwuwu_usecase::CommentChannel::Dev,
        "ответ — в том же канале пары: {}",
        answer.body
    );
}

#[tokio::test]
async fn missing_role_session_is_closed_by_a_fresh_read() {
    let memory = closed_row_with_author().await;
    let q = fixture(memory.clone(), vec!["ses_author", "ses_asker"]);
    let receipt = q
        .ask(AskRequest {
            project: "uwuwu",
            number: 1,
            role: "tester",
            text: "Есть ли тестовые коммиты?",
            session: "ses_asker",
        })
        .await
        .expect("вопрос без сессии роли принимается");
    assert!(receipt.contains("no session on #1"), "{receipt}");
    assert!(
        receipt.contains("fresh-read"),
        "квитанция называет свежее прочтение: {receipt}"
    );
    let err = q
        .answer(AnswerRequest {
            project: "uwuwu",
            number: 1,
            qid: "q-1",
            text: "роль не может ответить — её нет",
            session: "ses_author",
            by: None,
        })
        .await
        .expect_err("без цели ответ роли невозможен");
    assert!(err.to_string().contains("not the addressed role"), "{err}");
    let receipt = q
        .answer(AnswerRequest {
            project: "uwuwu",
            number: 1,
            qid: "q-1",
            text: "Прочитал сам: тестовых коммитов нет.",
            session: "ses_asker",
            by: Some("fresh-read"),
        })
        .await
        .expect("свежее прочтение закрывает вопрос");
    assert!(receipt.contains("fresh read"), "{receipt}");
    assert!(receipt.contains("no wakeup"), "{receipt}");
}

#[tokio::test]
async fn boundaries_refuse_loudly_without_posting() {
    let memory = closed_row_with_author().await;
    let q = fixture(memory.clone(), vec!["ses_author", "ses_asker"]);
    let before = memory.latest_comments(1).await.expect("лента").len();

    let err = q
        .ask(AskRequest {
            project: "uwuwu",
            number: 1,
            role: "analyst",
            text: "кто аналитик?",
            session: "ses_asker",
        })
        .await
        .expect_err("неизвестная роль");
    assert!(err.to_string().contains("roles:"), "{err}");

    let err = q
        .ask(AskRequest {
            project: "uwuwu",
            number: 1,
            role: "author",
            text: "сам себе",
            session: "ses_author",
        })
        .await
        .expect_err("вопрос самому себе");
    assert!(err.to_string().contains("ask yourself"), "{err}");

    let err = q
        .ask(AskRequest {
            project: "uwuwu",
            number: 1,
            role: "author",
            text: "мёртвый спрашивающий",
            session: "ses_ghost",
        })
        .await
        .expect_err("невидимая сессия спрашивающего");
    assert!(err.to_string().contains("not visible"), "{err}");

    let direct = Arc::new(MemoryHub::with_seed(Some((2, Status::Done))));
    direct
        .set_session(BOARD, 2, Slot::Dev, "ses_author")
        .await
        .unwrap();
    direct
        .set_board_cells(BOARD, 2, None, None, Some(true), None, None)
        .await
        .unwrap();
    let qd = fixture(direct.clone(), vec!["ses_author", "ses_asker"]);
    let err = qd
        .ask(AskRequest {
            project: "uwuwu",
            number: 2,
            role: "author",
            text: "direct-строка",
            session: "ses_asker",
        })
        .await
        .expect_err("direct-строка без ролей стадий");
    assert!(err.to_string().contains("direct row"), "{err}");

    let deleted = Arc::new(MemoryHub::with_seed(Some((3, Status::Deleted))));
    let qdel = fixture(deleted.clone(), vec!["ses_author", "ses_asker"]);
    let err = qdel
        .ask(AskRequest {
            project: "uwuwu",
            number: 3,
            role: "author",
            text: "удалённая строка",
            session: "ses_asker",
        })
        .await
        .expect_err("удалённая строка");
    assert!(err.to_string().contains("deleted"), "{err}");

    assert_eq!(
        memory.latest_comments(1).await.expect("лента").len(),
        before,
        "отказы не постят в карточку"
    );
}

#[tokio::test]
async fn unknown_question_and_empty_text_are_refused() {
    let memory = closed_row_with_author().await;
    let q = fixture(memory.clone(), vec!["ses_author", "ses_asker"]);
    let err = q
        .ask(AskRequest {
            project: "uwuwu",
            number: 1,
            role: "author",
            text: "   ",
            session: "ses_asker",
        })
        .await
        .expect_err("пустой вопрос");
    assert!(err.to_string().contains("empty"), "{err}");
    let err = q
        .answer(AnswerRequest {
            project: "uwuwu",
            number: 1,
            qid: "q-9",
            text: "нет такого",
            session: "ses_author",
            by: None,
        })
        .await
        .expect_err("неизвестный qid");
    assert!(err.to_string().contains("unknown question"), "{err}");
}

#[tokio::test]
async fn a_question_without_a_target_is_not_notified_twice() {
    let memory = closed_row_with_author().await;
    let q = fixture(memory.clone(), vec!["ses_author", "ses_asker"]);
    // Роли tester на строке нет: исход «нет сессии» ставится сразу, квитанция
    // уже сказала спрашивающему про свежее прочтение — второго промпта нет,
    // кап раунда не тратится (иначе UC-2 сжигал бы его на каждом вопросе).
    for i in 1..=4 {
        let receipt = q
            .ask(AskRequest {
                project: "uwuwu",
                number: 1,
                role: "tester",
                text: &format!("вопрос без цели {i}"),
                session: "ses_asker",
            })
            .await
            .unwrap_or_else(|e| panic!("вопрос {i}: {e}"));
        assert!(receipt.contains("no session"), "{receipt}");
    }
    let records = uwuwu_usecase::TickStateStore::questions(&*q.state, BOARD, 1);
    assert_eq!(records.len(), 4);
    assert!(
        records.iter().all(|r| r.answer_notified),
        "исход без цели уведомления не требует"
    );
    assert!(
        records.iter().all(|r| !r.awaits_asker()),
        "ожидание спрашивающего не держится — пинг не подавляется"
    );
}

#[tokio::test]
async fn a_question_on_a_row_outside_the_board_is_refused() {
    let memory = closed_row_with_author().await;
    let q = fixture(memory.clone(), vec!["ses_author", "ses_asker"]);
    let before = memory.latest_comments(1).await.expect("лента").len();
    let err = q
        .ask(AskRequest {
            project: "uwuwu",
            number: 404,
            role: "author",
            text: "строка вне доски",
            session: "ses_asker",
        })
        .await
        .expect_err("строки вне доски адрес роли недоступен");
    let text = err.to_string();
    assert!(text.contains("not on board"), "{text}");
    assert!(text.contains("Needs attention"), "{text}");
    assert_eq!(
        memory.latest_comments(1).await.expect("лента").len(),
        before,
        "отказ не постит в карточку"
    );
}
