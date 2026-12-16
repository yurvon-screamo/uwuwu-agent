use super::*;

impl TaskWriteUseCase {
    pub(super) async fn set_body_impl(
        &self,
        project: &str,
        number: u64,
        body_md: Option<&str>,
    ) -> UsecaseResult<BodyWriteReceipt> {
        // общий хвост секционного пути: свой гард уже судил собранное
        // тело в `section_build` — второй суд здесь запрещён (#2624)
        let (board, clean, _) = self.set_body_prepare(project, number, body_md).await?;
        self.deliver_body(&board, number, &clean, false).await
    }

    /// Полный путь `task_body` (#2624): после стрипа обёрток и гарда
    /// вложений (`set_body_prepare`) — телесное плечо shrink-гарда
    /// мерами полного тела, затем доставка. Явная очистка — осознанный
    /// акт без чтения носителя и без гарда (паритет с секцией).
    pub(super) async fn set_body_full_impl(
        &self,
        project: &str,
        number: u64,
        write: BodyWrite<'_>,
    ) -> UsecaseResult<BodyWriteReceipt> {
        let (board, clean, explicit_clear) =
            self.set_body_prepare(project, number, write.body).await?;
        let confirmed = self
            .full_body_shrink_confirmed(&board, number, &clean, explicit_clear, write.confirm)
            .await?;
        self.deliver_body(&board, number, &clean, confirmed).await
    }

    async fn set_body_prepare(
        &self,
        project: &str,
        number: u64,
        body_md: Option<&str>,
    ) -> UsecaseResult<(String, String, bool)> {
        let board = self.board_of(project);
        // project вне конфига — громкий отказ (паритет task_body_section):
        // мусорный project не пишет «мимо доски» молча (ревью #1331 Low)
        if board.is_empty() {
            return Err(UsecaseError::Board(format!(
                "project «{project}» is not in the config"
            )));
        }
        // Гард пустой записи (#1572, сценарий 1): «параметр отсутствует» ≠
        // «явно пустая строка» (Option vs Some("")) — мутация без контента
        // молча стирала носитель (инстансы tool-project #31, 22–23.11: босый
        // «empty body» дважды прочитан знающим агентом как успех). Отказ
        // несёт длину текущего тела и рецепт хода (ADR-065: отказ с
        // рецептом вместо тихой деградации); явная пустая строка —
        // осознанная очистка (транспорт доносит её присутствующим
        // значением — живая проба 24.11, task_clean ack:"").
        let Some(input) = body_md else {
            let current = self.board.read_issue(&board, number).await?;
            return Err(UsecaseError::Board(format!(
                "body of #{number}: write refused — the `body` parameter is absent or not a \
                 string; task_body REPLACES the whole carrier body (write, not read; current \
                 body: {} bytes). Read the body via task_get; to clear deliberately pass \
                 body: \"\"",
                current.body.len()
            )));
        };
        // явная пустая/whitespace строка — осознанная очистка (до стрипа:
        // whitespace не даёт эффективного контента и не маскирует мусор);
        // пишется пустое тело, whitespace-мусор носителем не становится
        let explicit_clear = input.trim().is_empty();
        // инвариант на границе: тело без fm и без дисплей-шапки task_get
        // (агенты могут копировать старый канон — сервер держит «fm снесён»
        // сам, #1151; fm-стек инцидента #1331)
        // Срез обёрток и гард композитной карточки собраны в `embedded_card`:
        // здесь один вызов. Для `task_body_section` вводом служит собранное
        // тело, поэтому номер строки в отказе указывает на строку собранного
        // тела, а не на строку переданной дельты (замечание Low ревью).
        let clean: String = if explicit_clear {
            String::new()
        } else {
            embedded_card::clean(input, number)?
        };
        // Гард пустой записи судит по ЭФФЕКТИВНОМУ контенту — тому, что
        // уйдёт в replace_body (ревью #1572 Common-1): fm-блок или шапка
        // task_get непусты как строка, но strip срезает их в пустоту —
        // иначе стирание носителя под квитанцию «replaced; 0 bytes». Такой
        // вход — не осознанная очистка, а ошибка копирования: отказ с
        // рецептом (ADR-065), очистка — только явной пустой строкой
        // (задокументирована в дескрипторе, whitespace ей равна).
        if !explicit_clear && clean.trim().is_empty() {
            let current = self.board.read_issue(&board, number).await?;
            return Err(UsecaseError::Board(format!(
                "body of #{number}: write refused — the `body` parameter carries no effective \
                 content (only fm/task_get-header wrapping or a comments tail from a copied \
                 card, stripped on the boundary); \
                 task_body REPLACES the whole carrier body (write, not read; current body: \
                 {} bytes). Read the body via task_get; for a large body pass `body_blob` \
                 with a blob key; to clear deliberately pass body: \"\"",
                current.body.len()
            )));
        }
        // #2114: тот же гард на второй точке записи (и на секционной —
        // set_body_section собирает тело и зовёт set_body). Пустое тело
        // заявления вложения не несёт — явная очистка проходит.
        crate::attachment_guard::guard(&clean)?;
        Ok((board, clean, explicit_clear))
    }

    async fn deliver_body(
        &self,
        board: &str,
        number: u64,
        clean: &str,
        confirmed: bool,
    ) -> UsecaseResult<BodyWriteReceipt> {
        self.board.replace_body(number, clean).await?;
        // контрольное чтение носителя: квитанция = факт доставки (#1331)
        let repo = self.board.clone();
        let bd = board.to_string();
        let expected = clean.to_string();
        // Прод-носитель PostgreSQL отдаёт N(clean)=compose(split(clean)),
        // а не clean (#2706); дословные носители отдают clean. Оба — доставка.
        let (statement, result) = uwuwu_domain::split_body(clean);
        let normalized = uwuwu_domain::compose_body(&statement, &result);
        // future владеет копиями захваченного — ссылки из тела FnMut-
        // замыкания не ускользают (lifetime-гард компилятора)
        match verify_carrier(
            self.clock.as_ref(),
            move || {
                let repo = repo.clone();
                let bd = bd.clone();
                async move { repo.read_issue(&bd, number).await }
            },
            move |v: &crate::ports::IssueView| v.body == expected || v.body == normalized,
        )
        .await
        {
            Delivery::Verified(view) => Ok(BodyWriteReceipt {
                body_hash: md_section::body_hash(&view.body),
                body_size: view.body.len(),
                verified: true,
                confirmed,
            }),
            Delivery::Stale => {
                tracing::error!(
                    event = "write.delivery_mismatch",
                    kind = "body",
                    number,
                    "Запись тела не подтвердилась контрольным чтением носителя"
                );
                Err(UsecaseError::Board(format!(
                    "body #{number}: the write was not confirmed by reading the carrier — \
                     the carrier returns something other than what was written; do not retry blindly, verify via task_get"
                )))
            }
            Delivery::Blind => {
                tracing::warn!(
                    event = "write.delivery_unverified",
                    kind = "body",
                    number,
                    "Контрольное чтение носителя не удалось — квитанция от отправленного тела"
                );
                Ok(BodyWriteReceipt {
                    body_hash: md_section::body_hash(clean),
                    body_size: clean.len(),
                    verified: false,
                    confirmed,
                })
            }
        }
    }
}

/// Тело новой задачи: чистый markdown (fm снесён; приоритет/тип — нативные поля).
/// Инвариант держит граница: fm-шапку (агенты копируют старый канон)
/// вырезаем из любого входа — тело не несёт fm независимо от дисциплины
/// вызывающего (инцидент #1151: дример завёл задачу с fm в теле).
pub(crate) fn render_create_body(spec: &NewTask) -> UsecaseResult<String> {
    let safe_title: String = spec
        .title
        .chars()
        .take(crate::runtime_values::title_max_chars())
        .collect();
    let composed = uwuwu_domain::compose_body(&spec.statement, &spec.result);
    let content = if composed.is_empty() {
        safe_title
    } else {
        // Тот же детектор, что в set_body (#2270, п. 6): fm-шапка и
        // дисплей-шапка task_get срезаются на границе (#1151, #1331),
        // композит карточки в середине — отказ ДО create_issue.
        embedded_card::clean_labeled(&composed, "new task body")?
    };
    // тело уже в канон-форме (агенты шлют «## Постановка…») — не дублируем
    // H2 (инцидент #1149: скелет prepend'ался к готовому телу)
    Ok(if content.trim_start().starts_with('#') {
        format!("{content}\n")
    } else {
        format!("## Постановка\n\n{content}\n")
    })
}
