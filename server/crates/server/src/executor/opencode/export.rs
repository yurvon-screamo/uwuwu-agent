use super::*;

/// Размер страницы fallback-сборки экспорта (#2562): в допуске
/// носителя флота (потолок limit — 200 по живой пробе среза 0).
const EXPORT_PAGE_LIMIT: usize = 50;
/// Кап страниц сборки (#2562): превышение — громкий Session, сборке
/// из зацикленного курсора нет бесконечного пути.
const EXPORT_MAX_PAGES: usize = 1000;

/// Percent-encode значения курсора в query (#2562): курсор флота —
/// base64 JSON со знаками +/=, голый в URL их не переживёт.
fn percent_encode_cursor(cursor: &str) -> String {
    let mut out = String::with_capacity(cursor.len());
    for b in cursor.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

impl OpencodeClient {
    pub(super) async fn export_session_op(&self, session: &str) -> UsecaseResult<String> {
        let whole = self
            .call(
                None,
                &format!("/experimental/session/{session}/export"),
                reqwest::Method::GET,
                None,
            )
            .await;
        match whole {
            Ok((status, resp)) => {
                // Классификация сессии (#2496, канон #1288): 404/400
                // экспорта — SessionNotFound, прочие статусы — прежний
                // Session; сборку запускает только транспортный класс.
                Self::check_session(status, &format!("export {session}"))?;
                // Гард Null (#2562): тихий Null тела целого экспорта
                // обязан стать сборкой, а не дампом «null».
                if resp.is_null() {
                    return self
                        .assemble_export(session, "Null-тело целого экспорта")
                        .await;
                }
                Ok(unwrap_export(&resp))
            }
            Err(e) if e.is_executor_transport() => {
                let reason = e.to_string();
                self.assemble_export(session, &reason).await
            }
            Err(e) => Err(e),
        }
    }

    /// Fallback-сборка экспорта из GET /session и постраничного
    /// листинга сообщений (#2562, дословная по пробе среза 0):
    /// элементы страниц равны элементам целого экспорта, служебные
    /// типы проходят как есть. Громкие ветки вместо частичного дампа:
    /// битый конверт, чужой id info, не-объект/без-id элемент, дубль
    /// id (внутри страницы и между страницами), повтор курсора,
    /// полная страница без cursor.next, кап страниц.
    async fn assemble_export(&self, session: &str, reason: &str) -> UsecaseResult<String> {
        tracing::warn!(
            event = "executor.export_fallback",
            session,
            reason,
            "целый экспорт недоступен — сборка из листинга сообщений"
        );
        let (status, resp) = self
            .call(
                None,
                &format!("/session/{session}"),
                reqwest::Method::GET,
                None,
            )
            .await?;
        Self::check_session(status, &format!("session info {session}"))?;
        let info = export_info(&resp, session, &format!("session info {session}"))?;
        let mut messages: Vec<Value> = Vec::new();
        let mut seen_ids = std::collections::HashSet::new();
        let mut seen_cursors = std::collections::HashSet::new();
        let mut cursor: Option<String> = None;
        let mut pages = 0usize;
        loop {
            if pages >= EXPORT_MAX_PAGES {
                return Err(UsecaseError::Session(format!(
                    "export assemble {session}: кап страниц сборки превышен"
                )));
            }
            pages += 1;
            // Один литерал пути на вызов (канарейка маршрутов #1329):
            // суффикс страницы — данные, не маршрут.
            let suffix = match &cursor {
                None => "&order=asc".to_string(),
                Some(c) => format!("&cursor={}", percent_encode_cursor(c)),
            };
            let path = format!("/session/{session}/message?limit={EXPORT_PAGE_LIMIT}{suffix}");
            // Один сайт вызова на страницу (канарейка маршрутов #1329): пустая
            // (Null) страница при живом листинге (#3019, инстанс 23.12: три
            // вызова одним текстом) — один повтор той же страницы; держится —
            // громкий отказ, который прямо говорит, что сессия жива и это
            // не session_gone.
            let (items, next) = 'page: {
                let mut attempt = 0;
                loop {
                    attempt += 1;
                    let (status, resp) = self.call(None, &path, reqwest::Method::GET, None).await?;
                    Self::check_page(status, &format!("export page {session}"))?;
                    match export_page(&resp, &format!("export page {session}")) {
                        Ok(page) => break 'page page,
                        Err(e) if !e.is_executor_transport() => return Err(e),
                        Err(_) if attempt > 1 => {
                            break 'page export_page(
                                &resp,
                                &format!(
                                    "export page {session} (page {pages}, repeated): empty listing page — \
                                     the session is alive (session info read), this is NOT session_gone; \
                                     transport or executor fault: retry the call"
                                ),
                            )?;
                        }
                        Err(_) => tracing::warn!(
                            event = "executor.export_page_null",
                            session,
                            page = pages,
                            with_cursor = cursor.is_some(),
                            "Пустая страница листинга сборки экспорта — один повтор"
                        ),
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                }
            };
            let count = items.len();
            push_export_items(
                items,
                &format!("export assemble {session}"),
                &mut seen_ids,
                &mut messages,
            )?;
            if count < EXPORT_PAGE_LIMIT {
                break;
            }
            let Some(next) = next else {
                return Err(UsecaseError::Session(format!(
                    "export assemble {session}: полная страница без cursor.next"
                )));
            };
            if !seen_cursors.insert(next.clone()) {
                return Err(UsecaseError::Session(format!(
                    "export assemble {session}: повтор cursor.next"
                )));
            }
            cursor = Some(next);
        }
        tracing::info!(
            event = "executor.export_assembled",
            session,
            pages,
            messages = messages.len(),
            "fallback-экспорт собран из листинга"
        );
        Ok(serde_json::json!({ "info": info, "messages": messages }).to_string())
    }

    pub(super) async fn last_activity_ms_op(&self, session: &str) -> UsecaseResult<Option<u64>> {
        let (status, resp) = self
            .call(
                None,
                &format!("/session/{session}/message?limit=1&order=desc"),
                reqwest::Method::GET,
                None,
            )
            .await?;
        Self::check(status, &format!("message tail {session}"))?;
        // обе формы ответа: массив и {data:[...]} (opencode 2.3) — иначе
        // вечное Ok(None) гасит сталл-детект (инцидент 17.11)
        Ok(message_array(&resp)
            .and_then(|msgs| msgs.first())
            .and_then(message_activity_ms))
    }

    /// Маркер незавершённой компакции (#1857): свежайшее сообщение хвоста
    /// (limit=1, order=desc) — compaction со status=running. Форма
    /// сообщения — живая схема исполнителя (opencode 2.4.3,
    /// Session.Message.Compaction.Running: type/status/reason, time
    /// содержит только created). Завершённая/упавшая компакция маркером
    /// не считается — ходы сессии снова свободны. Обе формы ответа
    /// (массив и {data:[...]}) — иначе вечное Ok(None) (инцидент 17.11).
    /// Голова compaction/running БЕЗ читаемого времени — Err, не Ok(None):
    /// «маркер есть, проба недостоверна» (ProbeFailed у гейта, #1281);
    /// None означал бы «маркера нет» — ту самую ложную парковку.
    pub(super) async fn compaction_running_ms_op(
        &self,
        session: &str,
    ) -> UsecaseResult<Option<u64>> {
        let (status, resp) = self
            .call(
                None,
                &format!("/session/{session}/message?limit=1&order=desc"),
                reqwest::Method::GET,
                None,
            )
            .await?;
        Self::check(status, &format!("compaction tail {session}"))?;
        message_array(&resp)
            .and_then(|msgs| msgs.first())
            .filter(|msg| msg["type"] == "compaction" && msg["status"] == "running")
            .map(|msg| {
                message_activity_ms(msg).ok_or_else(|| {
                    UsecaseError::Session(format!(
                        "compaction running без читаемого времени — \
                         маркер есть, проба недостоверна ({session})"
                    ))
                })
            })
            .transpose()
    }

    /// Занятость окна контекста (#1221): токены свежайшего assistant-
    /// поворота против лимита модели из каталога исполнителя. Сбои
    /// хвоста — Err; «не измерить» (нет поворотов / нет лимита) —
    /// Ok(None), не стреляем.
    pub(super) async fn context_usage_pct_op(
        &self,
        session: &str,
        model: &ModelRef,
    ) -> UsecaseResult<Option<f64>> {
        let (status, resp) = self
            .call(
                None,
                &format!(
                    "/session/{session}/message?limit={}&order=desc",
                    uwuwu_usecase::runtime_values::list_limit()
                ),
                reqwest::Method::GET,
                None,
            )
            .await?;
        Self::check(status, &format!("message tail {session}"))?;
        let Some(tokens) = message_array(&resp).and_then(|m| newest_assistant_tokens(m)) else {
            return Ok(None);
        };
        let Some(limit) = self.model_context_limit_op(model).await? else {
            return Ok(None);
        };
        Ok(Some(tokens as f64 / limit as f64 * 100.0))
    }

    /// POST /session/:id/compact (#1221, ADR-082): durable admission —
    /// результат (compaction-сообщение в хвосте) асинхронный, Ok —
    /// заявка принята исполнителем.
    pub(super) async fn compact_session_op(&self, session: &str) -> UsecaseResult<()> {
        let (status, _) = self
            .call(
                None,
                &format!("/session/{session}/compact"),
                reqwest::Method::POST,
                Some(serde_json::json!({})),
            )
            .await?;
        Self::check(status, &format!("compact {session}"))
    }

    /// Живые фоновые джобы сессии (#1823):
    /// `GET /experimental/job?sessionID={id}&status=running` — вид живой,
    /// не БД (завершённые исчезают из выдачи сразу, рестарт сервиса
    /// убивает джобы). Ok(None) — running-джобов нет; Ok(Some(age)) —
    /// возраст младшего (now − max Job.Time.started, uwuwu#3009): долгоживущий
    /// джоб рядом с молодым не отключает подавление — горизонт меряет давность
    /// последнего живого фона. Вид не фильтруется:
    /// любой running-джоб = жизнь (живой Job.Kind: shell | subagent |
    /// image | video | codemode — сверено по openapi 02.12). Неуспех /
    /// не-массив data / SessionNotFound — Err: гейт деградирует к
    /// прежней механике, не тихий Ok(None).
    pub(super) async fn background_busy_op(&self, session: &str) -> UsecaseResult<Option<u64>> {
        let (status, resp) = self
            .call(
                None,
                &format!("/experimental/job?sessionID={session}&status=running"),
                reqwest::Method::GET,
                None,
            )
            .await?;
        Self::check(status, &format!("job {session}"))?;
        let jobs = resp.get("data").and_then(|d| d.as_array()).ok_or_else(|| {
            UsecaseError::Session(format!("job {session}: неожиданная форма ответа"))
        })?;
        if jobs.is_empty() {
            return Ok(None);
        }
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        // Строгость намеренная (#1823, ревью Low): started — required
        // по openapi; джоб без started молча дропался бы из max и мог
        // оказаться младшим (возраст занижен → лишнее подавление).
        // Дрейф формы = Err (философия пробы), не угадывание возраста.
        let mut youngest: Option<u64> = None;
        for job in jobs {
            let Some(started) = job
                .get("time")
                .and_then(|t| t.get("started"))
                .and_then(|s| s.as_u64())
            else {
                return Err(UsecaseError::Session(format!(
                    "job {session}: нет time.started в выдаче"
                )));
            };
            youngest = Some(youngest.map_or(started, |m: u64| m.max(started)));
        }
        let Some(started) = youngest else {
            return Err(UsecaseError::Session(format!(
                "job {session}: пустая выдача после парсинга"
            )));
        };
        Ok(Some(now_ms.saturating_sub(started)))
    }
}
