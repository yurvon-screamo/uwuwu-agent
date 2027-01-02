use super::*;

impl TaskWriteUseCase {
    pub(super) async fn create_impl(
        &self,
        project: &str,
        spec: NewTask,
    ) -> UsecaseResult<CreateReceipt> {
        let (board, rendered_body) = self.create_prepare(project, &spec).await?;
        let number = self
            .create_issue(&board, project, &spec, &rendered_body)
            .await?;
        self.create_cells(&board, number, &spec).await?;
        let status = self.create_birth_status(&board, number, &spec).await?;
        Ok(CreateReceipt {
            number,
            status,
            url: self.board.issue_html_url(number).await,
        })
    }

    async fn create_prepare(
        &self,
        project: &str,
        spec: &NewTask,
    ) -> UsecaseResult<(String, String)> {
        if spec.title.trim().is_empty() {
            return Err(UsecaseError::Board("title is empty".into()));
        }
        // #2114: заявленное вложение без URL — отказ до чтения доски и
        // create_issue (строки нет, рецепт в тексте отказа).
        crate::attachment_guard::guard(&uwuwu_domain::compose_body(&spec.statement, &spec.result))?;
        // #2270 (п. 6): рендер тела — до любой сети; карточка в середине
        // тела отказывает здесь, а не уходит в create_issue.
        let rendered_body = render_create_body(spec)?;
        let board = self.board_of(project);
        if board.is_empty() {
            return Err(UsecaseError::Board(format!(
                "project «{project}» is not in the config"
            )));
        }
        let rows = self.board.read_board(&board).await?;
        self.dup_check(&rows, spec.title.trim())?;
        // холодный ящик (#1293): закрытые строки покидают снапшот, и
        // снапшот-гард слепнет к старым тайтлам — точное равенство
        // добивается поиском issues (REST, вне GraphQL-бюджета):
        // инвариант «тайтл уникален» не сужается вместе с доской.
        // Транзиентный сбой поиска (Low-2 ревью) — fail-open с warn:
        // снапшот-гард остаётся первичным рубежом, create не валим
        let cold = match self.board.issues_with_title(spec.title.trim()).await {
            Ok(found) => found,
            Err(e) => {
                tracing::warn!(
                    event = "dup_check.search_failed",
                    title = %spec.title.trim(),
                    error = %e,
                    "the REST title search is unavailable — the cold guard is skipped (the primary snapshot guard already ran)"
                );
                Vec::new()
            }
        };
        if !cold.is_empty() {
            return Err(UsecaseError::Board(format!(
                "title «{}» is already taken by issue #{} — duplicates forbidden (the row is outside the snapshot: cold box)",
                spec.title.trim(),
                cold[0]
            )));
        }
        // Глубина (#2163) и классы строки — взаимоисключающие оси:
        // direct-строка идёт мимо всех стадий, укороченная глубина
        // закрывает тест-контур, draft вне пайплайна. Пары «draft × direct»
        // и «draft × не-Полная глубина» — отказ громкий, носитель чист.
        // Direct × не-полная глубина легальна (#3158): глубина direct-трубу
        // не маршрутизирует, пара безвредна.
        let create_depth = spec.depth.unwrap_or_default();
        if spec.draft && spec.direct {
            return Err(UsecaseError::Board(
                "draft and direct are mutually exclusive — a row cannot be outside the pipeline and run the direct pipe at once".into(),
            ));
        }
        if spec.draft && create_depth.is_short() {
            return Err(UsecaseError::Board(
                "draft and a non-full depth are mutually exclusive — a draft is outside the pipeline and has no depth shorter than full".into(),
            ));
        }
        Ok((board, rendered_body))
    }

    async fn create_issue(
        &self,
        board: &str,
        project: &str,
        spec: &NewTask,
        rendered_body: &str,
    ) -> UsecaseResult<u64> {
        let number = self
            .board
            .create_issue(
                board,
                project,
                spec.title.trim(),
                rendered_body,
                Some(naming::task_type_native_name(
                    spec.kind.unwrap_or(uwuwu_domain::TaskType::Feature),
                )),
            )
            .await?;
        Ok(number)
    }

    async fn create_cells(&self, board: &str, number: u64, spec: &NewTask) -> UsecaseResult<()> {
        // тип уехал в теле POST create (нативный issue Type, #1271):
        // атомарно, дрейф между issue и полем невозможен; тихий дроп
        // без push-доступа ловит сверка эха на границе носителя
        // Приоритет/Complexity/Automerge/Direct/Depth — ячейки снапшота доски:
        // единая точка записи board-адаптера с кеш-гигиеной (#1258; add_to_board
        // инвалидирует ДО записи полей — окно кеша без полей закрывается
        // адаптером). Автомерж пишется всегда — состояние на носителе явно
        // (канон #1232); direct всегда (#1357: on/off, не умолчание
        // чтения), глубина — когда аргумент передан (пустая = Полный).
        let priority = if spec.priority.is_empty() {
            // direct-строке поля разбора пишет create (развилка 2 плана):
            // пустой priority → medium (дефолт владельца 13.11); обычная
            // create-строка — None (гейт выхода из Analys требует явности).
            // draft (#1922) тоже пишет medium: владелец может поднять его
            // сразу в In Progress мимо выхода из Analys — пустой priority
            // поставил бы строку последней в очереди CUP (review #585).
            if spec.direct || spec.draft {
                Some("medium")
            } else {
                None
            }
        } else {
            Some(spec.priority.as_str())
        };
        let complexity = if spec.complexity.is_empty() {
            Some(naming::complexity_name(uwuwu_domain::Complexity::Regular))
        } else {
            Some(spec.complexity.as_str())
        };
        self.board
            .set_board_cells(
                board,
                number,
                priority,
                Some(spec.automerge),
                Some(spec.direct),
                spec.depth.map(naming::depth_name),
                complexity,
            )
            .await?;
        Ok(())
    }

    async fn create_birth_status(
        &self,
        board: &str,
        number: u64,
        spec: &NewTask,
    ) -> UsecaseResult<Status> {
        // direct (#1357): строка рождается в In Progress — фабрика по ней
        // не спавнит (decide гасит спавн-ветку), работу ведёт сессия
        // поручения. draft (#1922): строка уходит в Draft — вне пайплайна;
        // оба статуса ставятся после add_to_board-дефолта Analys, как и
        // в оригинальном direct-пути. Аналитик-гейт не ветвится: это не
        // edit-переход из Analys; окно Analys — запросы одного usecase-вызова.
        let status = if spec.draft {
            self.board.set_status(board, number, Status::Draft).await?;
            Status::Draft
        } else if spec.direct {
            self.board
                .set_status(board, number, Status::InProgress)
                .await?;
            Status::InProgress
        } else {
            Status::Analys
        };
        Ok(status)
    }

    pub(super) fn dup_check(&self, rows: &[Task], title: &str) -> UsecaseResult<()> {
        // ADR-009: отказ называет номер существующей строки — ретрай
        // после нечитаемого ответа не рождает дубль (#3089).
        if let Some(dup) = rows.iter().find(|t| t.title() == title) {
            return Err(UsecaseError::Board(format!(
                "task_create refused (ADR-009): title «{title}» already exists on the board — \
                 the row is #{}, duplicates forbidden; do not retry with a changed title",
                dup.number()
            )));
        }
        Ok(())
    }
}
