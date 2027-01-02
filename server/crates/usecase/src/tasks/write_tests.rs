use super::*;
use crate::ports::{CommentRef, FmMutator, IssueView};
use std::collections::HashMap;
use std::sync::Arc;

fn spec(body: &str) -> NewTask {
    let (statement, result) = uwuwu_domain::split_body(body);
    NewTask {
        title: "t".into(),
        statement,
        result,
        kind: None,
        priority: String::new(),
        complexity: String::new(),
        automerge: true,
        direct: false,
        depth: None,
        draft: false,
    }
}

/// Мок доски: доска пуста, issue создаётся с номером 1; вызовы
/// set_board_cells логируются — юзкейс обязан маршрутизировать
/// Приоритет/Automerge в board-порт (read-your-writes #1258),
/// а не в fields.store (там эти ячейки снапшота протухали).
/// Носитель (carrier) — честный read-after-write: мутации обновляют,
/// read_issue/latest_comments читают записанное; phantom — режим
/// «мутация отвечает успехом, носитель не меняется» (инцидент #1331,
/// красный тест дыры контракта); read_err — носитель не читается
/// (Blind-ветка, ADR-093).
#[derive(Default)]
struct FakeBoard {
    cells: std::sync::Mutex<Vec<CellWrite>>,
    /// Записи сложности (#1689) — отдельно от legacy-кортежа ячеек.
    complexity_cells: std::sync::Mutex<Vec<(u64, Option<String>)>>,
    /// Номера, которые issues_with_title «находит» в репо — вход
    /// холодного ящика (#1293): create с таким тайтлом обязан падать.
    cold_hits: Vec<u64>,
    /// Транзиентный сбой REST-поиска (Low-2 ревью): create fail-open.
    search_err: bool,
    carrier: std::sync::Mutex<Carrier>,
    phantom: bool,
    read_err: bool,
    /// Имитация прод-носителя PostgreSQL (#2706): replace_body кладёт
    /// тело как `compose_body(split_body(body))` — ровно путь
    /// w_replace_body + w_read_issue. Default false: дословный путь.
    prod_carrier: bool,
    /// Доски, где строка «существует» для row_exists (пин композиции
    /// project_of_number, Low-1 ревью #2605); close-путь (#2610)
    /// находит строку на доске из этого списка.
    exists_boards: Vec<String>,
    /// Исход фейковой пробы доставки (#2610); None — проба не
    /// подключена (delivery_probe отдаёт None, как memory-стенд).
    probe_outcome: Option<crate::ports::BranchDelivery>,
    /// Вызовы фейковой пробы (board, branch) — пины «проба не зовётся
    /// на PR-форме/объяснённых путях» (#2610).
    probe_calls: Arc<std::sync::Mutex<Vec<(String, String)>>>,
    /// Посты с автором: (node_id, identity автора) — пины #2789
    /// «идентичность в строке» (мутация автора релея в None).
    author_identities: std::sync::Mutex<Vec<(String, Option<String>)>>,
}

/// Фейковая проба доставки доски (#2610): записывает вызов, отдаёт
/// заготовленный исход.
struct StubProbe {
    outcome: crate::ports::BranchDelivery,
    calls: Arc<std::sync::Mutex<Vec<(String, String)>>>,
}

#[async_trait]
impl crate::ports::BranchDeliveryProbe for StubProbe {
    async fn probe(
        &self,
        board: &str,
        branch: &str,
        _number: u64,
        _pr_url: Option<&str>,
    ) -> crate::ports::BranchDelivery {
        self.calls
            .lock()
            .expect("stub probe calls")
            .push((board.to_string(), branch.to_string()));
        self.outcome.clone()
    }
}

/// Носитель контрольного чтения фейка: мутации пишут, чтения отдают.
/// Default вручную: Status без derive Default — Empty как «не ставился».
#[derive(Clone)]
struct Carrier {
    title: String,
    body: String,
    comments: Vec<CommentRef>,
    branch: Option<String>,
    pr: Option<String>,
    priority: Option<String>,
    complexity: Option<String>,
    automerge: bool,
    direct: bool,
    /// Сырое значение ячейки Depth (#2163): None — не задавалась.
    depth: Option<String>,
    kind: Option<TaskType>,
    status: Status,
}

impl Default for Carrier {
    fn default() -> Self {
        Self {
            title: String::new(),
            body: String::new(),
            comments: Vec::new(),
            branch: None,
            pr: None,
            priority: None,
            complexity: None,
            automerge: false,
            direct: false,
            depth: None,
            kind: None,
            status: Status::Empty,
        }
    }
}

impl Carrier {
    /// Агрегат для IssueView: поля собираются так же, как адаптер
    /// собирает их из issue-носителя (map_task_fields-семантика).
    fn view(&self, number: u64) -> IssueView {
        let mut task = Task::new(number, self.title.clone(), self.status);
        let branch = self
            .branch
            .as_deref()
            .and_then(uwuwu_domain::BranchName::parse);
        let pr = self.pr.as_deref().and_then(uwuwu_domain::PrUrl::parse);
        let vcs = match (branch, pr) {
            (Some(branch), Some(url)) => uwuwu_domain::Vcs::PullRequest { branch, url },
            (Some(branch), None) => uwuwu_domain::Vcs::Branch(branch),
            (None, Some(url)) => uwuwu_domain::Vcs::Artifact { url },
            (None, None) => uwuwu_domain::Vcs::Local,
        };
        let priority = self
            .priority
            .as_deref()
            .map(crate::naming::parse_priority)
            .unwrap_or(uwuwu_domain::Priority::Empty);
        task.apply_fields(uwuwu_domain::TaskFields::new(
            Default::default(),
            vcs,
            priority,
            false,
        ));
        task.set_complexity(
            self.complexity
                .as_deref()
                .map(crate::naming::parse_complexity)
                .unwrap_or(uwuwu_domain::Complexity::Regular),
        );
        task.set_kind(self.kind);
        task.set_automerge(self.automerge);
        task.set_direct(self.direct);
        task.set_depth(
            self.depth
                .as_deref()
                .map(crate::naming::parse_depth)
                .unwrap_or_default(),
        );
        IssueView {
            task,
            body: self.body.clone(),
            statement: uwuwu_domain::split_body(&self.body).0,
            result: uwuwu_domain::split_body(&self.body).1,
            comments: self.comments.clone(),
            comments_total: None,
        }
    }
}

/// Запись ячеек снапшота: номер + приоритет + automerge + direct +
/// depth (#1258, #2163).
type CellWrite = (
    u64,
    Option<String>,
    Option<bool>,
    Option<bool>,
    Option<String>,
);

#[async_trait]
impl TaskBoardRepo for FakeBoard {
    async fn row_status(&self, _board: &str, _number: u64) -> UsecaseResult<Option<Status>> {
        let status = self.carrier.lock().expect("fake carrier").status;
        Ok((status != Status::Empty).then_some(status))
    }

    async fn row_exists(&self, board: &str, _number: u64) -> UsecaseResult<bool> {
        Ok(self.exists_boards.iter().any(|b| b == board))
    }

    fn delivery_probe(&self, _board: &str) -> Option<Arc<dyn crate::ports::BranchDeliveryProbe>> {
        self.probe_outcome.as_ref().map(|outcome| {
            Arc::new(StubProbe {
                outcome: outcome.clone(),
                calls: self.probe_calls.clone(),
            }) as Arc<dyn crate::ports::BranchDeliveryProbe>
        })
    }

    async fn read_board(&self, _board: &str) -> UsecaseResult<Vec<Task>> {
        Ok(Vec::new())
    }
    async fn set_board_cells(
        &self,
        _b: &str,
        n: u64,
        p: Option<&str>,
        a: Option<bool>,
        d: Option<bool>,
        f: Option<&str>,
        _c: Option<&str>,
    ) -> UsecaseResult<()> {
        self.cells.lock().expect("fake board").push((
            n,
            p.map(str::to_string),
            a,
            d,
            f.map(str::to_string),
        ));
        self.complexity_cells
            .lock()
            .expect("fake board")
            .push((n, _c.map(str::to_string)));
        if !self.phantom {
            let mut c = self.carrier.lock().expect("fake carrier");
            c.priority = p.map(str::to_string);
            c.complexity = _c.map(str::to_string);
            if let Some(a) = a {
                c.automerge = a;
            }
            if let Some(d) = d {
                c.direct = d;
            }
            if let Some(f) = f {
                c.depth = Some(f.to_string());
            }
        }
        Ok(())
    }
    async fn set_status(
        &self,
        _b: &str,
        _n: u64,
        s: Status,
    ) -> UsecaseResult<crate::ports::StatusDelivery> {
        self.carrier.lock().expect("fake carrier").status = s;
        Ok(crate::ports::StatusDelivery::Confirmed {
            actual: naming::status_name(s).to_string(),
        })
    }
    async fn set_session(&self, _b: &str, _n: u64, _slot: Slot, _s: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn clear_session(&self, _b: &str, _n: u64, _slot: Slot) -> UsecaseResult<()> {
        Ok(())
    }
    async fn set_branch(
        &self,
        _b: &str,
        _n: u64,
        branch: &uwuwu_domain::BranchName,
    ) -> UsecaseResult<()> {
        if !self.phantom {
            self.carrier.lock().expect("fake carrier").branch = Some(branch.as_str().to_string());
        }
        Ok(())
    }
    async fn set_pr(&self, _b: &str, _n: u64, _pr_url: &uwuwu_domain::PrUrl) -> UsecaseResult<()> {
        Ok(())
    }
    async fn post_comment(&self, n: u64, body: &str) -> UsecaseResult<PostedComment> {
        // фантом возвращает стандартный id без записи носителя:
        // нестандартный (пустой) ответ — отдельная fail-open ветка
        if self.phantom {
            return Ok(PostedComment {
                node_id: "phantom-comment".into(),
                ..Default::default()
            });
        }
        let mut c = self.carrier.lock().expect("fake carrier");
        let id = format!("fakec-{}", c.comments.len() + 1);
        c.comments.push(CommentRef {
            actor_kind: String::new(),
            actor_ref: None,
            channel: crate::ports::CommentChannel::System,
            id: id.clone(),
            created_ms: 0,
            database_id: None,
            body: body.to_string(),
        });
        let _ = n;
        Ok(PostedComment {
            node_id: id,
            ..Default::default()
        })
    }
    async fn post_comment_in_channel(
        &self,
        n: u64,
        body: &str,
        channel: crate::ports::CommentChannel,
        actor: Option<&str>,
    ) -> UsecaseResult<PostedComment> {
        if self.phantom {
            return Ok(PostedComment {
                node_id: "phantom-comment".into(),
                ..Default::default()
            });
        }
        let mut c = self.carrier.lock().expect("fake carrier");
        let id = format!("fakec-{}", c.comments.len() + 1);
        c.comments.push(CommentRef {
            actor_kind: actor.unwrap_or_default().to_string(),
            actor_ref: None,
            channel,
            id: id.clone(),
            created_ms: 0,
            database_id: None,
            body: body.to_string(),
        });
        let _ = n;
        Ok(PostedComment {
            node_id: id,
            channel,
            ..Default::default()
        })
    }
    async fn post_comment_authored(
        &self,
        n: u64,
        body: &str,
        channel: crate::ports::CommentChannel,
        author: Option<&crate::ports::CommentAuthor>,
    ) -> UsecaseResult<PostedComment> {
        if self.phantom {
            return Ok(PostedComment {
                node_id: "phantom-comment".into(),
                ..Default::default()
            });
        }
        let mut c = self.carrier.lock().expect("fake carrier");
        let id = format!("fakec-{}", c.comments.len() + 1);
        self.author_identities
            .lock()
            .expect("author identities lock")
            .push((id.clone(), author.and_then(|a| a.identity.clone())));
        c.comments.push(CommentRef {
            actor_kind: author.map(|a| a.kind.clone()).unwrap_or_default(),
            actor_ref: author.and_then(|a| a.actor_ref.clone()),
            channel,
            id: id.clone(),
            created_ms: 0,
            database_id: None,
            body: body.to_string(),
        });
        let _ = n;
        Ok(PostedComment {
            node_id: id,
            channel,
            ..Default::default()
        })
    }
    async fn close_issue(&self, _n: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn latest_comments(&self, _n: u64) -> UsecaseResult<Vec<CommentRef>> {
        Ok(self.carrier.lock().expect("fake carrier").comments.clone())
    }
    async fn read_issue(&self, _b: &str, n: u64) -> UsecaseResult<IssueView> {
        if self.read_err {
            return Err(UsecaseError::Board("carrier read 503 (мок)".into()));
        }
        Ok(self.carrier.lock().expect("fake carrier").view(n))
    }
    async fn issue_fields(&self, _n: u64) -> UsecaseResult<uwuwu_domain::TaskFields> {
        Ok(uwuwu_domain::TaskFields::default())
    }
    async fn create_issue(
        &self,
        _board: &str,
        _project: &str,
        _title: &str,
        _body: &str,
        kind_name: Option<&str>,
    ) -> UsecaseResult<u64> {
        // POST с type (#1271): имя «принято» носителем — Carrier видит
        // парс (как живой GitHub: эхо ответа = состояние носителя)
        if !self.phantom {
            self.carrier.lock().expect("fake carrier").kind =
                kind_name.and_then(crate::naming::parse_task_type);
        }
        Ok(1)
    }
    async fn set_issue_type(&self, _n: u64, kind_name: &str) -> UsecaseResult<()> {
        if !self.phantom {
            self.carrier.lock().expect("fake carrier").kind =
                crate::naming::parse_task_type(kind_name);
        }
        Ok(())
    }
    async fn rename_issue(&self, _n: u64, t: &str) -> UsecaseResult<()> {
        if !self.phantom {
            self.carrier.lock().expect("fake carrier").title = t.to_string();
        }
        Ok(())
    }
    async fn patch_cells(&self, _n: u64, _m: FmMutator) -> UsecaseResult<()> {
        Ok(())
    }
    async fn close_issue_ext(&self, _n: u64, _np: bool) -> UsecaseResult<()> {
        Ok(())
    }
    async fn archive_row(&self, _b: &str, _n: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn issues_with_title(&self, _title: &str) -> UsecaseResult<Vec<u64>> {
        if self.search_err {
            return Err(UsecaseError::Board("search 503 (мок)".into()));
        }
        Ok(self.cold_hits.clone())
    }
    async fn replace_body(&self, _n: u64, b: &str) -> UsecaseResult<()> {
        if !self.phantom {
            let stored = if self.prod_carrier {
                let (statement, result) = uwuwu_domain::split_body(b);
                uwuwu_domain::compose_body(&statement, &result)
            } else {
                b.to_string()
            };
            self.carrier.lock().expect("fake carrier").body = stored;
        }
        Ok(())
    }
}

/// Мок полей issue: записанные патчи хранит, load читает записанное —
/// read-after-write (ADR-093) прямо в тесте.
#[derive(Default)]
struct FakeFields {
    stored: std::sync::Mutex<HashMap<String, String>>,
}

#[async_trait]
impl IssueFieldStore for FakeFields {
    async fn load(&self, _n: u64) -> UsecaseResult<HashMap<String, String>> {
        Ok(self.stored.lock().expect("fake fields").clone())
    }
    async fn store(&self, _n: u64, patch: &[(&str, Option<String>)]) -> UsecaseResult<()> {
        let mut map = self.stored.lock().expect("fake fields");
        for (name, value) in patch {
            match value {
                Some(v) if !v.is_empty() => {
                    map.insert((*name).into(), v.clone());
                }
                _ => {
                    map.remove(*name);
                }
            }
        }
        Ok(())
    }
}

fn writecase(fields: Arc<FakeFields>) -> (TaskWriteUseCase, Arc<FakeBoard>) {
    writecase_with_cold(fields, Vec::new())
}

/// Вариант с настроенным носителем: phantom («мутация отвечает успехом,
/// носитель не меняется» — красный класс инцидента #1331) или read_err
/// (носитель не читается ни разу — Blind-ветка ADR-093).
fn writecase_carrier(fields: Arc<FakeFields>, phantom: bool, read_err: bool) -> TaskWriteUseCase {
    writecase_carrier_mode(fields, phantom, read_err, false)
}

/// Вариант с имитацией прод-носителя PostgreSQL (#2706): тело на
/// носителе — `N(body) = compose_body(split_body(body))`.
fn writecase_prod_carrier(fields: Arc<FakeFields>, phantom: bool) -> TaskWriteUseCase {
    writecase_carrier_mode(fields, phantom, false, true)
}

/// Прод-носитель с ручкой на доске — секционный пин (#2706 tester)
/// читает носитель напрямую.
fn writecase_prod_carrier_board(fields: Arc<FakeFields>) -> (TaskWriteUseCase, Arc<FakeBoard>) {
    let board = Arc::new(FakeBoard {
        carrier: std::sync::Mutex::new(Carrier {
            status: Status::InProgress,
            ..Default::default()
        }),
        prod_carrier: true,
        ..Default::default()
    });
    let u = TaskWriteUseCase {
        board: board.clone(),
        fields,
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
        state: Arc::new(crate::pipeline::tick_tests::MemState::empty()),
    };
    (u, board)
}

fn writecase_carrier_mode(
    fields: Arc<FakeFields>,
    phantom: bool,
    read_err: bool,
    prod_carrier: bool,
) -> TaskWriteUseCase {
    let board = Arc::new(FakeBoard {
        cells: std::sync::Mutex::default(),
        complexity_cells: std::sync::Mutex::default(),
        // правка класса читает статус строки (#1989) — мок несёт
        // живую строку, а не пустой носитель create-тестов
        carrier: std::sync::Mutex::new(Carrier {
            status: Status::InProgress,
            ..Default::default()
        }),
        phantom,
        read_err,
        prod_carrier,
        ..Default::default()
    });
    TaskWriteUseCase {
        board,
        fields,
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
        state: Arc::new(crate::pipeline::tick_tests::MemState::empty()),
    }
}

/// Вариант с «холодными» номерами репо (клин #1293): issues_with_title
/// фейка возвращает их для любого тайтла — create обязан отклонить.
fn writecase_with_cold(
    fields: Arc<FakeFields>,
    cold_hits: Vec<u64>,
) -> (TaskWriteUseCase, Arc<FakeBoard>) {
    let board = Arc::new(FakeBoard {
        cells: std::sync::Mutex::default(),
        complexity_cells: std::sync::Mutex::default(),
        cold_hits,
        ..Default::default()
    });
    let u = TaskWriteUseCase {
        board: board.clone(),
        fields,
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
        state: Arc::new(crate::pipeline::tick_tests::MemState::empty()),
    };
    (u, board)
}

/// Холодный ящик (#1293): create с тайтлом закрытой вне снапшота
/// строки — громкая ошибка дубля (issues_with_title, REST search).
/// Снапшот-гард (dup_check по read_board) слепнет к архивным тайтлам —
/// контрмера восстанавливает инвариант «тайтл уникален».
#[tokio::test]
async fn create_rejects_title_of_cold_row() {
    let fields = Arc::new(FakeFields::default());
    let (u, _) = writecase_with_cold(fields, vec![1243]);
    let err = u
        .create("uwuwu", spec("тайтл архивной задачи"))
        .await
        .expect_err("холодный дубль обязан отклоняться");
    assert!(
        err.to_string().contains("1243"),
        "ошибка называет холодный номер: {err}"
    );
}

/// Сбой REST-поиска (Low-2 ревью #1293) — fail-open: create живёт
/// (первичный снапшот-гард отработал), warn в логе.
#[tokio::test]
async fn create_cold_search_failure_fails_open() {
    let fields = Arc::new(FakeFields::default());
    let board = Arc::new(FakeBoard {
        cells: std::sync::Mutex::default(),
        complexity_cells: std::sync::Mutex::default(),
        cold_hits: Vec::new(),
        search_err: true,
        ..Default::default()
    });
    let u = TaskWriteUseCase {
        board: board.clone(),
        fields,
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
        state: Arc::new(crate::pipeline::tick_tests::MemState::empty()),
    };
    let number = u
        .create("uwuwu", spec("тело против упавшего поиска"))
        .await
        .expect("сбой поиска не валит create");
    assert_eq!(number.number, 1, "issue создан — гард fail-open");
}

/// Холодный ящик (#1293, дельта-раунды 2–3): rename в тайтл закрытой
/// вне снапшота строки — громкая ошибка (чужой номер в тексте);
/// свой тайтл (тот же номер) холодным дублем не считается —
/// идемпотентная правка легальна (обе ветки контракта пинятся).
#[tokio::test]
async fn rename_rejects_title_of_cold_row_but_allows_own() {
    // ветка отказа: чужой холодный номер — громкая ошибка с ним в тексте
    let fields = Arc::new(FakeFields::default());
    let board = Arc::new(FakeBoard {
        cells: std::sync::Mutex::default(),
        complexity_cells: std::sync::Mutex::default(),
        cold_hits: vec![1243],
        ..Default::default()
    });
    let u = TaskWriteUseCase {
        board: board.clone(),
        fields,
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
        state: Arc::new(crate::pipeline::tick_tests::MemState::empty()),
    };
    let p = TaskPatch {
        title: Some("тайтл архивной задачи".into()),
        ..Default::default()
    };
    let err = u
        .edit("uwuwu", 5, p)
        .await
        .expect_err("rename в холодный тайтл обязан отклоняться");
    assert!(
        err.to_string().contains("1243"),
        "ошибка называет холодный номер: {err}"
    );

    // ветка освобождения: cold содержит СОБСТВЕННЫЙ номер строки —
    // ретрай edit-конверта с тем же тайтлом легален (регресс до
    // !cold.is_empty() ломал бы идемпотентный rename — Low ревью)
    let board = Arc::new(FakeBoard {
        cells: std::sync::Mutex::default(),
        complexity_cells: std::sync::Mutex::default(),
        cold_hits: vec![5],
        ..Default::default()
    });
    let u = TaskWriteUseCase {
        board: board.clone(),
        fields: Arc::new(FakeFields::default()),
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
        state: Arc::new(crate::pipeline::tick_tests::MemState::empty()),
    };
    let p = TaskPatch {
        title: Some("тайтл архивной задачи".into()),
        ..Default::default()
    };
    u.edit("uwuwu", 5, p)
        .await
        .expect("свой номер в cold — rename проходит");
}

/// Красный тест бага #1232 → контракт #1258: create маршрутизирует
/// automerge в board-порт (ячейки снапшота доски), не в fields.store —
/// там она протухала до TTL (проба #1258: «обновлена», task_list
/// показывает старое значение).
#[tokio::test]
async fn create_writes_automerge_value() {
    let fields = Arc::new(FakeFields::default());
    let (u, board) = writecase(fields.clone());
    u.create("uwuwu", spec("тело")).await.unwrap();
    let cells = board.cells.lock().expect("fake board").clone();
    assert_eq!(
        cells,
        vec![(1, None, Some(true), Some(false), None)],
        "create потерял automerge (мимо board-порта)"
    );
    // fields.store больше не несёт ячейку снапшота (Приоритет/Automerge —
    // единая точка записи board-адаптера); Тип остаётся нативным полем
    assert!(!fields
        .stored
        .lock()
        .expect("fake fields")
        .contains_key("Automerge"));
}

/// Выключенный automerge пишет off явно (состояние на носителе, не умолчание).
#[tokio::test]
async fn create_writes_automerge_off_when_disabled() {
    let fields = Arc::new(FakeFields::default());
    let (u, board) = writecase(fields);
    let mut s = spec("тело");
    s.automerge = false;
    u.create("uwuwu", s).await.unwrap();
    assert_eq!(
        board.cells.lock().expect("fake board").clone(),
        vec![(1, None, Some(false), Some(false), None)],
    );
}

/// Приоритет create — тот же board-порт (#1258).
#[tokio::test]
async fn create_writes_priority_to_board_port() {
    let fields = Arc::new(FakeFields::default());
    let (u, board) = writecase(fields);
    let mut s = spec("тело");
    s.priority = "low".into();
    u.create("uwuwu", s).await.unwrap();
    assert_eq!(
        board.cells.lock().expect("fake board").clone(),
        vec![(1, Some("low".into()), Some(true), Some(false), None)],
    );
}

#[tokio::test]
async fn create_writes_regular_complexity_explicitly() {
    let fields = Arc::new(FakeFields::default());
    let (u, board) = writecase(fields);
    u.create("uwuwu", spec("тело")).await.unwrap();
    assert_eq!(
        board.complexity_cells.lock().expect("fake board").clone(),
        vec![(1, Some("regular".into()))],
        "create пишет дефолт явно — поле появляется на носителе с рождения"
    );
}

/// direct-create (#1357): строка рождается в In Progress, поля разбора
/// create пишет явно (пустой priority → medium, automerge off — тул
/// прокидывает), direct=on на board-порту (кеш-гигиена #1258).
#[tokio::test]
async fn create_direct_puts_row_in_progress_with_defaults() {
    let fields = Arc::new(FakeFields::default());
    let (u, board) = writecase(fields);
    let mut s = spec("прямое поручение");
    s.direct = true;
    s.automerge = false;
    u.create("uwuwu", s).await.unwrap();
    assert_eq!(
        board.cells.lock().expect("fake board").clone(),
        vec![(1, Some("medium".into()), Some(false), Some(true), None)],
        "direct: medium/off/on — решение разбора на носителе явно"
    );
    let carrier = board.carrier.lock().expect("fake carrier");
    assert_eq!(
        carrier.status,
        Status::InProgress,
        "direct-строка не застревает в Analys"
    );
    assert!(carrier.direct);
}

/// draft-create (#1922): поля разбора пишутся с рождения — подъём
/// драфта сразу в In Progress минует гейт выхода из Analys, поэтому
/// пустой Priority ушёл бы в конец очереди CUP (ревью #585).
#[tokio::test]
async fn create_draft_writes_parse_fields_and_stays_in_draft() {
    let fields = Arc::new(FakeFields::default());
    let (u, board) = writecase(fields);
    let mut s = spec("черновик агента");
    s.draft = true;
    u.create("uwuwu", s).await.unwrap();
    assert_eq!(
        board.cells.lock().expect("fake board").clone(),
        vec![(1, Some("medium".into()), Some(true), Some(false), None)],
        "draft: medium/on — поля разбора на носителе с рождения"
    );
    assert_eq!(
        board.carrier.lock().expect("fake carrier").status,
        Status::Draft,
        "draft-строка вне пайплайна"
    );
}

/// depth-create (#2163): ячейка глубины пишется на board-порт явно,
/// когда аргумент передан; строка — обычная Analys (вход рукой).
#[tokio::test]
async fn create_depth_writes_cell_and_stays_in_analys() {
    let fields = Arc::new(FakeFields::default());
    let (u, board) = writecase(fields);
    let mut s = spec("тело");
    s.depth = Some(Depth::Fast);
    u.create("uwuwu", s).await.unwrap();
    assert_eq!(
        board.cells.lock().expect("fake board").clone(),
        vec![(1, None, Some(true), Some(false), Some("fast".into()))],
        "depth fast пишется явно — состояние на носителе"
    );
    let carrier = board.carrier.lock().expect("fake carrier");
    assert_eq!(
        carrier.status,
        Status::Empty,
        "строка с укороченной глубиной не уходит в In Progress сама"
    );
    assert_eq!(carrier.depth.as_deref(), Some("fast"));
}

/// direct + не-Полная глубина легальны (#3158, слово владельца):
/// глубина direct-трубу не маршрутизирует — строка рождается в
/// In Progress с глубиной fast на носителе.
#[tokio::test]
async fn create_direct_with_short_depth_born_3158() {
    let fields = Arc::new(FakeFields::default());
    let (u, board) = writecase(fields);
    let mut s = spec("тело");
    s.direct = true;
    s.depth = Some(Depth::Fast);
    u.create("uwuwu", s).await.unwrap();
    let carrier = board.carrier.lock().expect("fake carrier");
    assert_eq!(
        carrier.status,
        Status::InProgress,
        "direct рождается в работу"
    );
    assert_eq!(
        carrier.depth.as_deref(),
        Some("fast"),
        "глубина fast на носителе"
    );
}

/// Обычная create-строка — канон как был: Analys (set_status не звался),
/// direct off на носителе, priority не пишется (гейт требует явности).
#[tokio::test]
async fn create_ordinary_row_stays_in_analys() {
    let fields = Arc::new(FakeFields::default());
    let (u, board) = writecase(fields);
    u.create("uwuwu", spec("тело")).await.unwrap();
    assert_eq!(
        board.cells.lock().expect("fake board").clone(),
        vec![(1, None, Some(true), Some(false), None)],
        "direct off пишется явно — состояние на носителе"
    );
    assert_eq!(
        board.carrier.lock().expect("fake carrier").status,
        Status::Empty,
        "set_status для обычной строки не вызывается"
    );
}

/// Тип уезжает в POST create нативным именем (#1271): маппинг канона
/// в словарь issue Type и дефолт Feature (канон create) — на носителе.
/// (tester #1383: пины восстановлены из master — ребейз унёс их вместе
/// с kind-капчей фейка; на ветке тот же контракт накрыт только на
/// MCP-поверхности, usecase-уровень остался голым.)
#[tokio::test]
async fn create_carries_native_issue_type() {
    let fields = Arc::new(FakeFields::default());
    let (u, board) = writecase(fields.clone());
    let mut s = spec("тело");
    s.kind = Some(TaskType::Bug);
    u.create("uwuwu", s).await.unwrap();
    assert_eq!(
        board.carrier.lock().expect("fake carrier").kind,
        Some(TaskType::Bug),
        "Bug → нативный «Bug» в POST, носитель читает парс"
    );

    let (u, board) = writecase(fields.clone());
    u.create("uwuwu", spec("без типа")).await.unwrap();
    assert_eq!(
        board.carrier.lock().expect("fake carrier").kind,
        Some(TaskType::Feature),
        "None → дефолт feature канона create"
    );
}

/// edit(type): нативный issue Type записан и подтверждён контрольным
/// чтением (#1271, честная квитанция #1331).
#[tokio::test]
async fn edit_kind_is_verified_by_carrier_read() {
    let fields = Arc::new(FakeFields::default());
    let (u, board) = writecase(fields);
    u.edit(
        "uwuwu",
        1,
        TaskPatch {
            kind: Some(TaskType::Refactoring),
            ..Default::default()
        },
    )
    .await
    .expect("edit type доставлен");
    assert_eq!(
        board.carrier.lock().expect("fake carrier").kind,
        Some(TaskType::Refactoring),
    );
}

/// Фантомный edit(type): PATCH «принят», носитель типа не видит —
/// громкий отказ с вычисленным перечнем («mismatched: type»).
#[tokio::test]
async fn phantom_edit_kind_is_loud() {
    let fields = Arc::new(FakeFields::default());
    let u = writecase_carrier(fields, true, false);
    let err = u
        .edit(
            "uwuwu",
            1,
            TaskPatch {
                kind: Some(TaskType::Docs),
                ..Default::default()
            },
        )
        .await
        .expect_err("фантомный edit type — громкий отказ");
    let text = err.to_string();
    assert!(text.contains("was not confirmed"), "текст отказа: {text}");
    assert!(
        text.contains("mismatched: type"),
        "перечень несошедших ключей вычислен: {text}"
    );
}

/// task_edit(automerge) — инструмент до-пометки старых строк (#1232):
/// маршрутизация в board-порт (#1258).
#[tokio::test]
async fn edit_patches_automerge() {
    let fields = Arc::new(FakeFields::default());
    let (u, board) = writecase(fields);
    u.edit(
        "uwuwu",
        1,
        TaskPatch {
            automerge: Some(false),
            ..TaskPatch::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        board.cells.lock().expect("fake board").clone(),
        vec![(1, None, Some(false), None, None)],
        "edit direct не пишет — флаг create-only (#1357)"
    );
}

/// #2163: глубина правится на живой строке через board-порт
/// (read-your-writes #1258) и подтверждается чтением носителя.
#[tokio::test]
async fn edit_patches_depth_and_verifies_carrier() {
    let fields = Arc::new(FakeFields::default());
    let (u, board) = writecase(fields);
    board.carrier.lock().expect("fake carrier").status = Status::InProgress;
    u.edit(
        "uwuwu",
        1,
        TaskPatch {
            depth: Some(Depth::Fast),
            ..TaskPatch::default()
        },
    )
    .await
    .expect("edit depth");
    assert_eq!(
        board.cells.lock().expect("fake board").clone(),
        vec![(1, None, None, None, Some("fast".into()))],
        "глубина пишется тем же портом, что direct на create"
    );
    assert_eq!(
        board.carrier.lock().expect("fake carrier").depth.as_deref(),
        Some("fast")
    );
}

/// #2163: фантомный edit(depth) — громкий отказ по контрольному
/// чтению, перечень называет ключ.
#[tokio::test]
async fn phantom_edit_depth_is_loud() {
    let fields = Arc::new(FakeFields::default());
    let u = writecase_carrier(fields, true, false);
    let err = u
        .edit(
            "uwuwu",
            1,
            TaskPatch {
                depth: Some(Depth::Fast),
                ..Default::default()
            },
        )
        .await
        .expect_err("фантомный edit depth — громкий отказ");
    let text = err.to_string();
    assert!(
        text.contains("mismatched: depth"),
        "перечень несошедших ключей: {text}"
    );
}

#[path = "write/direct_review_tests.rs"]
mod direct_review;

/// #3158: смена глубины на direct-строке проходит (глубина трубу не
/// маршрутизирует) — правка пишется на носитель.
#[tokio::test]
async fn edit_depth_on_direct_row_passes_3158() {
    let fields = Arc::new(FakeFields::default());
    fields
        .stored
        .lock()
        .expect("fake fields")
        .insert(naming::F_DIRECT.into(), "on".into());
    let (u, board) = writecase(fields);
    board.carrier.lock().expect("fake carrier").status = Status::InProgress;
    u.edit(
        "uwuwu",
        1,
        TaskPatch {
            depth: Some(Depth::Fast),
            ..Default::default()
        },
    )
    .await
    .expect("direct + fast — правка проходит (#3158)");
    assert!(
        !board.cells.lock().expect("fake board").is_empty(),
        "правка записана на носитель"
    );
}

/// #2163: пара direct × глубина судится по результирующим значениям —
/// снятие direct вместе с сужением глубины проходит (патч сильнее
/// носителя, принцип #654).
#[tokio::test]
async fn edit_direct_off_with_short_depth_passes() {
    let fields = Arc::new(FakeFields::default());
    fields
        .stored
        .lock()
        .expect("fake fields")
        .insert(naming::F_DIRECT.into(), "on".into());
    let (u, board) = writecase(fields);
    board.carrier.lock().expect("fake carrier").status = Status::InProgress;
    board.carrier.lock().expect("fake carrier").direct = true;
    u.edit(
        "uwuwu",
        1,
        TaskPatch {
            direct: Some(false),
            depth: Some(Depth::Lite),
            ..Default::default()
        },
    )
    .await
    .expect("результирующая пара легальна — правка проходит");
    assert_eq!(
        board.cells.lock().expect("fake board").clone(),
        vec![(1, None, None, Some(false), Some("lite".into()))]
    );
}

/// #2163: отказ по классу Draft и по тест-контуру — тот же гард.
#[tokio::test]
async fn edit_depth_refused_on_draft_and_testing_rows() {
    for (status, needle) in [
        (Status::Draft, "Draft row"),
        (Status::Testing, "testing contour"),
        (Status::ReviewTesting, "testing contour"),
    ] {
        let (u, board) = writecase(Arc::new(FakeFields::default()));
        board.carrier.lock().expect("fake carrier").status = status;
        let err = u
            .edit(
                "uwuwu",
                1,
                TaskPatch {
                    depth: Some(Depth::Fast),
                    ..Default::default()
                },
            )
            .await
            .expect_err("класс/стадия запрещают глубину");
        assert!(err.to_string().contains(needle), "{status:?}: {err}");
        assert!(board.cells.lock().expect("fake board").is_empty());
    }
}

/// task_edit(priority) — тот же порт (#1258).
#[tokio::test]
async fn edit_patches_priority() {
    let fields = Arc::new(FakeFields::default());
    let (u, board) = writecase(fields);
    u.edit(
        "uwuwu",
        1,
        TaskPatch {
            priority: Some("high".into()),
            ..TaskPatch::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        board.cells.lock().expect("fake board").clone(),
        vec![(1, Some("high".into()), None, None, None)],
    );
}

#[tokio::test]
async fn edit_patches_complexity_and_verifies_carrier() {
    let fields = Arc::new(FakeFields::default());
    let (u, board) = writecase(fields);
    u.edit(
        "uwuwu",
        1,
        TaskPatch {
            complexity: Some("high".into()),
            ..TaskPatch::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        board.complexity_cells.lock().expect("fake board").clone(),
        vec![(1, Some("high".into()))]
    );
    assert_eq!(
        board
            .carrier
            .lock()
            .expect("fake carrier")
            .complexity
            .as_deref(),
        Some("high"),
        "контрольное чтение видит записанную сложность"
    );
}

/// TaskPatch с одним automerge непуст — пустой патч не глотается.
#[test]
fn patch_with_automerge_is_not_empty() {
    let p = TaskPatch {
        automerge: Some(true),
        ..TaskPatch::default()
    };
    assert!(!p.is_empty());
}

#[test]
fn patch_is_empty_only_when_no_field_is_set() {
    // дефолтный патч — менять нечего
    assert!(TaskPatch::default().is_empty());
    // каждое заполненное поле в отдельности делает патч непустым
    let cases = [
        TaskPatch {
            status: Some(Status::Todo),
            ..TaskPatch::default()
        },
        TaskPatch {
            branch: Some("work/x".into()),
            ..TaskPatch::default()
        },
        TaskPatch {
            pr: Some("https://example.test/pull/1".into()),
            ..TaskPatch::default()
        },
        TaskPatch {
            priority: Some("high".into()),
            ..TaskPatch::default()
        },
        TaskPatch {
            title: Some("новый тайтл".into()),
            ..TaskPatch::default()
        },
    ];
    for patch in &cases {
        assert!(!patch.is_empty(), "патч с {patch:?} не пуст");
    }
}

#[test]
fn create_body_no_duplicate_h2() {
    // инцидент #1149: агент шлёт тело в канон-форме — скелет не дублируется
    let canon = "## Постановка\n\nТекст.";
    assert_eq!(
        render_create_body(&spec(canon)).expect("рендер"),
        "## Постановка\n\nТекст.\n"
    );
    assert_eq!(
        render_create_body(&spec(canon))
            .expect("рендер")
            .matches("## Постановка")
            .count(),
        1
    );
    // голый текст — скелет добавляется
    assert_eq!(
        render_create_body(&spec("просто текст")).expect("рендер"),
        "## Постановка\n\nпросто текст\n"
    );
    // пустое тело — тайтл как постановка
    assert_eq!(
        render_create_body(&spec("")).expect("рендер"),
        "## Постановка\n\nt\n"
    );
}

#[test]
fn create_body_strips_fm() {
    // инцидент #1151: дример скопировал fm-шапку старого канона —
    // граница вырезает fm независимо от дисциплины агента
    let with_fm = "---\nstatus: Draft\npriority: medium\n---\n## Постановка\n\nТекст.";
    let out = render_create_body(&spec(with_fm)).expect("рендер");
    assert!(!out.contains("status:"), "fm вырезан: {out}");
    assert_eq!(out.matches("## Постановка").count(), 1);
}

#[test]
fn create_body_strips_full_card_header() {
    // #1632: task_create идёт через тот же гард — копия карточки
    // task_get (тайтл-строка + fm) в body_md срезается на границе
    let card_copy = "#1526 t — In Progress\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\n\n## Постановка\n\nТекст.";
    let out = render_create_body(&spec(card_copy)).expect("рендер");
    assert!(!out.contains("--- fm ---"), "шапка вырезана: {out}");
    assert!(!out.contains("#1526"), "тайтл-строка вырезана: {out}");
    assert_eq!(out, "## Постановка\n\nТекст.\n");
}

#[test]
fn create_body_strips_task_get_header_without_trailing_newline() {
    let header = "--- fm ---\nbranch: x\npr: y\nautomerge: true\ndirect: false\nfact_track: false\ntype: feature\nbody_hash: h\nbody_bytes: 66";
    let out = render_create_body(&spec(header)).expect("рендер");
    assert!(
        !out.contains("body_bytes"),
        "остаток шапки не становится телом: {out}"
    );
}

/// task_create: CRLF-копия карточки в body даёт чистое тело новой
/// задачи — тот же гард на втором входе записи.
#[test]
fn create_body_strips_crlf_card_header() {
    let card = "#1526 t — In Progress\r\n\r\n--- fm ---\r\nbranch: b\r\npr: —\r\nautomerge: true\r\ndirect: false\r\nfact_track: false\r\ntype: bug\r\nbody_hash: h\r\n\r\n## Постановка\r\nТекст.";
    let out = render_create_body(&spec(card)).expect("рендер");
    assert_eq!(out, "## Постановка\r\nТекст.\n", "тело без шапки: {out}");
}

/// Дисплей-шапка task_get срезается на границе записи (fm-стек
/// инцидента #1331: агент копирует вывод task_get назад в task_body).
/// Все семь форм рендера — актуальная (#2373, 11 ключей со
/// statement/result_bytes) и легаси (#2163 depth-9, #1689..#2163
/// fact_track-9, #1604+#1631 без complexity, #1631.., #1271.., до #1271).
#[test]
fn task_get_display_header_is_stripped() {
    // актуальный рендер (#2373): 11 ключей, result_bytes последним
    let md_cur = "--- fm ---\nbranch: work/task-2373\npr: —\nautomerge: true\ndirect: false\ndepth: full\ncomplexity: regular\ntype: refactoring\nbody_hash: 9de430c691c92328\nbody_bytes: 36\nstatement_bytes: 30\nresult_bytes: 0\n\n## Постановка\nтекст";
    assert_eq!(strip_task_get_header(md_cur), "## Постановка\nтекст");
    // легаси #2163..#2373: depth + complexity, без statement/result
    let md_depth9 = "--- fm ---\nbranch: work/task-2163\npr: —\nautomerge: true\ndirect: false\ndepth: full\ncomplexity: regular\ntype: feature\nbody_hash: 9de430c691c92328\nbody_bytes: 36\n\n## Постановка\nтекст";
    assert_eq!(strip_task_get_header(md_depth9), "## Постановка\nтекст");
    // легаси #1689..#2163: fact_track + complexity, без depth
    let md_ft9 = "--- fm ---\nbranch: work/task-1689\npr: —\nautomerge: true\ndirect: false\nfact_track: full\ncomplexity: regular\ntype: bug\nbody_hash: 9de430c691c92328\nbody_bytes: 36\n\n## Постановка\nтекст";
    assert_eq!(strip_task_get_header(md_ft9), "## Постановка\nтекст");
    // рендер (#1604+#1631): 8 ключей, body_bytes последним
    let md = "--- fm ---\nbranch: work/task-1604\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: 9de430c691c92328\nbody_bytes: 36\n\n## Постановка\nтекст";
    assert_eq!(strip_task_get_header(md), "## Постановка\nтекст");
    // легаси #1631..#1604: 7 ключей, fact_track без body_bytes
    let md_legacy7 = "--- fm ---\nbranch: work/task-1331\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: —\nbody_hash: 9de430c691c92328\n\n## Постановка\nтекст";
    assert_eq!(strip_task_get_header(md_legacy7), "## Постановка\nтекст");
    // легаси #1271..#1631: 6 ключей, без fact_track/body_bytes
    let md_legacy6 = "--- fm ---\nbranch: x\npr: —\nautomerge: true\ndirect: false\ntype: bug\nbody_hash: h\n\n## Т";
    assert_eq!(strip_task_get_header(md_legacy6), "## Т");
    // легаси до #1271: 5 ключей, без type
    let md_legacy5 = "--- fm ---\nbranch: work/task-1331\npr: —\nautomerge: true\ndirect: false\nbody_hash: 9de430c691c92328\n\n## Постановка\nтекст";
    assert_eq!(strip_task_get_header(md_legacy5), "## Постановка\nтекст");
}

/// fm-стек из чистых fm-блоков, без тайтл-строк (#1331): форма A
/// тоже применяется циклически — срезаются все слои, не только
/// первый.
#[test]
fn task_get_stacked_fm_blocks_are_stripped() {
    let fm = "--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\n\n";
    let md = format!("{fm}{fm}## Постановка\nтело");
    assert_eq!(strip_task_get_header(&md), "## Постановка\nтело");
}

/// Полная копия карточки (#1632): тайтл-строка рендера + пустая
/// строка + fm-блок — срезается целиком, на носителе тело.
#[test]
fn task_get_full_card_copy_is_stripped() {
    let md = "#1526 Bug: гардин молчит — In Progress\n\n--- fm ---\nbranch: work/task-1526\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: 9de430c691c92328\n\n## Постановка\nтекст";
    assert_eq!(strip_task_get_header(md), "## Постановка\nтекст");
}

/// Полная копия карточки без тела — срезается в пустоту (пустой
/// эффективный контент → отказ #1572 на границе записи).
#[test]
fn task_get_full_card_without_body_strips_to_empty() {
    let md = "#1526 t — In Progress\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\n\n";
    assert_eq!(strip_task_get_header(md), "");
}

/// fm-стек (#1331): подряд идущие шапки карточек срезаются все.
#[test]
fn task_get_stacked_card_headers_are_stripped() {
    let layer = |title: &str| {
        format!(
            "{title}\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: \
             false\nfact_track: false\ntype: bug\nbody_hash: h\n\n"
        )
    };
    let md = format!(
        "{}{}{}## Постановка\nтело",
        layer("#1 t — In Progress"),
        layer("#2 t — Design"),
        layer("#3 t — Todo"),
    );
    assert_eq!(strip_task_get_header(&md), "## Постановка\nтело");
}

/// Смешанный стек: внешний слой легаси-7 (fact_track без
/// body_bytes) + внутренний легаси-6 (без fact_track) — срезаются
/// ОБА: легаси-наборы приземлились с #506 (#1604 в мастере), страж
/// границы перевёрнут (решение 6 плана #1632). Актуальная
/// восьмиключевая форма — в пинах ниже.
#[test]
fn task_get_stacked_mixed_render_and_legacy_layers_are_stripped() {
    let fresh = "#1 t — In Progress\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\n\n";
    let legacy = "#2 t — Todo\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\ntype: bug\nbody_hash: h\n\n";
    let md = format!("{fresh}{legacy}## Тело");
    assert_eq!(strip_task_get_header(&md), "## Тело");
}

/// Карточка актуального рендера (#2163): девять ключей, `body_bytes`
/// последним, `depth` на месте `fact_track`.
fn card_copy_current(title: &str) -> String {
    format!(
        "{title}\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: \
         false\ndepth: full\ncomplexity: regular\ntype: bug\nbody_hash: h\nbody_bytes: 42\n\n## Постановка\nтекст"
    )
}

/// Карточка поколения #1689..#2163 — `fact_track` + `complexity`.
/// Поколение живое: сессии, заспавненные до деплоя, цитируют такие
/// карточки, и правка тела по ним обязана срезаться молча.
fn card_copy_previous(title: &str) -> String {
    format!(
        "{title}\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: \
         false\nfact_track: false\ncomplexity: regular\ntype: bug\nbody_hash: h\nbody_bytes: 42\n\n## Постановка\nтекст"
    )
}

#[test]
fn task_get_fresh_render_card_copy_is_stripped() {
    let md = card_copy_current("#1632 t — In Progress");
    assert_eq!(strip_task_get_header(&md), "## Постановка\nтекст");
}

/// Карточка предыдущего поколения (с `fact_track`) — под отдельным
/// пином: зеркало рендера обязано срезать каждое поколение, а не
/// только актуальное.
#[test]
fn task_get_previous_render_with_fact_track_is_stripped() {
    let md = card_copy_previous("#1689 t — In Progress");
    assert_eq!(strip_task_get_header(&md), "## Постановка\nтекст");
}

/// Прежний рендер (8 ключей, без complexity) остаётся читаемым:
/// карточки, скопированные до #1689, не уезжают телом.
#[test]
fn task_get_previous_render_still_strips_as_legacy() {
    let md = "#1526 t — In Progress\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\nbody_bytes: 42\n\n## Постановка\nтекст";
    assert_eq!(strip_task_get_header(md), "## Постановка\nтекст");
}

/// Терминатор «конец входа» (#1604) в форме B: шапка актуального
/// рендера без хвостового переноса срезается в пустоту — на границе
/// записи это отказ #1572.
#[test]
fn task_get_fresh_render_card_without_newline_strips_to_empty() {
    let md = "#1632 t — In Progress\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\ndepth: full\ncomplexity: regular\ntype: bug\nbody_hash: h\nbody_bytes: 42";
    assert_eq!(strip_task_get_header(md), "");
}

/// Стек: внешний слой актуального рендера (8 ключей) + внутренний
/// легаси-6 — срез циклом, на носителе тело.
#[test]
fn task_get_stacked_fresh_render_and_legacy_layers_are_stripped() {
    let fresh = "#1 t — In Progress\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\nbody_bytes: 42\n\n";
    let legacy = "#2 t — Todo\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\ntype: bug\nbody_hash: h\n\n";
    let md = format!("{fresh}{legacy}## Тело");
    assert_eq!(strip_task_get_header(&md), "## Тело");
}

/// Шапка без хвостового переноса срезается: терминатор последнего
/// ключа — конец входа (#1604), дельта приземлилась с #506.
#[test]
fn task_get_header_without_trailing_newline_is_stripped() {
    let md = "--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h";
    assert_eq!(strip_task_get_header(md), "");
}

/// Карточка рендера с заданной тайтл-строкой и валидным fm-блоком:
/// всё, кроме самой тайтл-строки, удовлетворяет форме B — падение
/// теста однозначно называет сломанный барьер тайтла.
fn card_copy_with_title(title: &str) -> String {
    format!(
        "{title}\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: \
         false\nfact_track: false\ntype: bug\nbody_hash: h\n\n## Постановка\nтекст"
    )
}

/// fm-блока за тайтлом нет — не карточка, вход цел.
#[test]
fn task_get_title_without_fm_block_is_kept() {
    let md = "#1526 t — In Progress\n\n## Постановка\nтекст";
    assert_eq!(strip_task_get_header(md), md);
}

/// Пустой строки перед fm нет — не карточка, вход цел.
#[test]
fn task_get_title_without_blank_line_before_fm_is_kept() {
    let md = "#1526 t — In Progress\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\n\nтекст";
    assert_eq!(strip_task_get_header(md), md);
}

/// CRLF-карточка (#1637): тот же слой шапки срезается с обоими
/// переносами; байты тела (здесь CRLF) не меняются.
#[test]
fn task_get_crlf_card_header_is_stripped() {
    let md = "#1526 t — In Progress\r\n\r\n--- fm ---\r\nbranch: b\r\npr: —\r\nautomerge: true\r\ndirect: false\r\nfact_track: false\r\ntype: bug\r\nbody_hash: h\r\n\r\n## Постановка\r\nтекст";
    assert_eq!(strip_task_get_header(md), "## Постановка\r\nтекст");
}

/// Все четыре набора ключей рендера срезаются и в CRLF-форме.
#[test]
fn task_get_crlf_display_header_variants_are_stripped() {
    let as_crlf = |md: &str| md.replace('\n', "\r\n");
    let fresh = "--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\nbody_bytes: 42\n\n## Тело";
    let legacy7 = "--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\n\n## Тело";
    let legacy6 = "--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\ntype: bug\nbody_hash: h\n\n## Тело";
    let legacy5 =
        "--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nbody_hash: h\n\n## Тело";
    for md in [fresh, legacy7, legacy6, legacy5] {
        let crlf = as_crlf(md);
        assert_eq!(strip_task_get_header(&crlf), "## Тело", "форма: {crlf}");
    }
}

/// Терминатор конца входа работает и в CRLF: последний ключ без
/// переноса срезает шапку целиком.
#[test]
fn task_get_crlf_header_without_trailing_newline_strips_to_empty() {
    let md = "#1637 t — In Progress\r\n\r\n--- fm ---\r\nbranch: b\r\npr: —\r\nautomerge: true\r\ndirect: false\r\nfact_track: false\r\ntype: bug\r\nbody_hash: h\r\nbody_bytes: 42";
    assert_eq!(strip_task_get_header(md), "");
}

/// Одна политика хвоста для LF и CRLF: все ведущие пустые строки
/// после последнего ключа снимаются, паритет с живым кодом.
#[test]
fn task_get_blank_tail_lines_are_stripped_in_both_line_endings() {
    let lf = "--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\n\n\n\n## Тело";
    let crlf = lf.replace('\n', "\r\n");
    assert_eq!(strip_task_get_header(lf), "## Тело");
    assert_eq!(strip_task_get_header(&crlf), "## Тело");
}

/// CRLF-стек: актуальный слой и легаси-слой срезаются оба.
#[test]
fn task_get_crlf_mixed_stack_is_stripped() {
    let fresh = "#1 t — In Progress\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\nbody_bytes: 42\n\n";
    let legacy = "#2 t — Todo\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\ntype: bug\nbody_hash: h\n\n";
    let md = format!("{fresh}{legacy}## Тело").replace('\n', "\r\n");
    assert_eq!(strip_task_get_header(&md), "## Тело");
}

/// CRLF-близнецы LF-барьеров: без пустой строки, не-рендер-тайтл и
/// fm в середине текста не трогаются.
#[test]
fn task_get_crlf_barriers_are_kept() {
    let no_blank = "#1526 t — In Progress\r\n--- fm ---\r\nbranch: b\r\npr: —\r\nautomerge: true\r\ndirect: false\r\nfact_track: false\r\ntype: bug\r\nbody_hash: h\r\n\r\nтекст";
    assert_eq!(strip_task_get_header(no_blank), no_blank);
    let not_title = "## Постановка\r\n\r\n--- fm ---\r\nbranch: b\r\npr: —\r\nautomerge: true\r\ndirect: false\r\nfact_track: false\r\ntype: bug\r\nbody_hash: h\r\n\r\nтекст";
    assert_eq!(strip_task_get_header(not_title), not_title);
    let in_middle = "## Секция\r\n\r\n--- fm ---\r\nbranch: x\r\npr: y\r\nautomerge: true\r\ndirect: false\r\nfact_track: false\r\ntype: —\r\nbody_hash: h\r\n\r\nтекст";
    assert_eq!(strip_task_get_header(in_middle), in_middle);
}

/// Тестер #1637 (Low код-ревью): CRLF-близнецы барьеров «тайтл без
/// fm-блока» и не-рендер-тайтла (нет `#` / нет разделителя статуса)
/// не срезаются — путь, где тайтл и пустая строка проходят, а срез
/// останавливается на маркере, оставался без пина.
#[test]
fn task_get_crlf_title_barriers_are_kept() {
    let no_fm = "#1526 t — In Progress\r\n\r\n## Постановка\r\nтекст";
    assert_eq!(strip_task_get_header(no_fm), no_fm);
    for title in ["1526 t — In Progress", "#1526 t In Progress"] {
        let md = card_copy_with_title(title).replace('\n', "\r\n");
        assert_eq!(
            strip_task_get_header(md.as_str()),
            md.as_str(),
            "тайтл: {title}"
        );
    }
}

/// Тестер #1637 (Low код-ревью): форма A без хвостового переноса
/// срезается и в CRLF — паритет с LF-пином для всех четырёх наборов.
#[test]
fn task_get_crlf_form_a_without_trailing_newline_strips_to_empty() {
    let h8 = "--- fm ---\r\nbranch: x\r\npr: y\r\nautomerge: true\r\ndirect: false\r\nfact_track: false\r\ntype: feature\r\nbody_hash: h\r\nbody_bytes: 66";
    let h7 = "--- fm ---\r\nbranch: x\r\npr: y\r\nautomerge: true\r\ndirect: false\r\nfact_track: false\r\ntype: bug\r\nbody_hash: h";
    let h6 = "--- fm ---\r\nbranch: x\r\npr: y\r\nautomerge: true\r\ndirect: false\r\ntype: bug\r\nbody_hash: h";
    let h5 = "--- fm ---\r\nbranch: x\r\npr: y\r\nautomerge: true\r\ndirect: false\r\nbody_hash: h";
    for md in [h8, h7, h6, h5] {
        assert_eq!(strip_task_get_header(md), "", "форма: {md}");
    }
}

/// Тестер #1637 (Low код-ревью): переносы строк в шапке независимы —
/// смешанный LF/CRLF-слой срезается, байты тела не меняются.
#[test]
fn task_get_mixed_line_endings_header_is_stripped() {
    let md = "#1526 t — In Progress\r\n\n--- fm ---\r\nbranch: b\npr: —\r\nautomerge: true\ndirect: false\r\nfact_track: false\ntype: bug\r\nbody_hash: h\n\n## Постановка\r\nтекст\n";
    assert_eq!(strip_task_get_header(md), "## Постановка\r\nтекст\n");
}

/// «Тайтл» не рендер-формы (## Постановка) — вход цел.
#[test]
fn task_get_non_render_title_is_kept() {
    let md = "## Постановка\n\n--- fm ---\nbranch: b\npr: —\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h\n\nтекст";
    assert_eq!(strip_task_get_header(md), md);
}

/// Барьер решётки: тайтл без `#` — не рендер; вход цел.
#[test]
fn task_get_title_without_hash_is_kept() {
    let md = card_copy_with_title("1526 t — In Progress");
    assert_eq!(strip_task_get_header(md.as_str()), md.as_str());
}

/// Барьер « — »: тайтл без разделителя статуса — не рендер.
#[test]
fn task_get_title_without_dash_separator_is_kept() {
    let md = card_copy_with_title("#1526 t In Progress");
    assert_eq!(strip_task_get_header(md.as_str()), md.as_str());
}

/// Барьер цифр: тайтл без номера — не рендер.
#[test]
fn task_get_title_without_digits_is_kept() {
    let md = card_copy_with_title("# — In Progress");
    assert_eq!(strip_task_get_header(md.as_str()), md.as_str());
}

/// Барьер пробела после номера: `#1526t` — не рендер.
#[test]
fn task_get_title_without_space_after_digits_is_kept() {
    let md = card_copy_with_title("#1526t — In Progress");
    assert_eq!(strip_task_get_header(md.as_str()), md.as_str());
}

#[test]
fn task_get_header_in_middle_is_kept() {
    let md =
        "## Секция\n\n--- fm ---\nbranch: x\npr: y\nautomerge: true\ndirect: false\nfact_track: false\ntype: —\nbody_hash: h\n\nтекст";
    assert_eq!(
        strip_task_get_header(md),
        md,
        "«шапка» в середине тела — не наша граница"
    );
}

#[test]
fn task_get_header_only_without_trailing_newline_strips_to_empty() {
    let h8 = "--- fm ---\nbranch: x\npr: y\nautomerge: true\ndirect: false\nfact_track: false\ntype: feature\nbody_hash: h\nbody_bytes: 66";
    assert_eq!(strip_task_get_header(h8), "");
    let h7 = "--- fm ---\nbranch: x\npr: y\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nbody_hash: h";
    assert_eq!(strip_task_get_header(h7), "");
    let h6 =
        "--- fm ---\nbranch: x\npr: y\nautomerge: true\ndirect: false\ntype: bug\nbody_hash: h";
    assert_eq!(strip_task_get_header(h6), "");
    let h5 = "--- fm ---\nbranch: x\npr: y\nautomerge: true\ndirect: false\nbody_hash: h";
    assert_eq!(strip_task_get_header(h5), "");
}

#[test]
fn task_get_header_partial_or_foreign_is_kept() {
    // неполный набор ключей — не рендер task_get
    let md = "--- fm ---\nbranch: x\npr: y\n\n## Тело";
    assert_eq!(strip_task_get_header(md), md);
    // посторонняя строка в «шапке» — не трогаем
    let md2 = "--- fm ---\nbranch: x\nслучайная строка\nautomerge: true\nbody_hash: h\n\n## Т";
    assert_eq!(strip_task_get_header(md2), md2);
    // валидный fm старого канона — это fm_lite, не дисплей-шапка
    let md3 = "---\ntitle: x\n---\nтекст";
    assert_eq!(strip_task_get_header(md3), md3);
    // лишний посторонний ключ в наборе — не рендер (актуальная
    // 8-ключевая форма с чужой строкой между type и body_hash)
    let md4 = "--- fm ---\nbranch: x\npr: y\nautomerge: true\ndirect: false\nfact_track: false\ntype: bug\nслучайная строка\nbody_hash: h\nbody_bytes: 1\n\n## Т";
    assert_eq!(strip_task_get_header(md4), md4);
}

// --- Честные квитанции: контрольное чтение носителя (#1331) ---

/// Красный класс инцидента #1331: мутация отвечает успехом, носитель
/// не меняется — task_body обязан отказывать громко, а не рапортовать
/// квитанцию о недоставленном теле.
#[tokio::test]
async fn phantom_body_write_is_loud() {
    let u = writecase_carrier(Arc::new(FakeFields::default()), true, false);
    let err = u
        .set_body(
            "uwuwu",
            1,
            BodyWrite {
                body: Some("## Новое тело\n"),
                confirm: false,
            },
        )
        .await
        .expect_err("фантомная запись тела — громкий отказ");
    assert!(
        err.to_string().contains("was not confirmed"),
        "текст отказа: {err}"
    );
    assert!(
        !err.to_string().contains("GitHub"),
        "отказ не называет GitHub — носитель PostgreSQL (#2706): {err}"
    );
}

/// Коммент: пост «принят» с id, лента носителя его не содержит — громко.
#[tokio::test]
async fn phantom_comment_is_loud() {
    let u = writecase_carrier(Arc::new(FakeFields::default()), true, false);
    let err = u
        .comment(1, "probe-1331", None)
        .await
        .expect_err("фантомный коммент — громкий отказ");
    assert!(
        err.to_string().contains("was not confirmed"),
        "текст отказа: {err}"
    );
}

/// edit с полями: ветка записана, носитель её не видит — громко.
/// Пин на вычисленный перечень («не сошлись: ветка») — регресс к
/// статичному тексту без контрольного перечитывания ловится здесь
/// (раунд 2 ревью #1331: вербикт-подстроки — живая практика репо).
#[tokio::test]
async fn phantom_edit_fields_are_loud() {
    let u = writecase_carrier(Arc::new(FakeFields::default()), true, false);
    let err = u
        .edit(
            "uwuwu",
            1,
            TaskPatch {
                branch: Some("work/task-1".into()),
                ..Default::default()
            },
        )
        .await
        .expect_err("фантомный edit — громкий отказ");
    let text = err.to_string();
    assert!(text.contains("was not confirmed"), "текст отказа: {text}");
    assert!(
        text.contains("mismatched: branch"),
        "перечень несошедших ключей вычислен, не статичен: {text}"
    );
}

/// rename: тайтл записан, носитель отдаёт старый — громко (находка
/// Common ревью плана: rename в скоупе честных квитанций).
#[tokio::test]
async fn phantom_rename_is_loud() {
    let u = writecase_carrier(Arc::new(FakeFields::default()), true, false);
    let err = u
        .edit(
            "uwuwu",
            1,
            TaskPatch {
                title: Some("новый тайтл".into()),
                ..Default::default()
            },
        )
        .await
        .expect_err("фантомный rename — громкий отказ");
    assert!(
        err.to_string().contains("was not confirmed"),
        "текст отказа: {err}"
    );
}

/// Blind-ветка (ADR-093): носитель не читается — успех с непроверенной
/// квитанцией от отправленного тела; ретрай мутации не навязывается.
#[tokio::test]
async fn blind_body_warns_and_reports_sent_body() {
    let u = writecase_carrier(Arc::new(FakeFields::default()), false, true);
    let r = u
        .set_body(
            "uwuwu",
            1,
            BodyWrite {
                body: Some("## Тело\n"),
                confirm: false,
            },
        )
        .await
        .unwrap();
    assert!(!r.verified, "непроверенная квитанция");
    assert_eq!(r.body_hash, md_section::body_hash("## Тело\n"));
    assert_eq!(r.body_size, "## Тело\n".len());
}

/// Честный носитель: квитанция от прочитанного с носителя.
#[tokio::test]
async fn honest_body_receipt_carries_carrier_body() {
    let u = writecase_carrier(Arc::new(FakeFields::default()), false, false);
    let r = u
        .set_body(
            "uwuwu",
            1,
            BodyWrite {
                body: Some("## Тело\n"),
                confirm: false,
            },
        )
        .await
        .unwrap();
    assert!(r.verified, "квитанция с контрольным чтением");
    assert_eq!(r.body_hash, md_section::body_hash("## Тело\n"));
}

/// Тело, которое прод-носитель PostgreSQL отдаёт после записи (#2706):
/// `N(body) = compose_body(split_body(body))`.
fn prod_normalized(body: &str) -> String {
    let (statement, result) = uwuwu_domain::split_body(body);
    uwuwu_domain::compose_body(&statement, &result)
}

/// Запись на прод-имитирующем носителе: квитанция Verified от
/// прочитанного (нормализованного) тела, а не ложный Stale (#2706).
async fn prod_carrier_write_is_verified(input: &str) {
    let expected = prod_normalized(input);
    assert_ne!(
        expected, input,
        "пин обязан попадать в класс N(x) != x, иначе он не красный"
    );
    let u = writecase_prod_carrier(Arc::new(FakeFields::default()), false);
    let r = u
        .set_body(
            "uwuwu",
            1,
            BodyWrite {
                body: Some(input),
                confirm: false,
            },
        )
        .await
        .expect("прод-носитель отдал N(clean) — запись подтверждена");
    assert!(r.verified, "квитанция с контрольным чтением");
    assert_eq!(
        r.body_hash,
        md_section::body_hash(&expected),
        "квитанция — от прочитанного тела (как покажет следующий task_get)"
    );
    assert_eq!(r.body_size, expected.len());
}

/// Инстанция foilcap #2700 (#2706, класс 2): «## Итог» первой секцией,
/// без пустой строки после заголовка — прод-носитель её вставляет.
#[tokio::test]
async fn prod_carrier_itog_without_blank_line_is_verified() {
    prod_carrier_write_is_verified("## Итог\nтекст итога\n\n## Постановка\n\nтекст постановки\n")
        .await;
}

/// Класс целиком (#2706, класс 1): «## Итог» в середине тела —
/// прод-носитель переносит итог наверх.
#[tokio::test]
async fn prod_carrier_itog_in_middle_is_verified() {
    prod_carrier_write_is_verified(
        "## Постановка\n\nтекст постановки\n\n## Итог\n\nтекст итога\n\n## Проверка\n\nтекст проверки\n",
    )
    .await;
}

/// CRLF-вариант инстанса (#2706, класс 5): при наличии итога
/// `lines()` в split_body теряет `\r`, compose отдаёт LF.
#[tokio::test]
async fn prod_carrier_crlf_itog_is_verified() {
    prod_carrier_write_is_verified(
        "## Итог\r\nтекст итога\r\n\r\n## Постановка\r\n\r\nтекст постановки\r\n",
    )
    .await;
}

/// Фантом на прод-имитирующем носителе остаётся громким Stale (#2706):
/// предикат принимает только `clean` и `N(clean)`, чужое тело — отказ.
#[tokio::test]
async fn phantom_on_prod_carrier_is_loud() {
    let u = writecase_prod_carrier(Arc::new(FakeFields::default()), true);
    let err = u
        .set_body(
            "uwuwu",
            1,
            BodyWrite {
                body: Some("## Итог\nтекст итога\n\n## Постановка\n\nтекст\n"),
                confirm: false,
            },
        )
        .await
        .expect_err("фантом на прод-носителе — громкий отказ");
    assert!(
        err.to_string().contains("was not confirmed"),
        "текст отказа: {err}"
    );
    assert!(
        !err.to_string().contains("GitHub"),
        "отказ не называет GitHub (#2706): {err}"
    );
}

/// Классы 3+4 плана (#2706): содержимое итога обрезается по краям,
/// хвостовые пробелы заголовка «## Итог» теряются — прод-носитель
/// отдаёт N(clean), запись подтверждена, квитанция от прочитанного.
#[tokio::test]
async fn prod_carrier_itog_trimmed_and_heading_spaces_is_verified() {
    prod_carrier_write_is_verified(
        "## Итог   \n\n  текст итога  \n\n## Постановка\n\nтекст постановки\n",
    )
    .await;
}

/// Класс 6 плана (#2706): пустая секция итога при непустой постановке
/// исчезает вместе с заголовком на прод-носителе.
#[tokio::test]
async fn prod_carrier_empty_itog_is_verified() {
    prod_carrier_write_is_verified("## Итог\n\n## Постановка\n\nтекст постановки\n").await;
}

/// Класс 7 плана (#2706): тело только из итога получает ровно один
/// завершающий перевод строки на прод-носителе.
#[tokio::test]
async fn prod_carrier_only_itog_trailing_newline_is_verified() {
    prod_carrier_write_is_verified("## Итог\n\nтекст итога").await;
}

/// Секционный путь на прод-носителе (#2706): `set_body_section`
/// идёт через тот же `deliver_body`; контент итога с краевыми пустыми
/// строками даёт неканоническое полное тело — квитанция Verified
/// от прочитанного (нормализованного) носителем тела.
#[tokio::test]
async fn prod_carrier_section_edit_is_verified() {
    let (u, board) = writecase_prod_carrier_board(Arc::new(FakeFields::default()));
    let seed = "## Итог\n\nстарый итог\n\n## Постановка\n\nтекст постановки\n";
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(seed),
            confirm: false,
        },
    )
    .await
    .expect("seed на прод-носителе");
    let stored = board
        .read_issue("Задачи uwuwu", 1)
        .await
        .expect("чтение seed")
        .body;
    let base_hash = md_section::body_hash(&stored);
    let r = u
        .set_body_section(
            "uwuwu",
            1,
            SectionWrite {
                section: "Итог",
                content: Some("\n\nновый итог\n\n"),
                base_hash: &base_hash,
                confirm: false,
            },
        )
        .await
        .expect("секционная запись на прод-носителе подтверждена");
    assert!(r.verified, "квитанция с контрольным чтением");
    let after = board
        .read_issue("Задачи uwuwu", 1)
        .await
        .expect("чтение после секции")
        .body;
    assert!(after.contains("новый итог"), "секция записана: {after}");
    assert_eq!(
        r.body_hash,
        md_section::body_hash(&after),
        "квитанция — от прочитанного тела"
    );
    assert_eq!(r.body_size, after.len());
}

/// Честный носитель: коммент найден в ленте — успех.
#[tokio::test]
async fn honest_comment_is_verified() {
    let u = writecase_carrier(Arc::new(FakeFields::default()), false, false);
    u.comment(1, "текст", None)
        .await
        .expect("доставленный коммент");
}

// ==== общий предикат ленты: гард парности и срез не расходятся (#2156 Low) ====

#[test]
fn comments_tail_predicate_agrees_with_strip() {
    let marker = "--- comments (latest 1 of 1) ---";
    let without = format!("## П\n\n{marker}\n```\nнезакрытый фенс\n");
    assert_eq!(
        strip_comments_tail(&without),
        without,
        "маркер без записей остаётся телом"
    );
    let lines: Vec<&str> = without.lines().collect();
    assert!(!comments_tail_starts_at(&lines, 2, false));

    let with = format!("## П\n\n{marker}\n---\n2026-11-24T04:59:18Z\nкоммент\n");
    let lines: Vec<&str> = with.lines().collect();
    assert!(comments_tail_starts_at(&lines, 2, false));
    assert!(
        !strip_comments_tail(&with).contains("latest"),
        "распознанная лента срезается"
    );
}

// ==== гарды write-path тел (#1572) — кромки юнит-уровня ====

/// Порог сжатия: новое < 70% старого — отказ; ровно на пороге —
/// запись (граница зафиксирована, целочисленная арифметика).
#[test]
fn shrink_threshold_boundary_is_pinned() {
    assert!(!radical_shrink(1000, 700), "ровно 70% — не сжатие");
    assert!(radical_shrink(1000, 699), "байт за порогом — сжатие");
    assert!(radical_shrink(1024, 716), "секция: 716/1024 за порогом");
    assert!(!radical_shrink(1024, 717), "секция: 717/1024 в норме");
}

/// Красный тест #2624 (профиль #2522: ~21 КБ → ~2105 байт своим
/// парсингом): полная запись радикально меньшего тела без confirm
/// обязана отказать до записи (UC-1). До фикса гарда на полном пути
/// нет — запись приземляется, тест краснеет.
#[tokio::test]
async fn full_body_radical_shrink_refuses_before_write_2624() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let fat = format!(
        "## Постановка\n{}\n\n## Сценарий\n{}\n\n## Решение\n{}\n",
        "p".repeat(7000),
        "s".repeat(7000),
        "r".repeat(7000)
    );
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(&fat),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let was = board
        .read_issue("Задачи uwuwu", 1)
        .await
        .unwrap()
        .body
        .len();
    let cut = "x".repeat(2105);
    let err = u
        .set_body(
            "uwuwu",
            1,
            BodyWrite {
                body: Some(&cut),
                confirm: false,
            },
        )
        .await
        .expect_err("радикальный срез полной записью — отказ до записи");
    let text = err.to_string();
    assert!(text.contains("radical shrink"), "природа отказа: {text}");
    assert!(
        text.contains(&format!("{was} → {} bytes", cut.len())),
        "длины было→стало от фактической меры носителя: {text}"
    );
    assert!(text.contains("confirm: true"), "рецепт: {text}");
    assert!(
        text.contains("full body write"),
        "отказ называет полную запись, не секцию: {text}"
    );
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert_eq!(stored.len(), was, "носитель неизменен после отказа");
    // осознанное сокращение — повтор с confirm проходит и помечен
    let receipt = u
        .set_body(
            "uwuwu",
            1,
            BodyWrite {
                body: Some(&cut),
                confirm: true,
            },
        )
        .await
        .unwrap();
    assert!(receipt.confirmed, "квитанция помечает confirm");
    assert_eq!(receipt.body_size, cut.len());
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert_eq!(
        stored.len(),
        cut.len(),
        "осознанное сокращение приземлилось"
    );
}

/// Граница плеча полного пути (#2624): ровно 70% проходит без confirm,
/// байт ниже порога — отказ. Меряемые длины — фактическая длина
/// носителя/`clean`, не литералы наполнителя.
#[tokio::test]
async fn full_body_shrink_boundary_passes_at_seventy_percent_2624() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let seed = "x".repeat(1000);
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(&seed),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let was = board
        .read_issue("Задачи uwuwu", 1)
        .await
        .unwrap()
        .body
        .len();
    assert_eq!(was, 1000, "фикстура: носитель ровно 1000 байт");
    let at_floor = "y".repeat(was * 7 / 10);
    let receipt = u
        .set_body(
            "uwuwu",
            1,
            BodyWrite {
                body: Some(&at_floor),
                confirm: false,
            },
        )
        .await
        .expect("ровно 70% — не сжатие, проходит без confirm");
    assert!(
        !receipt.confirmed,
        "плечо не сработало — confirm не помечен"
    );
    // вернуться к полному носителю (рост — без гарда), затем байт ниже
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(&seed),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let below = "z".repeat(was * 7 / 10 - 1);
    let err = u
        .set_body(
            "uwuwu",
            1,
            BodyWrite {
                body: Some(&below),
                confirm: false,
            },
        )
        .await
        .expect_err("байт ниже 70% — отказ");
    assert!(
        err.to_string().contains("radical shrink"),
        "природа отказа: {err}"
    );
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert_eq!(stored.len(), was, "носитель неизменен после отказа");
}

/// Явная очистка полного пути — осознанный акт мимо гарда (#2624,
/// паритет с секционной очисткой): без confirm, квитанция без пометки.
#[tokio::test]
async fn full_body_explicit_clear_bypasses_shrink_guard_2624() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let fat = "x".repeat(5000);
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(&fat),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let receipt = u
        .set_body(
            "uwuwu",
            1,
            BodyWrite {
                body: Some(""),
                confirm: false,
            },
        )
        .await
        .expect("явная очистка без confirm");
    assert!(!receipt.confirmed, "гард очистку не судил");
    assert_eq!(receipt.body_size, 0);
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert!(stored.is_empty(), "носитель очищен: {stored:?}");
}

/// Мера «стало» полного пути — эффективный `clean` после стрипа
/// обёрток, не сырой вход (#2624): вход с длинной скопированной
/// шапкой карточки и крошечным остатком обязан отказать с цифрами
/// по clean — срез, который делает сам серверный стрип, считается
/// срезом. Сырая длина входа тут >70% носителя: меряй гард сырьё —
/// запись прошла бы.
#[tokio::test]
async fn full_body_shrink_measures_clean_after_card_strip_2624() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let fat = "x".repeat(5000);
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(&fat),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let residual = "y".repeat(50);
    let wrapped = format!(
        "--- fm ---\nbranch: {}\npr: https://example.invalid/pr\n\
         automerge: true\ndirect: false\ndepth: full\ncomplexity: regular\n\
         type: bug\nbody_hash: h\nbody_bytes: 99999\nstatement_bytes: 1\n\
         result_bytes: 1\n\n{residual}",
        "b".repeat(4000)
    );
    assert!(
        wrapped.len() * 10 >= fat.len() * 7,
        "фикстура разделяет меры: сырьё ({}) не ниже плеча носителя ({})",
        wrapped.len(),
        fat.len()
    );
    let err = u
        .set_body(
            "uwuwu",
            1,
            BodyWrite {
                body: Some(&wrapped),
                confirm: false,
            },
        )
        .await
        .expect_err("срез по clean — отказ до записи");
    let text = err.to_string();
    assert!(text.contains("radical shrink"), "природа отказа: {text}");
    assert!(
        text.contains(&format!("{} → {} bytes", fat.len(), residual.len())),
        "цифры по clean, не по сырью: {text}"
    );
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert_eq!(stored.len(), fat.len(), "носитель неизменен после отказа");
}

/// Захват warn-событий слепоты гарда (#2624, Low-фикс ревью): слепота
/// полного пути обязана оставить громкий след `write.shrink_guard_blind`,
/// даже когда доставка уходит в Blind-ветку.
#[derive(Default, Clone)]
struct BlindShrinkCapture(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

struct BlindShrinkVisitor<'a>(&'a BlindShrinkCapture);

impl tracing::field::Visit for BlindShrinkVisitor<'_> {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "event" {
            self.0
                 .0
                .lock()
                .expect("захват слепоты гарда")
                .push(value.to_string());
        }
    }

    fn record_debug(&mut self, _field: &tracing::field::Field, _value: &dyn std::fmt::Debug) {}
}

impl<S> tracing_subscriber::layer::Layer<S> for BlindShrinkCapture
where
    S: tracing::Subscriber + for<'lookup> tracing_subscriber::registry::LookupSpan<'lookup>,
{
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        event.record(&mut BlindShrinkVisitor(self));
    }
}

#[tokio::test]
async fn blind_shrink_guard_warns_that_it_did_not_judge_2624() {
    use tracing_subscriber::prelude::*;
    let capture = BlindShrinkCapture::default();
    // локальный dispatcher этого потока, не глобальный subscriber:
    // в бинаре глобалку уже ставит EventRouter pipeline-тестов
    let dispatcher = tracing::Dispatch::new(tracing_subscriber::registry().with(capture.clone()));
    let _guard = tracing::dispatcher::set_default(&dispatcher);
    let u = writecase_carrier(Arc::new(FakeFields::default()), false, true);
    let receipt = u
        .set_body(
            "uwuwu",
            1,
            BodyWrite {
                body: Some("## Тело\n"),
                confirm: false,
            },
        )
        .await
        .unwrap();
    assert!(!receipt.verified, "Blind-ветка: непроверенная квитанция");
    let events = capture.0.lock().expect("захват слепоты гарда");
    assert!(
        events.iter().any(|e| e == "write.shrink_guard_blind"),
        "слепота гарда оставлена warn-следом write.shrink_guard_blind: {events:?}"
    );
}

/// Гард пустой записи (сценарий 1): set_body(None) — отказ с длиной
/// текущего тела и рецептом; носитель не тронут.
#[tokio::test]
async fn set_body_without_content_refuses_with_carrier_len() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let body = "## А\nтело носителя\n";
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(body),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let err = u
        .set_body(
            "uwuwu",
            1,
            BodyWrite {
                body: None,
                confirm: false,
            },
        )
        .await
        .expect_err("запись без body отказывает");
    let text = err.to_string();
    assert!(
        text.contains(&format!("{} bytes", body.len())),
        "длина текущего тела в отказе: {text}"
    );
    assert!(text.contains("task_get"), "рецепт чтения: {text}");
    assert!(text.contains("body: \"\""), "рецепт очистки: {text}");
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert_eq!(stored, body, "носитель цел");
}

/// Явная whitespace-строка телом — осознанная очистка: пишется пустое
/// тело (whitespace-мусор носителем не становится).
#[tokio::test]
async fn set_body_whitespace_only_clears_deliberately() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some("  \n\t "),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert!(stored.trim().is_empty(), "носитель очищен: {stored:?}");
}

/// Гард пустой записи (сценарий 3): set_body_section(None, …) — отказ
/// с мерой текущей секции; секция цела.
#[tokio::test]
async fn set_body_section_without_content_refuses_with_section_len() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let body = "## А\n1234567\n\n## Б\nвторое\n";
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(body),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let hash = md_section::body_hash(body);
    let err = u
        .set_body_section(
            "uwuwu",
            1,
            SectionWrite {
                section: "А",
                content: None,
                base_hash: &hash,
                confirm: false,
            },
        )
        .await
        .expect_err("запись без content отказывает");
    let text = err.to_string();
    assert!(
        text.contains(&format!("{} bytes", "1234567".len())),
        "мера текущей секции в отказе: {text}"
    );
    assert!(text.contains("task_get"), "рецепт чтения: {text}");
    assert!(text.contains("content: \"\""), "рецепт очистки: {text}");
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert_eq!(stored, body, "носитель цел");
}

// ==== гард вставки композитной карточки в середину тела (#2149) ====

/// Полная копия карточки `task_get` по живому рендеру `api/tools.rs`:
/// девять ключей с `body_bytes`, тайтл-строка, fm-маркер и чужая секция.
fn pasted_card() -> &'static str {
    "#1798 t — In Progress\n\n\
     --- fm ---\n\
     branch: work/task-1798\n\
     pr: —\n\
     automerge: true\n\
     direct: false\n\
     fact_track: true\n\
     complexity: low\n\
     type: bug\n\
     body_hash: 0123456789abcdef\n\
     body_bytes: 42\n\n\
     ## Постановка\n\n\
     Чужой фрагмент.\n"
}

/// Красный тест инцидента #1798: композит, вставленный в середину тела,
/// проходил под Ok-квитанцией — ведущая шапка и хвост срезались, а
/// середина оставалась эффективным контентом. Отказ обязан называть
/// место (секцию и строку) и рецепт; носитель не тронут.
#[tokio::test]
async fn set_body_refuses_card_pasted_into_middle() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let original = "## Постановка\n\nСвоё тело.\n\n## План\n\nСвой план.\n";
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(original),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let pasted = format!(
        "## Постановка\n\nСвоё тело.\n\n{}\n## План\n\nСвой план.\n",
        pasted_card()
    );
    let err = u
        .set_body(
            "uwuwu",
            1,
            BodyWrite {
                body: Some(&pasted),
                confirm: false,
            },
        )
        .await
        .expect_err("вставка карточки в середину — громкий отказ");
    let text = err.to_string();
    assert!(text.contains("embedded"), "причина отказа: {text}");
    assert!(text.contains("line"), "место находки — строка: {text}");
    assert!(text.contains("Постановка"), "секция находки: {text}");
    assert!(text.contains("fence"), "рецепт обхода цитаты: {text}");
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert_eq!(stored, original, "носитель цел");
}

/// Сдвиг номера строки (Low ревью фикс-раунда): ведущая карточка
/// срезается, вторая застряла в середине. Отказ обязан называть
/// строку 23 исходного ввода агента, а не строку очищенного текста.
#[tokio::test]
async fn set_body_line_number_counts_leading_card_offset() {
    let (u, _) = writecase(Arc::new(FakeFields::default()));
    let input = format!(
        "{}## Постановка\n\nСвоё тело.\n\n{}\n## План\n\nСвой план.\n",
        pasted_card(),
        pasted_card()
    );
    let err = u
        .set_body(
            "uwuwu",
            1,
            BodyWrite {
                body: Some(&input),
                confirm: false,
            },
        )
        .await
        .expect_err("вторая карточка отклоняется");
    let text = err.to_string();
    assert!(
        text.contains("line 23"),
        "номер строки по вводу агента: {text}"
    );
}

/// Легитимная цитата композитной карточки внутри код-фенса проходит
/// байт-в-байт (рекомендация А из постановки).
#[tokio::test]
async fn set_body_writes_card_quoted_in_fence() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let body = format!(
        "## Постановка\n\n```markdown\n{}```\n\n## План\n\nСвой план.\n",
        pasted_card()
    );
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(&body),
            confirm: false,
        },
    )
    .await
    .expect("цитата в фенсе проходит");
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert_eq!(stored, body, "тело записано байт-в-байт");
}

/// Актуальное поколение карточки (`depth`) срезается тем же путём,
/// что и предыдущее: оба поколения держит `strip_task_get_header`.
#[tokio::test]
async fn set_body_strips_current_render_card() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let input = format!(
        "{}## Постановка\n\nСвоё тело.\n",
        card_copy_current("#2163 t — In Progress")
    );
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(&input),
            confirm: false,
        },
    )
    .await
    .expect("актуальная карточка срезается");
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert!(stored.contains("## Постановка\n\nСвоё тело."), "{stored}");
    assert!(!stored.contains("--- fm ---"), "шапка ушла: {stored}");
    assert!(
        !stored.contains("depth: full"),
        "ключ глубины ушёл: {stored}"
    );
}

/// Маркер ленты сам по себе — второй признак склейки: в середине тела
/// он не является хвостом и не срезается старым кодом (записи за ним
/// нет), но остаётся мусором карточки.
#[tokio::test]
async fn set_body_refuses_comments_marker_in_middle() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let original = "## Постановка\n\nСвоё тело.\n";
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(original),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let pasted = "## Постановка\n\nСвоё тело.\n\n--- comments (latest 1 of 1) ---\n\nцитата\n";
    let err = u
        .set_body(
            "uwuwu",
            1,
            BodyWrite {
                body: Some(pasted),
                confirm: false,
            },
        )
        .await
        .expect_err("маркер ленты в середине — громкий отказ");
    let text = err.to_string();
    assert!(text.contains("embedded"), "причина отказа: {text}");
    assert!(text.contains("line"), "строка находки: {text}");
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert_eq!(stored, original, "носитель цел");
}

/// Секционная дельта с цитатой карточки в фенсе проходит: второй путь
/// гарда не должен блокировать легитимное цитирование.
#[tokio::test]
async fn set_body_section_writes_card_quoted_in_fence() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let body = "## План\n\nСвой план.\n";
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(body),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let hash = md_section::body_hash(body);
    let quoted = format!("```markdown\n{}```\n", pasted_card());
    u.set_body_section(
        "uwuwu",
        1,
        SectionWrite {
            section: "План",
            content: Some(&quoted),
            base_hash: &hash,
            confirm: false,
        },
    )
    .await
    .expect("цитата в фенсе проходит и через секцию");
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert!(
        stored.contains("```markdown\n#1798 t — In Progress\n\n--- fm ---"),
        "цитата цела: {stored}"
    );
}

/// Штатный композит (шапка в начале, лента в конце) по-прежнему
/// срезается: гард не должен стрелять по позициям, которые чистит старый
/// код (#1648).
#[tokio::test]
async fn set_body_still_strips_leading_card_and_comments_tail() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let input = format!(
        "{}## Постановка\n\nСвоё тело.\n\n--- comments (latest 1 of 1) ---\n---\n2026-12-08T04:52:37Z\nчужой коммент\n",
        pasted_card()
    );
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(&input),
            confirm: false,
        },
    )
    .await
    .expect("штатный композит срезается");
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert!(stored.contains("## Постановка\n\nСвоё тело."), "{stored}");
    assert!(!stored.contains("--- fm ---"), "шапка ушла: {stored}");
    assert!(!stored.contains("comments (latest"), "лента ушла: {stored}");
    assert!(
        !stored.contains("2026-12-08"),
        "штамп коммента ушёл: {stored}"
    );
}

/// Секционный путь: та же вставка через `content` отклоняется с именем
/// секции; носитель цел (сценарий «склейка в середине отклонена»).
#[tokio::test]
async fn set_body_section_refuses_card_in_content() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let body = "## Постановка\n\nСвоё тело.\n\n## План\n\nСвой план.\n";
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(body),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let hash = md_section::body_hash(body);
    let pasted = format!("{}\n## План\n\nСвой план.\n", pasted_card());
    let err = u
        .set_body_section(
            "uwuwu",
            1,
            SectionWrite {
                section: "План",
                content: Some(&pasted),
                base_hash: &hash,
                confirm: false,
            },
        )
        .await
        .expect_err("композит в секционной дельте — громкий отказ");
    let text = err.to_string();
    // Карточка несёт h2, поэтому на секционном пути её перехватывает
    // гард чужого заголовка (#2166) раньше детектора #2149. Оба отказа
    // громкие и называют секцию; пин не зависит от порядка гардов.
    assert!(
        text.contains("foreign heading") || text.contains("embedded"),
        "причина отказа: {text}"
    );
    assert!(text.contains("section «План»"), "секция в отказе: {text}");
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert_eq!(stored, body, "носитель цел");
}

/// Секционный случай без заголовков (Low ревью фикс-раунда 2): фрагмент
/// `--- fm ---` с тремя якорями не перехватывается гардом #2166 — отказ
/// обязан быть именно `embedded`, то есть детектором #2149.
#[tokio::test]
async fn set_body_section_refuses_headingless_card_fragment() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let body = "## Постановка\n\nСвоё тело.\n\n## План\n\nСвой план.\n";
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(body),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let hash = md_section::body_hash(body);
    let fragment =
        "--- fm ---\nbranch: work/task-1798\npr: —\nbody_hash: 0123456789abcdef\n\nЧужой фрагмент.\n";
    let err = u
        .set_body_section(
            "uwuwu",
            1,
            SectionWrite {
                section: "План",
                content: Some(fragment),
                base_hash: &hash,
                confirm: false,
            },
        )
        .await
        .expect_err("фрагмент карточки без заголовков отклоняется");
    let text = err.to_string();
    assert!(text.contains("embedded"), "детектор #2149: {text}");
    assert!(text.contains("section «План»"), "секция в отказе: {text}");
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert_eq!(stored, body, "носитель цел");
}

/// Гард парности (#2156): непарный контент отказывает до записи —
/// носитель байт-в-байт прежний (инстанс uwuwu#1993, путь секционной правки).
#[tokio::test]
async fn set_body_section_unpaired_fence_refuses_without_writing() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let body = "## Критерии приёмки\nстарое\n\n## Риски и откат\nтекст\n";
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(body),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let hash = md_section::body_hash(body);
    let err = u
        .set_body_section(
            "uwuwu",
            1,
            SectionWrite {
                section: "Критерии приёмки",
                content: Some("```gherkin\nСценарий: x"),
                base_hash: &hash,
                confirm: false,
            },
        )
        .await
        .expect_err("непарный фенс отказывает");
    let text = err.to_string();
    assert!(text.contains("line 1"), "строка открытия: {text}");
    assert!(text.contains("unaddressable"), "предупреждение: {text}");
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert_eq!(stored, body, "носитель цел — записи не было");
    assert_eq!(
        md_section::body_hash(&stored),
        hash,
        "body_hash не сдвинулся"
    );
}

/// Append в тело, оканчивающееся внутри незакрытого фенса, отказывает до
/// записи (ревью #2156 Common): иначе квитанция «Appended» обещала бы
/// секцию, которая легла бы в фенс и осталась недоступной.
#[tokio::test]
async fn set_body_section_append_into_unclosed_fence_refuses_without_writing() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let body = "## Родитель\n```gherkin\nкод\n";
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(body),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let hash = md_section::body_hash(body);
    let err = u
        .set_body_section(
            "uwuwu",
            1,
            SectionWrite {
                section: "Новая",
                content: Some("контент\n"),
                base_hash: &hash,
                confirm: false,
            },
        )
        .await
        .expect_err("append в незакрытый фенс отказывает");
    let text = err.to_string();
    assert!(text.contains("unclosed"), "причина: {text}");
    assert!(
        text.contains("body line 2") && text.contains("```gherkin"),
        "строка открытия и её база: {text}"
    );
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert_eq!(stored, body, "носитель цел — записи не было");
}

/// Секция ровно на полу (1024 байта) под гардом сжатия; байтом ниже —
/// полностью редактируема без confirm (граница пола зафиксирована).
/// Носитель утяжелён: телесное плечо молчит — проверяется именно пол
/// секционного плеча.
#[tokio::test]
async fn section_shrink_floor_boundary_is_pinned() {
    let mk = |tail: usize| {
        format!(
            "## Head\nдержатель\n\n## Tail\n{}\n\n## More\n{}\n",
            "x".repeat(tail),
            "f".repeat(3072)
        )
    };
    // Пол из [api] section_guard_floor — не литерал (uwuwu#1726).
    let floor = section_guard_floor();
    let (u, _) = writecase(Arc::new(FakeFields::default()));
    let body = mk(floor);
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(&body),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let hash = md_section::body_hash(&body);
    let err = u
        .set_body_section(
            "uwuwu",
            1,
            SectionWrite {
                section: "Tail",
                content: Some("y"),
                base_hash: &hash,
                confirm: false,
            },
        )
        .await
        .expect_err("секция на полу под гардом");
    assert!(err.to_string().contains("radical shrink"), "{err}");
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let body = mk(floor - 1);
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(&body),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let hash = md_section::body_hash(&body);
    u.set_body_section(
        "uwuwu",
        1,
        SectionWrite {
            section: "Tail",
            content: Some("y"),
            base_hash: &hash,
            confirm: false,
        },
    )
    .await
    .expect("секция ниже пола свободно редактируема");
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert!(stored.contains("## Tail\ny"), "контент записан: {stored}");
}

/// Явная очистка большой секции мимо гарда сжатия: пустой content —
/// осознанный акт (рецепт отказа полного task_body на неё опирается).
#[tokio::test]
async fn explicit_clear_of_fat_section_bypasses_shrink_guard() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let body = format!(
        "## Head\nдержатель\n\n## Tail\n{}\n\n## More\nнаполнитель\n",
        "x".repeat(2048)
    );
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(&body),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let hash = md_section::body_hash(&body);
    let report = u
        .set_body_section(
            "uwuwu",
            1,
            SectionWrite {
                section: "Tail",
                content: Some(""),
                base_hash: &hash,
                confirm: false,
            },
        )
        .await
        .expect("явная очистка без confirm");
    assert!(report.cleared, "секция очищена");
    assert_eq!(report.section_was, 2048, "мера снятой секции");
    assert_eq!(report.section_now, 0, "очищено");
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert!(
        stored.contains("## Tail") && !stored.contains("xxx"),
        "чисто"
    );
}

/// Плечо тела (класс #1277): маленькая секция (< пола), но тело
/// срезано за треть — отказ; с confirm проходит с пометкой.
#[tokio::test]
async fn body_shoulder_fires_when_section_is_below_floor() {
    let (u, _) = writecase(Arc::new(FakeFields::default()));
    // тело ≈2КБ, секция «А» 800 байт (< пола 1024), замена на 10 байт:
    // секционное плечо молчит по полу, телесное — стреляет (>30%)
    let body = format!("## А\n{}\n\n## Б\n{}\n", "a".repeat(800), "b".repeat(1200));
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(&body),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let hash = md_section::body_hash(&body);
    let err = u
        .set_body_section(
            "uwuwu",
            1,
            SectionWrite {
                section: "А",
                content: Some("0123456789"),
                base_hash: &hash,
                confirm: false,
            },
        )
        .await
        .expect_err("срез трети тела — отказ");
    assert!(
        err.to_string().contains("radical shrink"),
        "телесное плечо: {err}"
    );
    // осознанное сокращение — confirm проводит
    let report = u
        .set_body_section(
            "uwuwu",
            1,
            SectionWrite {
                section: "А",
                content: Some("0123456789"),
                base_hash: &hash,
                confirm: true,
            },
        )
        .await
        .expect("confirm проводит");
    assert!(report.confirmed, "квитанция помечает confirm");
    assert_eq!(report.section_was, 800, "было по секции");
    assert_eq!(report.section_now, 10, "стало по секции");
}

/// Числа гарда объясняют отказ при хилинге дублей (ревью #1572 Low):
/// контент дублей входит в меру «было» — отказ несёт весь снятый
/// объём (секция+дубль), «ровных» чисел по секции не бывает; дубль —
/// треть тела, правка секции без сжатия получает отказ с честными
/// числами и проходит через confirm.
#[tokio::test]
async fn duplicate_healing_volume_is_counted_in_section_was() {
    let (u, _) = writecase(Arc::new(FakeFields::default()));
    // секция 1000Б + дубль 3500Б (треть тела) + наполнитель: обычная
    // правка секции 1000→950 стирает 4550Б (хилинг) — тело сжато за треть
    let body = format!(
        "## А\n{}\n\n## А\n{}\n\n## Б\n{}\n",
        "a".repeat(1000),
        "a".repeat(3500),
        "b".repeat(5500)
    );
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(&body),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let hash = md_section::body_hash(&body);
    let err = u
        .set_body_section(
            "uwuwu",
            1,
            SectionWrite {
                section: "А",
                content: Some(&"z".repeat(950)),
                base_hash: &hash,
                confirm: false,
            },
        )
        .await
        .expect_err("срез снятого объёма с дублем — отказ");
    let text = err.to_string();
    assert!(
        text.contains("section 4500 → 950 bytes"),
        "мера «было» включает дубль — числа объясняют отказ: {text}"
    );
    // осознанная правка с хилингом — confirm проводит
    let report = u
        .set_body_section(
            "uwuwu",
            1,
            SectionWrite {
                section: "А",
                content: Some(&"z".repeat(950)),
                base_hash: &hash,
                confirm: true,
            },
        )
        .await
        .expect("confirm проводит осознанную правку с хилингом");
    assert!(report.confirmed, "квитанция помечает confirm");
    assert_eq!(report.section_was, 4500, "весь снятый объём в квитанции");
}

/// «Было» и «стало» одной меры — байты строк без переводов строк
/// (ревью #1572 Low): многострочная правка не показывает фальшивый
/// рост на число строк.
#[tokio::test]
async fn receipt_measures_are_symmetric_on_multiline_section() {
    let (u, _) = writecase(Arc::new(FakeFields::default()));
    let body = "## А\naaa\nbbb\nccc\n\n## Б\nвторое\n";
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(body),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let hash = md_section::body_hash(body);
    let report = u
        .set_body_section(
            "uwuwu",
            1,
            SectionWrite {
                section: "А",
                content: Some("x\ny"),
                base_hash: &hash,
                confirm: false,
            },
        )
        .await
        .expect("многострочная дельта");
    assert_eq!(report.section_was, 9, "три строки по три байта");
    assert_eq!(report.section_now, 2, "две строки по одному байту");
    assert!(
        report.section_now < report.section_was,
        "без фальшивого роста"
    );
}

/// Квитанция несёт было/стало по телу и по секции (контракт #1409)
/// и на обычной дельте без confirm.
#[tokio::test]
async fn receipt_carries_was_new_lengths_on_ordinary_delta() {
    let (u, _) = writecase(Arc::new(FakeFields::default()));
    let body = "## А\n12345\n\n## Б\nвторое\n";
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(body),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let hash = md_section::body_hash(body);
    let report = u
        .set_body_section(
            "uwuwu",
            1,
            SectionWrite {
                section: "А",
                content: Some("1234"),
                base_hash: &hash,
                confirm: false,
            },
        )
        .await
        .expect("обычная дельта");
    assert_eq!(report.body_was, body.len());
    assert_eq!(report.section_was, 5);
    assert_eq!(report.section_now, 4);
    assert!(!report.confirmed, "без confirm");
    assert!(report.verified, "честная квитанция");
}

/// Фасттрек #2157: срез из task_get вместе со строкой заголовка —
/// нормальный вход, а не ошибка; три записи подряд не копят заголовки,
/// квитанция называет снятие отдельно от дублей старого тела.
#[tokio::test]
async fn leading_heading_in_content_is_stripped_and_reported_on_repeated_writes() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let mut body = "## План\n### Срезы\nстарое\n".to_string();
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(&body),
            confirm: false,
        },
    )
    .await
    .unwrap();
    for text in ["первый", "второй", "третий"] {
        let hash = md_section::body_hash(&body);
        let content = format!("### Срезы\n\n{text}\n");
        let report = u
            .set_body_section(
                "uwuwu",
                1,
                SectionWrite {
                    section: "### Срезы",
                    content: Some(&content),
                    base_hash: &hash,
                    confirm: false,
                },
            )
            .await
            .expect("срез вместе с заголовком — штатный вход");
        assert_eq!(report.leading_headings_stripped, 1, "снятие в квитанции");
        assert_eq!(report.duplicates_removed, 0, "дубли старого тела — другое");
        let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
        assert_eq!(
            stored.matches("### Срезы").count(),
            1,
            "заголовок один: {stored}"
        );
        assert!(stored.contains(text), "контент записан: {stored}");
        body = stored;
    }
}

/// Ведущий заголовок с именем секции, но другим уровнем, — отказ до
/// записи: переименование секционным путём не делается (ревью Common).
#[tokio::test]
async fn foreign_leading_heading_refuses_before_write() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let body = "## План\n### Срезы\nстарое\n";
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(body),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let hash = md_section::body_hash(body);
    let err = u
        .set_body_section(
            "uwuwu",
            1,
            SectionWrite {
                section: "### Срезы",
                content: Some("## Срезы\nтекст\n"),
                base_hash: &hash,
                confirm: false,
            },
        )
        .await
        .expect_err("переименование секционным путём отказывает");
    assert!(err.to_string().contains("rename"), "рецепт: {err}");
    assert!(
        err.to_string().contains("task_body"),
        "полная замена: {err}"
    );
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert_eq!(stored, body, "носитель не тронут");
}

/// Ревью High: неполный срез из task_get (только строка заголовка)
/// отказывает до записи, а не очищает секцию молча в обход гарда сжатия.
#[tokio::test]
async fn heading_only_content_refuses_without_touching_carrier() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let body = "## План\n### Срезы\nстарое\n";
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(body),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let hash = md_section::body_hash(body);
    let err = u
        .set_body_section(
            "uwuwu",
            1,
            SectionWrite {
                section: "### Срезы",
                content: Some("### Срезы"),
                base_hash: &hash,
                confirm: false,
            },
        )
        .await
        .expect_err("только заголовок — не очистка, а отказ");
    assert!(err.to_string().contains("clear"), "рецепт: {err}");
    assert!(
        err.to_string().contains("content"),
        "рецепт полного контента: {err}"
    );
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert_eq!(stored, body, "носитель не тронут");
}

fn comments_tail(marker: &str, entries: &[(&str, &str)]) -> String {
    let mut out = format!("\n\n{marker}\n");
    for (stamp, text) in entries {
        out.push_str(&format!("---\n{stamp}\n{text}\n"));
    }
    out
}

#[test]
fn comments_tail_strip_keeps_body_bytes_with_and_without_trailing_newline() {
    for body in ["## П\n\nтело\n", "## П\n\nтело"] {
        let input = format!(
            "{body}{}",
            comments_tail(
                "--- comments (latest 2 of 2) ---",
                &[
                    ("2026-11-24T04:59:18Z", "первый"),
                    ("2026-11-24T05:00:00Z", "второй")
                ]
            )
        );
        assert_eq!(strip_comments_tail(&input), body, "body: {body:?}");
    }
}

#[test]
fn comments_tail_strip_recognises_legacy_marker() {
    let body = "## П\n\nтело\n";
    let input = format!(
        "{body}{}",
        comments_tail(
            "--- comments (latest) ---",
            &[("2026-11-24T04:59:18Z", "коммент")]
        )
    );
    assert_eq!(strip_comments_tail(&input), body);
}

/// #2399 ревью: рендер карточки дописывает в штамп «  comment_id: <N>
///   channel: <имя>  actor: <роль>» — детектор хвоста обязан разпознавать
/// эту грамматику (полная, канальная без id), а мусорный суффикс — нет.
#[test]
fn comments_tail_strip_recognises_channel_stamp_grammar() {
    let body = "## П\n\nтело\n";
    let full = format!(
        "{body}{}",
        comments_tail(
            "--- comments (latest 2 of 2; channel dev) ---",
            &[
                (
                    "2026-11-24T04:59:18Z  comment_id: 42  channel: dev  actor: developer",
                    "вердикт пары"
                ),
                ("2026-11-24T05:00:00Z  channel: user", "вопрос владельцу")
            ]
        )
    );
    assert_eq!(
        strip_comments_tail(&full),
        body,
        "штамп с каналом и актором обязан срезаться"
    );
    let garbage = format!(
        "{body}{}",
        comments_tail(
            "--- comments (latest 1 of 1) ---",
            &[("2026-11-24T04:59:18Z  comment_id: нечисло", "текст")]
        )
    );
    assert!(
        strip_comments_tail(&garbage).contains("нечисло"),
        "мусорный суффикс штампа не является лентой рендера"
    );
}

#[test]
fn comments_tail_strip_keeps_sections_appended_after_dump() {
    for base in ["## П\n\nтело\n", "## П\n\nтело"] {
        let dump = comments_tail(
            "--- comments (latest 1 of 1) ---",
            &[("2026-11-24T04:59:18Z", "коммент")],
        );
        let assembled = format!("{base}{dump}\n## План\n\nновая секция\n");
        let expected = format!("{base}\n## План\n\nновая секция\n");
        assert_eq!(strip_comments_tail(&assembled), expected, "base: {base:?}");
    }
}

#[test]
fn comments_tail_strip_keeps_section_when_heading_inside_comment() {
    let input = "## П\n\nтело\n\n\n--- comments (latest 1 of 1) ---\n---\n2026-11-24T04:59:18Z\nтекст\n\n## Внутри коммента\n\nещё текст\n\n## План\n\nсекция\n";
    let out = strip_comments_tail(input);
    assert!(out.contains("## План\n\nсекция"), "секция цела: {out}");
    assert!(!out.contains("--- comments (latest"), "маркер ушёл: {out}");
}

#[test]
fn comments_tail_strip_keeps_marker_inside_fence() {
    let body =
        "## П\n\n```\n--- comments (latest 1 of 1) ---\n---\n2026-11-24T04:59:18Z\nкод\n```\n";
    assert_eq!(strip_comments_tail(body), body);
}

#[test]
fn comments_tail_strip_continues_after_false_marker() {
    let input = "## П\n\n--- comments (latest) ---\n\nтело\n\n\n--- comments (latest 1 of 1) ---\n---\n2026-11-24T04:59:18Z\nкоммент\n";
    assert_eq!(
        strip_comments_tail(input),
        "## П\n\n--- comments (latest) ---\n\nтело\n"
    );
}

#[test]
fn comments_tail_strip_resets_fence_at_entry_start() {
    let input = "## П\n\nтело\n\n\n--- comments (latest 2 of 2) ---\n---\n2026-11-24T04:59:18Z\n```\nнезакрытый fence\n---\n2026-11-24T05:00:00Z\nвторой\n\n## План\n\nсекция\n";
    let out = strip_comments_tail(input);
    assert!(out.contains("## План\n\nсекция"), "секция цела: {out}");
    assert!(!out.contains("--- comments (latest"), "маркер ушёл: {out}");
}

#[test]
fn comments_tail_strip_cycles_through_stacked_dumps() {
    let old = comments_tail(
        "--- comments (latest) ---",
        &[("2026-11-24T04:59:18Z", "старый")],
    );
    let current = comments_tail(
        "--- comments (latest 1 of 1) ---",
        &[("2026-11-25T04:59:18Z", "текущий")],
    );
    let input = format!("## П\n\nтело\n{old}\n## План\n\nсекция\n{current}");
    assert_eq!(
        strip_comments_tail(&input),
        "## П\n\nтело\n\n## План\n\nсекция\n"
    );
}

#[test]
fn comments_tail_strip_accepts_crlf_entries() {
    let body = "## П\r\n\r\nтело\r\n";
    let input = format!(
        "{body}\r\n\r\n--- comments (latest 1 of 1) ---\r\n---\r\n2026-11-24T04:59:18Z\r\nкоммент\r\n"
    );
    assert_eq!(strip_comments_tail(&input), body);
}

#[test]
fn comments_tail_marker_without_entries_is_kept() {
    let body = "## П\n\n--- comments (latest 1 of 1) ---\n\nцитата в теле\n";
    assert_eq!(strip_comments_tail(body), body);
}

#[test]
fn comments_tail_strip_keeps_section_when_heading_in_first_of_two_entries() {
    let input = "## П\n\nтело\n\n\n--- comments (latest 2 of 2) ---\n---\n2026-11-24T04:59:18Z\nпервый\n\n## Внутри коммента\n\nещё\n---\n2026-11-24T05:00:00Z\nвторой\n\n## План\n\nсекция\n";
    let out = strip_comments_tail(input);
    assert!(out.contains("## План\n\nсекция"), "секция цела: {out}");
    assert!(!out.contains("--- comments (latest"), "маркер ушёл: {out}");
    assert!(
        !out.contains("2026-11-24T04:59:18Z"),
        "первая запись ушла: {out}"
    );
    assert!(!out.contains("первый"), "тело первой записи ушло: {out}");
}

#[test]
fn comments_tail_strip_accepts_crlf_seam_before_section() {
    let body = "## П\r\n\r\nтело\r\n";
    let input = format!(
        "{body}\r\n\r\n--- comments (latest 1 of 1) ---\r\n---\r\n2026-11-24T04:59:18Z\r\nкоммент\r\n\r\n## План\r\n\r\nсекция\r\n"
    );
    let out = strip_comments_tail(&input);
    assert!(
        out.contains("## План\r\n\r\nсекция"),
        "CRLF-стык цел: {out}"
    );
    assert!(!out.contains("--- comments"), "маркер снят: {out}");
}

// ---- tester #1648: независимые пины главного сценария и стыка ----

// На юнит-уровне проверяем сам хелпер: композицию трёх приватных срезов
// из места вызова (set_body) закрывают интеграционные пины на MCP-поверхности.

#[test]
fn tester_copied_card_tail_strips_to_exact_body() {
    let body = "## Постановка\n\nтело для копии.\n";
    let tail = "\n\n--- comments (latest 2 of 2) ---\n---\n2026-11-24T04:59:18Z\nпервый\n\
                ---\n2026-11-24T05:00:00Z\nвторой\n";
    let copied = format!("{body}{tail}");
    assert_eq!(
        strip_comments_tail(&copied),
        body,
        "копия карточки → тело байт-в-байт"
    );
}

#[test]
fn tester_legacy_marker_is_stripped() {
    let body = "## Постановка\n\nтело.\n";
    let tail = "\n\n--- comments (latest) ---\n---\n2026-11-23T10:00:00Z\nлегаси\n";
    assert_eq!(strip_comments_tail(&format!("{body}{tail}")), body);
}

#[test]
fn tester_seam_exact_bytes_lf_and_crlf() {
    let comment = "\n\n--- comments (latest 1 of 1) ---\n---\n2026-11-24T04:59:18Z\nкоммент\n";
    let comment_crlf =
        "\r\n\r\n--- comments (latest 1 of 1) ---\r\n---\r\n2026-11-24T04:59:18Z\r\nкоммент\r\n";
    for (base, tail, section, expected) in [
        (
            "## П\n\nтело\n",
            comment,
            "\n## План\n\nсекция\n",
            "## П\n\nтело\n\n## План\n\nсекция\n",
        ),
        (
            "## П\n\nтело",
            comment,
            "\n## План\n\nсекция\n",
            "## П\n\nтело\n## План\n\nсекция\n",
        ),
        (
            "## П\r\n\r\nтело\r\n",
            comment_crlf,
            "\r\n## План\r\n\r\nсекция\r\n",
            "## П\r\n\r\nтело\r\n\r\n## План\r\n\r\nсекция\r\n",
        ),
    ] {
        let assembled = format!("{base}{tail}{section}");
        assert_eq!(strip_comments_tail(&assembled), expected, "base: {base:?}");
    }
}

#[test]
fn tester_clean_body_roundtrip_is_untouched() {
    for body in [
        "## Постановка\n\nчистое тело без ленты.\n",
        "--- comments (latest 1 of 1) ---\n\nцитата в прозе без записей\n",
    ] {
        assert_eq!(
            strip_comments_tail(body),
            body,
            "не трогаем без сигнатуры ленты"
        );
    }
}

// ==== #2114: заявленное вложение без URL — громкий отказ до записи ====

/// Красный тест #2114 (сценарий 1): create с телом «скриншот приложен
/// (image-….png)» без http(s)-URL сегодня пишется молча — после фикса
/// отказ до create_issue, строки нет, рецепт назван.
#[tokio::test]
async fn create_refuses_claimed_attachment_without_url() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let body = "## Постановка\n\nСкриншот: приложен к задаче (`image-27fb40c0.png`)\n";
    let err = u
        .create("uwuwu", spec(body))
        .await
        .expect_err("заявленное вложение без URL — отказ до записи");
    let text = err.to_string();
    assert!(text.contains("blob_put"), "рецепт в отказе: {text}");
    assert!(text.contains("GET"), "GET-сверка в отказе: {text}");
    assert!(
        board.cells.lock().expect("fake board").is_empty(),
        "строки нет — create_issue не вызывался"
    );
}

/// #2270 (п. 6): композит карточки task_get в середине тела создания —
/// отказ до create_issue (тот же детектор, что в set_body), строки нет.
#[tokio::test]
async fn create_refuses_pasted_card_in_body() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let body = "## Постановка\n\nтело\n\n--- fm ---\nbranch: x\npr: y\n\
                body_hash: abc\n\nпродолжение\n";
    let err = u
        .create("uwuwu", spec(body))
        .await
        .expect_err("вставленная карточка в create — отказ до записи");
    let text = err.to_string();
    assert!(text.contains("new task body"), "метка носителя: {text}");
    assert!(text.contains("code fence"), "рецепт в отказе: {text}");
    assert!(
        board.cells.lock().expect("fake board").is_empty(),
        "строки нет — create_issue не вызывался"
    );
}

/// Красный тест #2114 (сценарий 1, task_body): task_body с тем же телом
/// отказывает до replace_body — носитель остаётся целым.
#[tokio::test]
async fn set_body_refuses_claimed_attachment_without_url() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let clean = "## Постановка\n\nчистое тело\n";
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(clean),
            confirm: false,
        },
    )
    .await
    .unwrap();
    let bad = "## Постановка\n\nСкриншот: приложен к задаче (`image-b118a965.png`)\n";
    let err = u
        .set_body(
            "uwuwu",
            1,
            BodyWrite {
                body: Some(bad),
                confirm: false,
            },
        )
        .await
        .expect_err("заявленное вложение без URL — отказ до записи");
    assert!(
        err.to_string().contains("blob_put"),
        "рецепт в отказе: {err}"
    );
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert_eq!(stored, clean, "носитель цел");
}

/// Контроль от ложных отказов: URL из blob_put в теле — запись идёт.
#[tokio::test]
async fn claimed_attachment_with_url_is_written() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let body = "## Постановка\n\nСкриншот приложен: image-27fb40c0.png\n\
                https://blobs.example.test/blobs/uwuwu/1/a1b2c3d4-image.png\n";
    u.create("uwuwu", spec(body))
        .await
        .expect("тело с URL проходит create");
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(body),
            confirm: false,
        },
    )
    .await
    .expect("тело с URL проходит task_body");
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert!(stored.contains("https://"), "URL доехал: {stored}");
}

/// Контроль от ложных отказов: `.png` обсуждается как файл в
/// репозитории, без заявления вложения — запись идёт.
#[tokio::test]
async fn image_filename_without_claim_is_written() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let body = "## Постановка\n\nОбсуждаем файл assets/screen-final.png в репозитории.\n";
    u.create("uwuwu", spec(body))
        .await
        .expect("имя файла без заявления — не отказ");
    u.set_body(
        "uwuwu",
        1,
        BodyWrite {
            body: Some(body),
            confirm: false,
        },
    )
    .await
    .expect("имя файла без заявления — не отказ task_body");
    let stored = board.read_issue("Задачи uwuwu", 1).await.unwrap().body;
    assert!(
        stored.contains("assets/screen-final.png"),
        "тело цело: {stored}"
    );
}

/// #2114 (Common-3 ревью): комментарий — такой же носитель вложений,
/// как тело. Заявление именем файла без URL рядом — отказ до поста.
#[tokio::test]
async fn comment_refuses_claimed_attachment_without_url() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let err = u
        .comment(
            1,
            "Скриншот приложен (image-27fb40c0.png) — смотри отчёт",
            None,
        )
        .await
        .expect_err("комментарий с заявлением без URL — отказ");
    assert!(
        err.to_string().contains("blob_put"),
        "рецепт в отказе: {err}"
    );
    let comments = board.latest_comments(1).await.unwrap();
    assert!(comments.is_empty(), "поста не было");
}

/// Контроль: комментарий с URL рядом с заявленным вложением проходит.
#[tokio::test]
async fn comment_with_near_url_is_posted() {
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    u.comment(
        1,
        "Скриншот приложен (image-27fb40c0.png): https://host/x.png",
        None,
    )
    .await
    .expect("URL рядом — комментарий проходит");
    let comments = board.latest_comments(1).await.unwrap();
    assert_eq!(comments.len(), 1, "комментарий доставлен");
}

/// #2605: мастер-сессия волны ревью аналитики (без слота в task_sessions)
/// штампуется своей ролью, а не родовым актором носителя.
#[tokio::test]
async fn master_session_comment_stamps_wave_role() {
    let board = Arc::new(FakeBoard::default());
    let state = Arc::new(crate::pipeline::tick_tests::MemState::empty());
    state.set_master_binding("analyst-reviewer", "uwuwu", "ses_rev2605", "m", "/c");
    let u = TaskWriteUseCase {
        board: board.clone(),
        fields: Arc::new(FakeFields::default()),
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
        state,
    };
    u.comment_verified_channel(
        7,
        "вердикт волны",
        None,
        Some(crate::ports::CommentChannel::Analys),
        Some("ses_rev2605"),
    )
    .await
    .expect("коммент мастер-сессии");
    let comments = board.latest_comments(7).await.unwrap();
    assert_eq!(comments.len(), 1, "комментарий доставлен: {comments:?}");
    assert_eq!(
        comments[0].actor_kind, "analyst-reviewer",
        "роль волны — автор, не родовой агент"
    );
    assert_eq!(comments[0].channel, crate::ports::CommentChannel::Analys);
}

/// #2605: сессия, привязанная мастером к двум разным ролям без проекта
/// строки, не угадывается — автор неразрешим (нет штампа роли).
#[tokio::test]
async fn ambiguous_master_session_is_not_guessed() {
    let board = Arc::new(FakeBoard::default());
    let state = Arc::new(crate::pipeline::tick_tests::MemState::empty());
    state.set_master_binding("analyst", "aaa", "ses_both2605", "m", "/c");
    state.set_master_binding("analyst-reviewer", "bbb", "ses_both2605", "m", "/c");
    let u = TaskWriteUseCase {
        board: board.clone(),
        fields: Arc::new(FakeFields::default()),
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
        state,
    };
    u.comment_verified_channel(
        7,
        "чья это сессия?",
        None,
        Some(crate::ports::CommentChannel::Analys),
        Some("ses_both2605"),
    )
    .await
    .expect("коммент проходит, автор честно не разрешён");
    let comments = board.latest_comments(7).await.unwrap();
    assert_eq!(comments.len(), 1, "комментарий доставлен: {comments:?}");
    assert!(
        comments[0].actor_kind.is_empty(),
        "неоднозначная привязка не штампует роль: {:?}",
        comments[0].actor_kind
    );
}

/// #2605 Low-1 ревью кода: композиция «проект строки» запинена на
/// уровне usecase — row_exists настоящей доски строки выбирает
/// привязку её проекта из двух ролей одной сессии.
#[tokio::test]
async fn master_role_project_of_row_wins() {
    let board = Arc::new(FakeBoard {
        exists_boards: vec!["BoardA".to_string()],
        ..Default::default()
    });
    let state = Arc::new(crate::pipeline::tick_tests::MemState::empty());
    state.set_master_binding("analyst", "aaa", "ses_both2605", "m", "/c");
    state.set_master_binding("analyst-reviewer", "bbb", "ses_both2605", "m", "/c");
    let u = TaskWriteUseCase {
        board: board.clone(),
        fields: Arc::new(FakeFields::default()),
        boards: vec![
            ("aaa".into(), "BoardA".into()),
            ("bbb".into(), "BoardB".into()),
        ],
        clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
        state: state.clone(),
    };
    let posted = u
        .comment_verified_channel(
            7,
            "разбор по своему проекту",
            None,
            Some(crate::ports::CommentChannel::Analys),
            Some("ses_both2605"),
        )
        .await
        .expect("коммент мастер-сессии");
    let comments = board.latest_comments(7).await.unwrap();
    assert_eq!(comments.len(), 1, "комментарий доставлен: {comments:?}");
    assert_eq!(
        comments[0].actor_kind, "analyst",
        "проект строки (BoardA→aaa) побеждает неоднозначность"
    );
    // #2789: пост с валидной сессией автора метится посессионно —
    // та же идентичность идёт в живую метку, что и сессия поста
    // (контроль маркировки Low-3 — теперь по своей идентичности).
    assert!(
        state.own_comment(&posted.node_id, Some("ses_both2605")),
        "ролевой пост конвейера — свой своей сессии (Low-3)"
    );
    assert!(
        !state.own_comment(&posted.node_id, Some("ses_holder2789")),
        "чужая сессия ролевой пост автора не срезает"
    );
}

/// #2605 Low-3: дример-сессия резолвится по отдельной привязке
/// источник→дример и штампуется «dreamer», а не «agent».
#[tokio::test]
async fn dreamer_session_comment_stamps_dreamer() {
    let board = Arc::new(FakeBoard::default());
    let state = Arc::new(crate::pipeline::tick_tests::MemState::empty());
    state.link_dreamer_session("ses_source2605", "ses_dream2605");
    let u = TaskWriteUseCase {
        board: board.clone(),
        fields: Arc::new(FakeFields::default()),
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
        state,
    };
    u.comment_verified_channel(
        7,
        "опыт записан",
        None,
        Some(crate::ports::CommentChannel::User),
        Some("ses_dream2605"),
    )
    .await
    .expect("коммент дримера");
    let comments = board.latest_comments(7).await.unwrap();
    assert_eq!(comments.len(), 1, "комментарий доставлен: {comments:?}");
    assert_eq!(comments[0].actor_kind, "dreamer");
}

/// #2605 UC-2: OAuth-снимок транспорта (таск-локал) — автор без
/// сессии; подделка аргументами недостижима (снапшот не аргумент).
#[tokio::test]
async fn oauth_scope_stamps_oauth_author() {
    let board = Arc::new(FakeBoard::default());
    let state = Arc::new(crate::pipeline::tick_tests::MemState::empty());
    let u = TaskWriteUseCase {
        board: board.clone(),
        fields: Arc::new(FakeFields::default()),
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
        state: state.clone(),
    };
    let posted = crate::scoped_comment_transport(
        "Grok",
        false,
        u.comment_verified_channel(
            7,
            "привет снаружи",
            None,
            Some(crate::ports::CommentChannel::User),
            None,
        ),
    )
    .await
    .expect("коммент внешнего клиента");
    let comments = board.latest_comments(7).await.unwrap();
    assert_eq!(comments.len(), 1, "комментарий доставлен: {comments:?}");
    assert_eq!(comments[0].actor_kind, "oauth");
    assert_eq!(comments[0].actor_ref.as_deref(), Some("Grok"));
    // #2605 Low-3 ревью кода: внешний oauth-пост не маркируется
    // своим в рантайме — как boot-исключение в state_pg_worker,
    // иначе фильтр self-эха срежет внешний комментарий у держателя.
    assert!(
        !state.own_comment(&posted.node_id, None),
        "oauth-пост — не свой, обязан будить конвейер"
    );
}

/// #2733: релейный пост использованного `owner_answer` — комментарий
/// владельца в канал user со штампом `owner_answer`, и маркировка
/// «своих» сразу: boot-загрузка PG поднимает штамп после рестарта,
/// живая метка гасит эхо сессии-вызывающей в процессе.
#[tokio::test]
async fn owner_answer_relay_post_stamps_and_marks_own() {
    let board = Arc::new(FakeBoard::default());
    let state = Arc::new(crate::pipeline::tick_tests::MemState::empty());
    let u = TaskWriteUseCase {
        board: board.clone(),
        fields: Arc::new(FakeFields::default()),
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
        state: state.clone(),
    };
    let posted = u
        .post_owner_answer_comment(7, "владелец: делай так", Some("ses_caller2789"))
        .await
        .expect("релейный пост");
    assert_eq!(posted.channel, crate::ports::CommentChannel::User);
    let comments = board.latest_comments(7).await.unwrap();
    assert_eq!(comments.len(), 1, "комментарий доставлен: {comments:?}");
    assert_eq!(comments[0].actor_kind, "owner", "актор строки — владелец");
    assert_eq!(
        comments[0].actor_ref.as_deref(),
        Some(crate::ports::OWNER_ANSWER_RELAY_REF),
        "штамп релея owner_answer"
    );
    assert_eq!(comments[0].channel, crate::ports::CommentChannel::User);
    assert_eq!(comments[0].body, "владелец: делай так", "тело дословно");
    // #2789 (мутация M10): идентичность в авторе поста (строка
    // `author_identity` в проде) — та же, что в живой метке.
    assert_eq!(
        board
            .author_identities
            .lock()
            .expect("author identities lock")
            .as_slice(),
        [(posted.node_id.clone(), Some("ses_caller2789".to_string()))],
        "автор релея несёт идентичность вызывающего в строку"
    );
    // #2789: живая метка посессионна — свою сессию срезает, чужую и
    // читателя без идентичности — нет (граница (б) #2733).
    assert!(
        state.own_comment(&posted.node_id, Some("ses_caller2789")),
        "релейный пост — своё эхо вызывающей сессии (эхо-будки нет)"
    );
    assert!(
        !state.own_comment(&posted.node_id, Some("ses_holder2789")),
        "активный держатель чужой релей не срезает — получает будилку"
    );
    assert!(
        !state.own_comment(&posted.node_id, None),
        "сессионная метка читателю без идентичности не видна"
    );
}

/// #2789: релей без предъявленной идентичности — без живой метки
/// (режим UI-поста): пост проходит, реестр пуст.
#[tokio::test]
async fn owner_answer_relay_without_identity_is_not_marked_2789() {
    let board = Arc::new(FakeBoard::default());
    let state = Arc::new(crate::pipeline::tick_tests::MemState::empty());
    let u = TaskWriteUseCase {
        board: board.clone(),
        fields: Arc::new(FakeFields::default()),
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
        state: state.clone(),
    };
    let posted = u
        .post_owner_answer_comment(7, "владелец: делай так", None)
        .await
        .expect("релейный пост без идентичности");
    assert!(
        !state.own_comment(&posted.node_id, None),
        "без идентичности живой метки нет — как UI-пост владельца"
    );
}

/// #2682 S1: скоуп фабричного транспорта — прямой пост без валидной
/// `session` отклоняется до записи (форма входа по `SessionRef::parse`,
/// Low-1); неразрешимая формально валидная проходит с OAuth-штампом
/// (8537); медиированный путь вопросов обязательностью не затронут.
#[tokio::test]
async fn factory_scope_requires_valid_session_on_direct_post_2682() {
    let board = Arc::new(FakeBoard::default());
    let state = Arc::new(crate::pipeline::tick_tests::MemState::empty());
    let u = TaskWriteUseCase {
        board: board.clone(),
        fields: Arc::new(FakeFields::default()),
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
        state: state.clone(),
    };
    let user = Some(crate::ports::CommentChannel::User);
    for bogus in [None, Some("$OPENCODE_SESSION_ID"), Some("   ")] {
        let err = crate::scoped_comment_transport(
            "opencode",
            true,
            u.comment_verified_channel(7, "фабричный пост", None, user, bogus),
        )
        .await
        .expect_err("фабричный пост без валидной session отклоняется");
        assert!(
            err.to_string().contains("`session` is required"),
            "рецепт обязательности в отказе: {err}"
        );
    }
    let comments = board.latest_comments(7).await.unwrap();
    assert!(
        comments.is_empty(),
        "отказанные посты не записаны: {comments:?}"
    );

    // (b) неразрешимая, но валидной формы сессия — принята (8537).
    crate::scoped_comment_transport(
        "opencode",
        true,
        u.comment_verified_channel(
            7,
            "ручная сессия с переданной session",
            None,
            user,
            Some("ses_manual2682x"),
        ),
    )
    .await
    .expect("переданная session проходит без проверок разрешимости");
    let comments = board.latest_comments(7).await.unwrap();
    assert_eq!(comments.len(), 1, "пост принят: {comments:?}");
    assert_eq!(comments[0].actor_kind, "oauth");
    assert_eq!(comments[0].actor_ref.as_deref(), Some("opencode"));

    // (f) медиированный путь (stateful_channel — точка вопросов):
    // обязательности нет определением, поведение штампов прежнее.
    crate::scoped_comment_transport(
        "opencode",
        true,
        u.comment_verified_stateful_channel(
            7,
            "медиированный пост вопроса",
            None,
            user,
            None,
            None,
            Some("opencode"),
        ),
    )
    .await
    .expect("путь вопросов фабричной обязательностью не затронут");
    let comments = board.latest_comments(7).await.unwrap();
    assert_eq!(comments.len(), 2, "медиированный пост принят: {comments:?}");
}

/// #2605 (пин тестера): мастер-роль волны сильнее OAuth-клиента
/// транспорта — общий клиент конвейера не схлопывает роль волны.
#[tokio::test]
async fn master_role_beats_oauth_snapshot() {
    let board = Arc::new(FakeBoard::default());
    let state = Arc::new(crate::pipeline::tick_tests::MemState::empty());
    state.set_master_binding("analyst-reviewer", "uwuwu", "ses_wave2605", "m", "/c");
    let u = TaskWriteUseCase {
        board: board.clone(),
        fields: Arc::new(FakeFields::default()),
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
        state,
    };
    crate::scoped_comment_transport(
        "Grok",
        false,
        u.comment_verified_channel(
            7,
            "вердикт тем же транспортом",
            None,
            Some(crate::ports::CommentChannel::Analys),
            Some("ses_wave2605"),
        ),
    )
    .await
    .expect("коммент мастер-сессии");
    let comments = board.latest_comments(7).await.unwrap();
    assert_eq!(
        comments[0].actor_kind, "analyst-reviewer",
        "роль волны побеждает снимок"
    );
    assert_eq!(
        comments[0].actor_ref, None,
        "oauth-снимок роль не перетирает"
    );
}

/// #2605 (пин тестера): пробельный OAuth-снимок автора не разрешает —
/// честный неразрешённый автор, а не kind oauth с пустой ссылкой.
#[tokio::test]
async fn blank_oauth_snapshot_leaves_author_unresolved() {
    let board = Arc::new(FakeBoard::default());
    let state = Arc::new(crate::pipeline::tick_tests::MemState::empty());
    let u = TaskWriteUseCase {
        board: board.clone(),
        fields: Arc::new(FakeFields::default()),
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
        state,
    };
    crate::scoped_comment_transport(
        "  ",
        false,
        u.comment_verified_channel(
            7,
            "привет без имени",
            None,
            Some(crate::ports::CommentChannel::User),
            None,
        ),
    )
    .await
    .expect("коммент проходит, автор не разрешён");
    let comments = board.latest_comments(7).await.unwrap();
    assert!(
        comments[0].actor_kind.is_empty(),
        "пробельный снимок не штампует oauth: {:?}",
        comments[0].actor_kind
    );
}

// ── direct-флаг на существующей строке (MCP task_edit) ──

fn class_fields() -> Arc<FakeFields> {
    Arc::new(FakeFields {
        stored: std::sync::Mutex::new(HashMap::from([
            (crate::naming::F_PRIORITY.to_string(), "medium".to_string()),
            (crate::naming::F_AUTOMERGE.to_string(), "on".to_string()),
            (
                "PR".to_string(),
                "https://github.com/a/c/pull/11".to_string(),
            ),
        ])),
    })
}

#[tokio::test]
async fn direct_flag_edit_on_existing_row_is_confirmed() {
    // Класс direct ставится правкой без пересоздания строки: носитель
    // после записи подтверждает флаг (контрольное чтение edit()).
    writecase_carrier(class_fields(), false, false)
        .edit(
            "uwuwu",
            1,
            TaskPatch {
                direct: Some(true),
                ..Default::default()
            },
        )
        .await
        .expect("direct на живой строке записан и подтверждён носителем");
}

#[tokio::test]
async fn direct_flag_edit_opens_review_edge_with_new_flag() {
    writecase_carrier(class_fields(), false, false)
        .edit(
            "uwuwu",
            1,
            TaskPatch {
                direct: Some(true),
                status: Some(Status::UserReview),
                ..Default::default()
            },
        )
        .await
        .expect("совместная правка флага и статуса судится по новому флагу");
}

// ===== Гейт доставки ветки (#2610, S2): красные пины основного пути =====

/// Писатель с доской-фикстурой #2208: ветка work/task-2208, PR-ячейка —
/// не-PR URL (ран дашборда), статус Todo (закрываемый по can_close
/// #2608 — In Progress кнопка «Закрыть» не открывает); проба —
/// заготовленный исход. Возвращает писателя, доску и журнал вызовов.
fn delivery_writer(
    outcome: Option<crate::ports::BranchDelivery>,
) -> (TaskWriteUseCase, Arc<FakeBoard>) {
    let board = Arc::new(FakeBoard {
        carrier: std::sync::Mutex::new(Carrier {
            status: Status::Todo,
            branch: Some("work/task-2208".to_string()),
            pr: Some("https://dash.example/run/42".to_string()),
            ..Default::default()
        }),
        exists_boards: vec!["Задачи uwuwu".to_string()],
        probe_outcome: outcome,
        ..Default::default()
    });
    let u = TaskWriteUseCase {
        board: board.clone(),
        fields: Arc::new(FakeFields::default()),
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
        state: Arc::new(crate::pipeline::tick_tests::MemState::empty()),
    };
    (u, board)
}

fn undelivered() -> crate::ports::BranchDelivery {
    crate::ports::BranchDelivery::Undelivered {
        ahead: 1,
        form: "remote".to_string(),
        main: "master".to_string(),
    }
}

/// #2610 UC-1 (фикстура постановки): строка с недоставленной веткой и
/// не-PR ячейкой молча в Done не закрывается — отказ с маркером #2610,
/// ahead-счётом и рецептом; статус цел до мутаций.
#[tokio::test]
async fn close_refuses_undelivered_branch_with_marker() {
    let (u, board) = delivery_writer(Some(undelivered()));
    let err = u
        .close(2208, false)
        .await
        .expect_err("недоставленная ветка молча Done не закрывается");
    let err = err.to_string();
    assert!(err.contains("#2610"), "отказ назван маркером: {err}");
    assert!(err.contains("work/task-2208"), "ветка названа: {err}");
    assert!(err.contains("ahead=1"), "ahead-счёт назван: {err}");
    assert_eq!(
        board.carrier.lock().expect("carrier").status,
        Status::Todo,
        "отказ до записи статуса"
    );
    assert_eq!(
        *board.probe_calls.lock().expect("calls"),
        vec![("Задачи uwuwu".to_string(), "work/task-2208".to_string())],
        "проба ровно одна, с доской и веткой строки"
    );
}

/// #2610: проба Unknown — fail-closed с названной причиной пробы.
#[tokio::test]
async fn close_unknown_probe_fails_closed_with_reason() {
    let (u, board) = delivery_writer(Some(crate::ports::BranchDelivery::Unknown {
        reason: "fetch".to_string(),
    }));
    let err = u
        .close(2208, false)
        .await
        .expect_err("Unknown-проба — отказ (fail-closed)");
    let err = err.to_string();
    assert!(err.contains("#2610"), "отказ назван маркером: {err}");
    assert!(err.contains("fetch"), "причина пробы названа: {err}");
    assert_eq!(
        board.carrier.lock().expect("carrier").status,
        Status::Todo,
        "строка не закрыта"
    );
}

/// #2610: проба не подключена к доске (None) — тот же Unknown
/// fail-closed: тихим «доставлено» отсутствие проводки не маскируется.
#[tokio::test]
async fn close_without_probe_wiring_fails_closed() {
    let (u, board) = delivery_writer(None);
    let err = u
        .close(2208, false)
        .await
        .expect_err("без пробы закрытие недоставленной ветки отказывается");
    let err = err.to_string();
    assert!(err.contains("#2610"), "отказ назван маркером: {err}");
    assert_eq!(
        board.carrier.lock().expect("carrier").status,
        Status::Todo,
        "строка не закрыта"
    );
}

/// #2610: ahead равен нулю — молчаливое закрытие проходит.
#[tokio::test]
async fn close_delivered_branch_passes() {
    let (u, board) = delivery_writer(Some(crate::ports::BranchDelivery::Delivered));
    u.close(2208, false)
        .await
        .expect("доставленная ветка проходит");
    assert_eq!(
        board.carrier.lock().expect("carrier").status,
        Status::Done,
        "строка закрыта"
    );
}

/// #2610: PR-форма ячейки проходит без пробы (обычный путь пробу не
/// оплачивает никогда).
#[tokio::test]
async fn close_pull_form_passes_without_probe() {
    let (u, board) = delivery_writer(Some(undelivered()));
    board.carrier.lock().expect("carrier").pr = Some("https://github.com/o/r/pull/12".to_string());
    u.close(2208, false).await.expect("PR-форма проходит");
    assert!(
        board.probe_calls.lock().expect("calls").is_empty(),
        "проба не звалась на PR-форме"
    );
}

/// #2610: объяснённое закрытие проходит без пробы — причина и
/// not_planned оба нарушают гейт легально (контракт #2497).
#[tokio::test]
async fn close_explained_passes_without_probe() {
    let (u, board) = delivery_writer(Some(undelivered()));
    u.close_with_reason(2208, false, Some("кодовой дельты нет, ветка мертва"))
        .await
        .expect("закрытие с причиной проходит");
    assert!(
        board.probe_calls.lock().expect("calls").is_empty(),
        "проба не звалась на объяснённом пути"
    );

    let (u, board) = delivery_writer(Some(undelivered()));
    u.close(2208, true).await.expect("not_planned проходит");
    assert!(
        board.probe_calls.lock().expect("calls").is_empty(),
        "проба не звалась на not_planned"
    );
}

/// #2610: строки без ветки гейт не трогает (ветка ячейки — канон,
/// вне env коммитов сервер не видит) — проба не звается.
#[tokio::test]
async fn close_without_branch_passes_without_probe() {
    let (u, board) = delivery_writer(Some(undelivered()));
    board.carrier.lock().expect("carrier").branch = None;
    u.close(2208, false).await.expect("без ветки проходит");
    assert!(
        board.probe_calls.lock().expect("calls").is_empty(),
        "проба не звалась без ветки"
    );
}

/// #2610: повторное закрытие уже Done идемпотентно — гейт не судит,
/// проба не звается.
#[tokio::test]
async fn close_already_done_is_idempotent_without_probe() {
    let (u, board) = delivery_writer(Some(undelivered()));
    board.carrier.lock().expect("carrier").status = Status::Done;
    u.close(2208, false).await.expect("повторное Done проходит");
    assert!(
        board.probe_calls.lock().expect("calls").is_empty(),
        "проба не звалась на уже Done"
    );
}

#[tokio::test]
async fn claim_by_pair_session_is_refused_before_cell_write() {
    let state = Arc::new(crate::pipeline::tick_tests::MemState::empty());
    state.set_master_binding("developer", "uwuwu", "ses_pair", "m", "/c");
    let (u, board) = writecase(Arc::new(FakeFields::default()));
    let fields = u.fields.clone();
    let u = TaskWriteUseCase {
        board,
        fields,
        boards: vec![("uwuwu".into(), "Задачи uwuwu".into())],
        clock: Arc::new(crate::pipeline::tick_tests::FixedClock),
        state,
    };
    let err = u.claim(7, "ses_pair", None).await.unwrap_err().to_string();
    assert!(
        err.contains("мастер-пары"),
        "сессия пары не заявляет ячейку: {err}"
    );
    u.claim(7, "ses_row", None)
        .await
        .expect("построчная сессия заявляет ячейку как раньше");
}

#[test]
fn close_needs_reason_direct_review_silently_3572_3594() {
    use uwuwu_domain::Status;
    // Слово владельца 02.01.2027: пустая директ-строка в Review молча — кнопка
    // владельца не требует причины; вне Review и не-директ — гард судит.
    let needs = |status, direct| Status::close_needs_reason(status, false, false, true, direct);
    assert!(!needs(Status::UserReview, true));
    assert!(needs(Status::Todo, true));
    assert!(needs(Status::UserReview, false));
    assert!(!Status::close_needs_reason(
        Status::Todo,
        true,
        false,
        true,
        false
    ));
    assert!(!Status::close_needs_reason(
        Status::Todo,
        false,
        true,
        true,
        false
    ));
    assert!(!Status::close_needs_reason(
        Status::Todo,
        false,
        false,
        false,
        false
    ));
    assert!(!Status::close_needs_reason(
        Status::Done,
        false,
        false,
        true,
        false
    ));
}
