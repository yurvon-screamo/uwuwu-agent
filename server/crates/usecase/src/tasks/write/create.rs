use super::*;

impl TaskWriteUseCase {
    pub(super) async fn create_impl(&self, project: &str, spec: NewTask) -> UsecaseResult<u64> {
        let board = self.create_prepare(project, &spec).await?;
        let number = self.create_issue(&board, project, &spec).await?;
        self.create_cells(&board, number, &spec).await?;
        self.create_birth_status(&board, number, &spec).await?;
        Ok(number)
    }

    async fn create_prepare(&self, project: &str, spec: &NewTask) -> UsecaseResult<String> {
        if spec.title.trim().is_empty() {
            return Err(UsecaseError::Board("title is empty".into()));
        }
        // #2114: заявленное вложение без URL — отказ до чтения доски и
        // create_issue (строки нет, рецепт в тексте отказа).
        crate::attachment_guard::guard(&spec.body_md)?;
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
        // и «draft/direct × не-Полная глубина» — отказ громкий, носитель чист.
        let create_depth = spec.depth.unwrap_or_default();
        if spec.draft && spec.direct {
            return Err(UsecaseError::Board(
                "draft and direct are mutually exclusive — a row cannot be outside the pipeline and run the direct pipe at once".into(),
            ));
        }
        if spec.direct && create_depth.is_short() {
            return Err(UsecaseError::Board(
                "direct and a non-full depth are mutually exclusive — a direct row bypasses every stage, so its depth stays full".into(),
            ));
        }
        if spec.draft && create_depth.is_short() {
            return Err(UsecaseError::Board(
                "draft and a non-full depth are mutually exclusive — a draft is outside the pipeline and has no depth shorter than full".into(),
            ));
        }
        Ok(board)
    }

    async fn create_issue(&self, board: &str, project: &str, spec: &NewTask) -> UsecaseResult<u64> {
        let number = self
            .board
            .create_issue(
                board,
                project,
                spec.title.trim(),
                &render_create_body(spec),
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
    ) -> UsecaseResult<()> {
        // direct (#1357): строка рождается в In Progress — фабрика по ней
        // не спавнит (decide гасит спавн-ветку), работу ведёт сессия
        // поручения. draft (#1922): строка уходит в Draft — вне пайплайна;
        // оба статуса ставятся после add_to_board-дефолта Analys, как и
        // в оригинальном direct-пути. Аналитик-гейт не ветвится: это не
        // edit-переход из Analys; окно Analys — запросы одного usecase-вызова.
        if spec.draft {
            self.board.set_status(board, number, Status::Draft).await?;
        } else if spec.direct {
            self.board
                .set_status(board, number, Status::InProgress)
                .await?;
        }
        Ok(())
    }

    pub(super) fn dup_check(&self, rows: &[Task], title: &str) -> UsecaseResult<()> {
        if rows.iter().any(|t| t.title() == title) {
            return Err(UsecaseError::Board(format!(
                "title «{title}» already exists on the board — duplicates forbidden"
            )));
        }
        Ok(())
    }
}

/// Тело новой задачи: чистый markdown (fm снесён; приоритет/тип — нативные поля).
/// Инвариант держит граница: fm-шапку (агенты копируют старый канон)
/// вырезаем из любого входа — тело не несёт fm независимо от дисциплины
/// вызывающего (инцидент #1151: дример завёл задачу с fm в теле).
pub(crate) fn render_create_body(spec: &NewTask) -> String {
    let safe_title: String = spec
        .title
        .chars()
        .take(crate::runtime_values::title_max_chars())
        .collect();
    let content = if spec.body_md.is_empty() {
        safe_title
    } else {
        // fm и дисплей-шапка task_get — на границе (инвариант сервера,
        // #1151; fm-стек инцидента #1331)
        strip_comments_tail(crate::fm_lite::strip(strip_task_get_header(&spec.body_md)))
    };
    // тело уже в канон-форме (агенты шлют «## Постановка…») — не дублируем
    // H2 (инцидент #1149: скелет prepend'ался к готовому телу)
    if content.trim_start().starts_with('#') {
        format!("{content}\n")
    } else {
        format!("## Постановка\n\n{content}\n")
    }
}
