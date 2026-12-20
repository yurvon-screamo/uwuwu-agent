use super::*;
use uwuwu_usecase::{TurnError, TurnProbe};

/// Активность сообщения (ms): opencode 2.3 не несёт `time.updated` в
/// message-ответе — живые поля created/firstToken/streamed/completed
/// (живая проба прода 17.11: хвост = {created} для idle, {created,
/// firstToken, streamed, completed} для assistant). Порядок: самое
/// позднее из доступных.
pub(crate) fn message_activity_ms(msg: &Value) -> Option<u64> {
    let t = &msg["time"];
    t["updated"]
        .as_u64()
        .or_else(|| t["completed"].as_u64())
        .or_else(|| t["streamed"].as_u64())
        .or_else(|| t["firstToken"].as_u64())
        .or_else(|| t["created"].as_u64())
}

/// busy-вердикт сессии (#1231 семантика, #409 зомби-гард, #1547 живость):
/// busy ⟺ busy > idle И сессия обновлялась за последние 30 минут.
/// Возраст `time.busy` не доказывает оборванный ход: живой длинный ход
/// продолжает писать сообщения, оборванный — молчит.
pub(crate) fn session_busy(s: &serde_json::Value, now_ms: u64) -> bool {
    let busy_ms = s["time"]["busy"].as_u64();
    let idle_ms = s["time"]["idle"].as_u64();
    let updated_ms = s["time"]["updated"].as_u64();
    busy_ms.is_some_and(|b| idle_ms.is_none_or(|i| b > i))
        && updated_ms.is_some_and(|u| {
            now_ms.saturating_sub(u) < uwuwu_usecase::runtime_values::stale_update_ms()
        })
}

/// Тело ответа message-эндпоинта opencode: голый массив ИЛИ обёртка
/// {data: [...]} (обе формы в живом проде, opencode 2.3 — инцидент
/// «строки стоят, сессии спят» 17.11: last_activity_ms не знал обёртки,
/// вечное Ok(None) выключало сталл-детект целиком).
pub(crate) fn message_array(resp: &Value) -> Option<&Vec<Value>> {
    resp.as_array().or_else(|| resp["data"].as_array())
}

/// Экспорт сессии: тело ответа может быть data-обёрнуто (строка или
/// объект {info, messages}) или plain-текстом. Обёртка снимается в
/// обеих ветках (#2270): форма {info, messages} — единственная.
pub(crate) fn unwrap_export(resp: &Value) -> String {
    if let Some(text) = resp["data"].as_str() {
        return text.to_string();
    }
    if resp["data"].is_object() {
        return resp["data"].to_string();
    }
    if let Some(text) = resp.as_str() {
        return text.to_string();
    }
    resp.to_string()
}

/// Info сессии для сборки fallback-экспорта (#2562): data-обёртка
/// снимается при наличии; Null — транспортный класс (гард Null),
/// не-объект или чужой id — громкий Session: собранный дамп обязан
/// нести info именно этой сессии.
pub(crate) fn export_info(resp: &Value, session: &str, what: &str) -> UsecaseResult<Value> {
    if resp.is_null() {
        return Err(UsecaseError::ExecutorTransport(format!(
            "{what}: Null-тело ответа"
        )));
    }
    let inner = if resp.as_object().is_some_and(|o| o.contains_key("data")) {
        &resp["data"]
    } else {
        resp
    };
    if inner["id"].as_str() != Some(session) {
        return Err(UsecaseError::Session(format!(
            "{what}: info не-объект или чужой id — {}",
            inner["id"].as_str().unwrap_or("<нет>")
        )));
    }
    Ok(inner.clone())
}

/// Страница листинга сборки fallback-экспорта (#2562): голый массив
/// ИЛИ {data: [...]} с необязательным cursor.next. Null-тело —
/// ExecutorTransport (гард Null), иной конверт — громкий Session:
/// толерантный прецедент parse_session_page здесь сознательно не
/// копируется (пустая страница по битому конверту молча резала бы
/// хвост сборки).
pub(crate) fn export_page(resp: &Value, what: &str) -> UsecaseResult<(Vec<Value>, Option<String>)> {
    if resp.is_null() {
        return Err(UsecaseError::ExecutorTransport(format!(
            "{what}: Null-страница листинга"
        )));
    }
    if let Some(items) = resp.as_array() {
        return Ok((items.clone(), None));
    }
    let Some(items) = resp["data"].as_array() else {
        return Err(UsecaseError::Session(format!(
            "{what}: битый конверт страницы листинга"
        )));
    };
    let next = resp["cursor"]["next"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Ok((items.clone(), next))
}

/// Элементы страницы сборки (#2562) в общий список дословно:
/// не-объект элемент, элемент без id и дубль id (внутри страницы и
/// между страницами — общий `seen`) — громкий Session.
pub(crate) fn push_export_items(
    items: Vec<Value>,
    what: &str,
    seen: &mut std::collections::HashSet<String>,
    out: &mut Vec<Value>,
) -> UsecaseResult<()> {
    for item in items {
        let Some(obj) = item.as_object() else {
            return Err(UsecaseError::Session(format!(
                "{what}: элемент листинга не объект"
            )));
        };
        let Some(id) = obj
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        else {
            return Err(UsecaseError::Session(format!(
                "{what}: элемент листинга без id"
            )));
        };
        if !seen.insert(id.to_string()) {
            return Err(UsecaseError::Session(format!(
                "{what}: дубль id элемента {id}"
            )));
        }
        out.push(item);
    }
    Ok(())
}

/// Текст shell-сообщения живой формы (opencode 2.3.2, живая проба #1526):
/// {"type":"shell","command","status","output":{"output",...}}.
/// None — сообщение ещё в полёте (status running) или чужое.
pub(crate) fn shell_output(msg: &Value, command: &str) -> Option<String> {
    if msg["type"].as_str()? != "shell" {
        return None;
    }
    if msg["command"].as_str()? != command {
        return None;
    }
    match msg["status"].as_str()? {
        "running" => None,
        _ => Some(
            msg["output"]["output"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        ),
    }
}

/// Хвост журнала (order=desc): является ли самый свежий содержательный
/// блок (user|assistant) ассистентским. Служебные записи поверх ответа
/// (idle и пр., #1150/#1206 Common-1) пропускаются.
/// Страница списка сессий: сессии + курсор следующей страницы.
/// Курсор валиден только после ПОЛНОЙ страницы — opencode ставит
/// `cursor.next` даже на исчерпанном списке (проба живого API 17.11),
/// терминация пагинации — по неполной странице.
pub(crate) fn parse_session_page(
    resp: &serde_json::Value,
    limit: usize,
) -> (Vec<SessionInfo>, Option<String>) {
    let raw = if resp.is_array() {
        resp.clone()
    } else {
        resp["data"].clone()
    };
    let sessions: Vec<SessionInfo> = raw
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|s| {
                    // busy ⟺ busy > idle (сверено с бинарём 2.3.0, #1231),
                    // зомби-гард 30 мин (PR #409) — см. session_busy.
                    // При апгрейде opencode семантику перепроверить.
                    let now_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or_default();
                    let busy = session_busy(s, now_ms);
                    Some(SessionInfo {
                        id: s["id"].as_str()?.to_string(),
                        title: s["title"].as_str().unwrap_or_default().to_string(),
                        agent: s["agent"].as_str().unwrap_or_default().to_string(),
                        directory: s["location"]["directory"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                        updated_ms: s["time"]["updated"].as_u64().unwrap_or_default(),
                        parent_id: s["parentID"]
                            .as_str()
                            .or_else(|| s["parent_id"].as_str())
                            .map(str::to_string),
                        outcome: s["outcome"].as_str().unwrap_or_default().to_string(),
                        total_tokens: s["tokens"]["input"].as_u64().unwrap_or_default()
                            + s["tokens"]["output"].as_u64().unwrap_or_default(),
                        busy,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let next = if sessions.len() >= limit {
        resp["cursor"]["next"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(String::from)
    } else {
        None
    };
    (sessions, next)
}

pub(crate) fn latest_meaningful_is_assistant(msgs: &[serde_json::Value]) -> bool {
    msgs.iter()
        .find(|m| matches!(m["type"].as_str(), Some("user") | Some("assistant")))
        .map(|m| m["type"] == "assistant")
        .unwrap_or(false)
}

/// Модель ассистентского ответа (message.model: providerID/id) — по ней
/// видно, какая модель отказала в ходе (#2786).
pub(crate) fn assistant_model(msg: &serde_json::Value) -> Option<ModelRef> {
    let m = msg["model"].as_object()?;
    let provider = m.get("providerID")?.as_str()?;
    let id = m.get("id")?.as_str()?;
    if provider.is_empty() || id.is_empty() {
        return None;
    }
    Some(ModelRef::new(provider, id))
}

/// Ошибка провайдера в ассистентском ответе (#2786): message.error —
/// type/status/message + response.body. Сообщение склеивает message и
/// тело ответа (усечено 600 символов): у provider.rate-limit тело несёт
/// 429/1302/1308, а status в error может отсутствовать.
pub(crate) fn assistant_turn_error(msg: &serde_json::Value) -> Option<TurnError> {
    let err = msg["error"].as_object()?;
    let kind = err
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let status = err.get("status").and_then(|v| v.as_u64()).map(|v| v as u16);
    let message_text = err
        .get("message")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let body = err
        .get("response")
        .and_then(|r| r.get("body"))
        .and_then(|b| b.as_str())
        .unwrap_or_default();
    let mut message = String::from(message_text);
    if !body.is_empty() && !message.contains(body) {
        message.push(' ');
        message.push_str(body);
    }
    Some(TurnError {
        kind,
        status,
        message: message.chars().take(600).collect(),
    })
}

/// Проба терминального хода из хвоста журнала (#2793, формы среза 0):
/// хвост desc; ошибка — ошибка первой сверху idle при
/// `outcome="failed"`, иначе ошибка первого сверху ассистента с
/// ошибкой; смерть — `time.created` записи-источника выбранной ошибки;
/// `superseded` — первый сверху ассистент новее записи ошибки
/// (завершён он или ещё стримится — новый ход пошёл, ошибка позади).
/// User-записи superseded не ставят.
pub(crate) fn turn_probe_of(msgs: &[Value]) -> TurnProbe {
    let created = |m: &Value| m["time"]["created"].as_u64();
    let idle_idx = msgs
        .iter()
        .position(|m| m["type"] == "idle" && m["outcome"].as_str().is_some());
    let idle_outcome = idle_idx
        .and_then(|i| msgs[i]["outcome"].as_str())
        .map(str::to_string);
    let mut error: Option<TurnError> = None;
    let mut error_idx: Option<usize> = None;
    let mut death_created_ms: Option<u64> = None;
    if let Some(i) = idle_idx.filter(|&i| msgs[i]["outcome"] == "failed") {
        if let Some(e) = assistant_turn_error(&msgs[i]) {
            error_idx = Some(i);
            death_created_ms = created(&msgs[i]);
            error = Some(e);
        }
    }
    if error.is_none() {
        if let Some(i) = msgs
            .iter()
            .position(|m| m["type"] == "assistant" && m["error"].is_object())
        {
            error_idx = Some(i);
            death_created_ms = created(&msgs[i]);
            error = assistant_turn_error(&msgs[i]);
        }
    }
    let first_assistant_idx = msgs.iter().position(|m| m["type"] == "assistant");
    let superseded = matches!(
        (first_assistant_idx, error_idx),
        (Some(a), Some(e)) if a < e
    );
    TurnProbe {
        error,
        idle_outcome,
        superseded,
        death_created_ms,
    }
}

/// Токены assistant-поворота (Session.Message.Assistant.tokens): сумма
/// полей = занятость окна контекста, та же арифметика, что у TUI
/// (ADR-082, живые пробы 2.2.6/2.3). input обязателен — user/compaction/
/// служебные записи токенов не несут и отбрасываются формой.
fn turn_tokens(msg: &serde_json::Value) -> Option<u64> {
    let t = &msg["tokens"];
    let input = t["input"].as_u64()?;
    let sum = |field: &str| t[field].as_u64().unwrap_or(0);
    Some(
        input
            + sum("output")
            + sum("reasoning")
            + t["cache"]["read"].as_u64().unwrap_or(0)
            + t["cache"]["write"].as_u64().unwrap_or(0),
    )
}

/// Токены свежайшего assistant-поворота desc-хвоста; None — содержательных
/// поворотов нет (пустая/свежая сессия — компактировать нечего).
pub(crate) fn newest_assistant_tokens(msgs: &[serde_json::Value]) -> Option<u64> {
    msgs.iter()
        .filter(|m| m["type"] == "assistant")
        .find_map(turn_tokens)
}
