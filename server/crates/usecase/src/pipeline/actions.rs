//! Действия тика: спавн стадии (bootstrap /command → сессия в env),
//! wakeup по свежим комментам, автомерж (проба PR → мерж без закрытия / bounce).

use crate::error::{UsecaseError, UsecaseResult};
use crate::naming;
use crate::pipeline::tick::{
    BoardPlan, CupGate, RowContext, SpawnHold, TickOutcome, TickPlan, TickUseCase,
};
use crate::ports::{CommentChannel, CommentRef, Liveness, SessionSpec};
use crate::router::Gateway;
use uwuwu_domain::{
    gate_with_high_bypass, sighting_known, Action, Agent, AgentSlot, Gate, LoopOutcome, Priority,
    Slot, SpawnLoop, SpawnPolicy, Status, Task,
};

/// Итог попытки будильника/респавна stage-сессии.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeAct {
    /// Живой сессии доставлен свежий коммент.
    Woke,
    /// Мёртвая сессия зареспавнена (фактический спавн).
    Respawned,
    /// Запуск агента отложен политикой (пик/CUP) — сталл-пасс не нужен.
    Deferred,
    /// Гард «живая сессия в env» держит запуск (#1163).
    Guarded,
    /// Список исполнителя недоступен — респавн без зрения невозможен (#1263).
    GuardedBlind,
    /// Нечего будить: тишина, коммент уже отработан или луп-эскалация.
    None,
}

/// Телеметрия хвоста одной строкой на точку (#2682): id комментариев
/// и штампы авторов `kind:ref` через запятую — delivered и sliced
/// называют, что именно уехало/было срезано (различение эха в S5).
fn comment_stamps(comments: &[&CommentRef]) -> (String, String) {
    let ids = comments
        .iter()
        .map(|c| c.id.as_str())
        .collect::<Vec<_>>()
        .join(",");
    let stamps = comments
        .iter()
        .map(|c| {
            format!(
                "{}:{}",
                c.actor_kind,
                c.actor_ref.as_deref().unwrap_or_default()
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    (ids, stamps)
}

/// Итог маршрутизации потерянной сессии (#1288).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LostAct {
    /// Resurrection удалась — новая сессия в ячейке.
    Respawned,
    /// Порог потерянных доставок достигнут — Needs attention.
    Escalated,
    /// Гвард держит respawn: живая сестра в env строки.
    Guarded,
    /// Список исполнителя недоступен — hold без зрения (#1263).
    GuardedBlind,
    /// Пик/CUP держит respawn — ретрай следующим тиком.
    Deferred,
    /// Десинк-счётчик растёт внутри порога; либо луп-гвард сам
    /// эскалировал / внутренний отказ — исход учтён без outcome-счётчика.
    Counted,
}

/// Исход автомержа (#2613): вызывающий (delivery.rs) по нему решает очистку
/// маркера эпизода и публикацию closed-terminal следа.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutomergeOutcome {
    /// PR смержен этим вызовом.
    Merged,
    /// Прочие исходы (bounce уже сделан, ожидание, уже смержен).
    Other,
    /// Закрытый целевой PR: строка остаётся в Review без bounce; url —
    /// цель пробы (иначе ячейка), head_ref — голова PR из пробы.
    ClosedTerminal {
        url: Option<String>,
        head_ref: Option<String>,
    },
    /// Мерж уже идёт в форже (#2631): merge-API ответил классом
    /// already-in-progress, перепроба ещё видит PR открытым (или
    /// отказала инфраструктурно) — строка остаётся в Review без
    /// bounce, эпизодную публикацию делает вызывающий (delivery.rs),
    /// следующим тиком мерж предлагается снова.
    MergeInProgress { url: String },
}

/// Собственный ли закрытый PR строки (#2613, вариант В): голова PR равна
/// ветке строки. Чужая/неизвестная голова или пустая ветка — не свой.
fn closed_is_own_head(head_ref: &Option<String>, branch: Option<&str>) -> bool {
    match (head_ref.as_deref(), branch) {
        (Some(head), Some(branch)) => !branch.is_empty() && head == branch,
        _ => false,
    }
}

/// Маркер потери bootstrap-сессии на команде task-env (#3400): отличает
/// её от 404 рабочей сессии (lost-контур), повторится только она.
const BOOTSTRAP_LOST: &str = "bootstrap task-env (session lost): ";

/// Модель спавна стадии и её фолбэк на создании (#2738): бандл
/// параметров spawn_stage_inner (канон числа аргументов).
struct StageModel<'a> {
    work: &'a uwuwu_domain::SpawnModel,
    create_fallback: Option<&'a uwuwu_domain::SpawnModel>,
}

impl TickUseCase {
    /// Спавн агента стадии: bootstrap-сессия в мастер-чекауте готовит env
    /// детерминированной slash-командой (task-env, shell-блоки без LLM),
    /// рабочая сессия стартует прямо в ворктри, bootstrap гасится.
    pub async fn spawn_stage(
        &self,
        board: &BoardPlan,
        task: &Task,
        slot: Slot,
        model_override: Option<uwuwu_domain::SpawnModel>,
    ) -> UsecaseResult<String> {
        let sessions = self.sessions.project(&board.project);
        let title = session_title(task, slot);
        let boot_model = self.models.for_default();
        let bootstrap = self
            .create_bootstrap(&sessions, board, &title, &boot_model)
            .await?;
        // любой сбой после создания bootstrap гасит его (нет утечки сессий)
        let complexity = task.complexity();
        let chosen = model_override
            .clone()
            .unwrap_or_else(|| self.models.for_stage(slot, complexity));
        let create_fallback = if model_override.is_none() {
            self.models.fallback_for_stage(slot, complexity)
        } else {
            None
        };
        let result = self
            .spawn_stage_inner(
                &sessions,
                &bootstrap,
                board,
                task,
                slot,
                StageModel {
                    work: &chosen,
                    create_fallback: create_fallback.as_ref(),
                },
            )
            .await;
        // Prompt-уровень 429 (#2738): создание сессии прошло, ход
        // доставки отклонён по лимиту — один ретрай всей цепочки на
        // фолбэк-модели алиаса (bootstrap и task-env идемпотентны).
        let result = match result {
            Err(e) if e.is_rate_limited() && model_override.is_none() => {
                match self.models.fallback_for_stage(slot, complexity) {
                    Some(fb) if fb != chosen => {
                        tracing::warn!(
                            event = "spawn.fallback_rate_limit",
                            number = task.number(),
                            slot = naming::slot_key(slot),
                            main = %format!("{}/{}", chosen.model.provider(), chosen.model.id()),
                            fallback = %format!("{}/{}", fb.model.provider(), fb.model.id()),
                            error = %e,
                            at = "prompt",
                            "429 основной модели на доставке промпта — спавн повторён на фолбэке алиаса"
                        );
                        self.spawn_stage_inner(
                            &sessions,
                            &bootstrap,
                            board,
                            task,
                            slot,
                            StageModel {
                                work: &fb,
                                create_fallback: None,
                            },
                        )
                        .await
                    }
                    _ => Err(e),
                }
            }
            other => other,
        };
        // Свежесозданная bootstrap-сессия не найдена исполнителем (#3400:
        // «shell ses_…: HTTP 404» на redmi, каталог env не создан): create и
        // команда дошли до разных opencode за одним туннелем (второй
        // клиент релея или второй serve на устройстве). Один повтор всей
        // цепочки с новой bootstrap-сессией; держится — отказ с диагнозом.
        let result = match result {
            Err(e) if matches!(&e, UsecaseError::SessionNotFound(t) if t.starts_with(BOOTSTRAP_LOST)) => {
                tracing::warn!(
                    event = "spawn.bootstrap_session_lost",
                    number = task.number(),
                    slot = naming::slot_key(slot),
                    session = %bootstrap,
                    error = %e,
                    "Bootstrap-сессия не найдена исполнителем сразу после создания — один повтор"
                );
                match self
                    .create_bootstrap(&sessions, board, &title, &boot_model)
                    .await
                {
                    Ok(second) => {
                        let retry = self
                            .spawn_stage_inner(
                                &sessions,
                                &second,
                                board,
                                task,
                                slot,
                                StageModel {
                                    work: &chosen,
                                    create_fallback: create_fallback.as_ref(),
                                },
                            )
                            .await;
                        let _ = sessions.delete_session(&second).await;
                        retry
                    }
                    Err(_) => Err(e),
                }
            }
            other => other,
        };
        let result = result.map_err(|e| match e {
            UsecaseError::SessionNotFound(text) if text.starts_with(BOOTSTRAP_LOST) => {
                UsecaseError::SessionNotFound(format!(
                "{text}; the bootstrap session was created seconds ago and the executor \
                 does not know it — create and command reached different opencode \
                 instances behind one tunnel (a duplicate relay client or a second \
                 serve process on the device?), check the device (#3400)"
            ))
            }
            other => other,
        });
        let _ = sessions.delete_session(&bootstrap).await;
        result
    }

    /// Bootstrap-сессия спавна стадии: мастер-чекаут, модель дефолта.
    async fn create_bootstrap(
        &self,
        sessions: &Gateway,
        board: &BoardPlan,
        title: &str,
        model: &uwuwu_domain::SpawnModel,
    ) -> UsecaseResult<String> {
        sessions
            .create_session(&SessionSpec {
                directory: board.checkout.clone(),
                title: format!("bootstrap {title}"),
                custom_agent: None,
                agent: AgentSlot::Default,
                model: model.model.clone(),
                variant: model.variant.clone(),
                bootstrap: true,
            })
            .await
    }

    async fn spawn_stage_inner(
        &self,
        sessions: &Gateway,
        bootstrap: &str,
        board: &BoardPlan,
        task: &Task,
        slot: Slot,
        stage: StageModel<'_>,
    ) -> UsecaseResult<String> {
        let env_repo = board.env_repo_dir(task.number());
        let env_repo = env_repo.as_str();
        sessions
            .run_command(
                bootstrap,
                "task-env",
                &task.number().to_string(),
                crate::runtime_values::task_env_command_budget_ms(),
            )
            .await
            .map_err(|e| match e {
                UsecaseError::SessionNotFound(text) => {
                    UsecaseError::SessionNotFound(format!("{BOOTSTRAP_LOST}{text}"))
                }
                other => other,
            })?;
        // Фабрика пишет Branch-ячейку: env готов, ветка work/task-N
        // существует (ADR-041 «ячейки доски пишет фабрика»); без неё PR
        // финализации невидим на карточке (инцидент #1152). Сбой записи =
        // сбой спавна: bootstrap гасится, ретрай следующим тиком (без
        // LLM-бюджета — bootstrap мимо кассы, рабочая сессия не создана).
        let branch = uwuwu_domain::BranchName::parse(&format!("work/task-{}", task.number()))
            .ok_or_else(|| {
                UsecaseError::Board(format!(
                    "branch work/task-{} fails BranchName::parse",
                    task.number()
                ))
            })?;
        self.board
            .set_branch(&board.board, task.number(), &branch)
            .await?;
        // #1300: с пином агента дев-семья берёт модель из developer-ключа
        // карты (раньше шла по default-ключу); переход пинен тестом
        // dev_spawn_pins_the_developer_agent, ключи канонически одинаковы
        let complexity = task.complexity();
        let work_model = stage.work;
        let model_label = format!("{}/{}", work_model.model.provider(), work_model.model.id());
        let work = crate::spawn_models::create_session_with_fallback(
            sessions,
            &SessionSpec {
                directory: env_repo.to_string(),
                title: session_title(task, slot),
                custom_agent: None,
                agent: AgentSlot::of(Agent::of_slot(slot)),
                model: work_model.model.clone(),
                variant: work_model.variant.clone(),
                bootstrap: false,
            },
            stage.create_fallback,
        )
        .await?;
        let prompt = spawn_prompt(board, task, slot, &work);
        if let Err(e) = sessions.prompt(&work, &prompt).await {
            // Сирота (#1163): сессия создана без промпта — работать ей не
            // дано, гасим (симметрично bootstrap-зачистке вызывающего).
            let _ = sessions.delete_session(&work).await;
            return Err(e);
        }
        // Свежая сессия получила собственный промпт — pending раунд-промпт
        // мастер-сессии погашен (#1626: мёртвая ячейка снимается переходом,
        // пересоздание несёт промпт само; маркер без этого гашения дал бы
        // двойную доставку в новую сессию).
        self.state
            .clear_round_reentry_pending(&board.board, task.number());
        // Граница дева (#1993): респавн унёс свежий промпт — запись от
        // прошлой сессии не должна компактить только что созданную.
        self.state
            .set_dev_boundary(&board.board, task.number(), None);
        // Возврат из паузы (#2271 срез D): респавн со spawn-промптом
        // снимает и запись dev_resume — двойной доставки нет.
        self.state.set_dev_resume(&board.board, task.number(), None);
        let alias = self.models.alias_for_stage(slot, complexity).as_str();
        tracing::info!(event = "spawn.done", number = task.number(), slot = ?slot,
            session = %work, env = %env_repo,
            complexity = crate::naming::complexity_name(complexity),
            shift = complexity.tier_delta(),
            alias = alias,
            model = %model_label,
            "Spawn done");
        Ok(work)
    }

    /// Раунд-промпт мастер-сессии ревьювера (#1626 срез 2): re-entry в
    /// ревью-стадию при живой сессии доставляется в неё же — нативный
    /// компакт (детерминированный триггер: каждый re-entry, владелец
    /// 25.11: «автокомпактом этой сессии перед тем как делать к ней новый
    /// цикл») и спавн-промпт стадии. Гейты те же, что у будильника: пик
    /// проверен вызывающим, CUP — здесь; ход сессии в полёте — доставка
    /// на тике после ответа (маркер persists). Some — раунд-промпт
    /// решён (Woke/Deferred), None — pending нет, дальше по будильнику.
    async fn deliver_round_prompt(
        &self,
        board: &BoardPlan,
        task: &Task,
        slot: Slot,
        session: &str,
        cup: CupGate,
    ) -> UsecaseResult<Option<WakeAct>> {
        if !slot.is_review()
            || !self
                .state
                .round_reentry_pending(&board.board, task.number())
        {
            return Ok(None);
        }
        if cup.full() {
            tracing::info!(
                event = "wakeup.round_prompt_held_cup",
                number = task.number(),
                active = cup.active_now,
                cap = cup.policy.cup,
                tier = "continuation",
                "Раунд-промпт отложен: CUP cap"
            );
            return Ok(Some(WakeAct::Deferred));
        }
        if !self.session_idle(board, session).await {
            return Ok(Some(WakeAct::None));
        }
        let sessions = self.sessions.project(&board.project);
        sessions.compact_session(session).await?;
        // Пин агента слота перед ходом (#1300) — как на будильнике
        if let Some(agent) = Agent::of_slot(slot) {
            sessions.switch_agent(session, agent).await?;
        }
        sessions
            .prompt(session, &spawn_prompt(board, task, slot, session))
            .await?;
        self.state
            .clear_round_reentry_pending(&board.board, task.number());
        tracing::info!(
            event = "wakeup.round_prompt_delivered",
            number = task.number(),
            slot = naming::slot_key(slot),
            session = %session,
            "Раунд-промпт доставлен в мастер-сессию (компакт admitted перед новым циклом)"
        );
        Ok(Some(WakeAct::Woke))
    }

    /// Re-entry wake тестера (#1607): повторный вход в Testing при живой
    /// мастер-сессии и пустом чужом хвосте — будить нечем, вход доставляет
    /// детерминированный дельта-промпт. Без компакта: контекст прошлых
    /// раундов — ценность мастер-сессии, линию держит нативный порог
    /// (срез 3). Гейты — как у будильника: CUP держит (маркер persists),
    /// ход в полёте — доставка на тике после ответа. Err — маркер открыт,
    /// ретрай следующим тиком. Комменты свежее активности сессии (#2003)
    /// едут в промпт, когда seen сдвинулся мимо вердикта само-эхом автора.
    pub(crate) async fn deliver_tester_reentry(
        &self,
        board: &BoardPlan,
        task: &Task,
        session: &str,
        global_active: usize,
        policy: SpawnPolicy,
    ) -> UsecaseResult<WakeAct> {
        if global_active >= policy.cup {
            tracing::info!(
                event = "wakeup.tester_reentry_held_cup",
                number = task.number(),
                active = global_active,
                cap = policy.cup,
                tier = "continuation",
                "Re-entry wake тестера отложен: CUP cap"
            );
            return Ok(WakeAct::Deferred);
        }
        if !self.session_idle(board, session).await {
            return Ok(WakeAct::None);
        }
        let sessions = self.sessions.project(&board.project);
        let comments = self.board.latest_comments(task.number()).await?;
        let activity = sessions.last_activity_ms(session).await?;
        // Без пробы активности нет границы свежести: fail-closed, чтобы не
        // совать в промпт весь журнал (деградация пробы — не повод засорять его).
        let fresh = fresh_round_comments(&comments, activity, &|id| {
            self.state
                .addressed_comment(&board.board, task.number(), id)
        })
        .into_iter()
        // Каналы (#2399): тестеру видны тестовая пара + пользовательский +
        // системный; плюс вердикт ревьюера (Dev) — межпарная доставка #2695.
        .filter(|c| wakeup_delivers_to(c.channel, Slot::Test))
        .collect::<Vec<_>>();
        let mut prompt = tester_reentry_prompt(task.number());
        if !fresh.is_empty() {
            let body = fresh
                .iter()
                .map(|c| wakeup_comment_text(c, Slot::Test))
                .collect::<Vec<_>>()
                .join("\n\n---\n\n");
            prompt.push_str(&format!(
                "\n\nComments published after this session's last activity (read them before the delta):\n\n{}",
                body
            ));
        }
        // Пин агента слота перед ходом (#1300) — как на будильнике.
        // Отказ — Err без гашения маркера: доставка повторится тиком.
        if let Some(agent) = Agent::of_slot(Slot::Test) {
            sessions.switch_agent(session, agent).await?;
        }
        sessions.prompt(session, &prompt).await?;
        self.state
            .clear_round_reentry_pending(&board.board, task.number());
        tracing::info!(
            event = "wakeup.tester_reentry_delivered",
            number = task.number(),
            session = %session,
            fresh = fresh.len(),
            "Re-entry wake тестера доставлен в мастер-сессию"
        );
        Ok(WakeAct::Woke)
    }

    /// Wakeup: мёртвая сессия — респавн (dead-детект ПЕРВЫМ: даже без свежих
    /// комментов — строка не висит, DS «dead-детект решает: будить или
    /// респавнить»); живая — будим по свежим комментам (новее активности).
    /// Политика запуска едина для всех путей (UC-05, #1200/#1231): пик-окно
    /// откладывает не-high и будильник, и респавн; CUP-кап держит и будильник,
    /// и респавн — оба запускают ход (LLM-слот): будильник доставляет промпт
    /// в idle-сессию, респавн создаёт новую сессию.
    pub(crate) async fn wakeup_if_fresh(
        &self,
        board: &BoardPlan,
        policy: SpawnPolicy,
        task: &Task,
        global_active: usize,
        ctx: &RowContext<'_>,
        out: &mut TickOutcome,
    ) -> UsecaseResult<WakeAct> {
        let now = self.clock.utc_minute();
        let Some(slot) = task.stage_slot() else {
            return Ok(WakeAct::None);
        };
        let Some(session) = task.session_of(slot) else {
            return Ok(WakeAct::None);
        };
        // dead-детект до чтения комментов: дедуп/пустой журнал не должны
        // прятать мёртвую сессию стадии (находка мок-стенда).
        // Unknown (гейт недоступен — рестарт serve, сеть) ≠ мёртвая:
        // спешный respawn плодил бы дубли на каждом окне недоступности
        // (15.11: рестарт opencode serve) — пропускаем тик, повторим.
        match self
            .sessions
            .project(&board.project)
            .liveness(session)
            .await
        {
            Liveness::Alive => {
                // будильник: пик держит не-high только у целевого провайдера
                // (#1680); живой агент другого провайдера будится в окне.
                let complexity = task.complexity();
                let slot_model = self.models.for_stage(slot, complexity);
                let slot_policy = crate::spawn_models::peak_policy_for_model(
                    policy,
                    &slot_model,
                    self.models.peak_provider(),
                );
                // Пик-фолбэк живой сессии (#2741): в окне у слота с
                // фолбэком вне пикового провайдера wakeup не ждёт конца
                // окна — сессия актуализируется на фолбэк-модель ниже и
                // промпт уходит на ней; после окна актуализация вернёт
                // основную. Bypass (High + не-ревью) отменяет только
                // defer — цель актуализации остаётся пик-фолбэком
                // (#3296: раньше bypass обнулял peak_fb, и живая сессия
                // уезжала на основную пик-модель поверх ручного фолбэка);
                // без фолбэка у алиаса — прежний defer для не-High.
                let in_peak = slot_policy.peak.holds(now);
                let bypass = task.priority() == Priority::High
                    && crate::spawn_models::peak_high_bypass(slot);
                let peak_fb = if in_peak {
                    self.models.peak_fallback_for_stage(slot, complexity, true)
                } else {
                    None
                };
                if in_peak && !bypass && peak_fb.is_none() {
                    tracing::info!(
                        event = "wakeup.deferred_peak",
                        number = task.number(),
                        complexity = crate::naming::complexity_name(complexity),
                        shift = complexity.tier_delta(),
                        alias = self.models.alias_for_stage(slot, complexity).as_str(),
                        model = %format!("{}/{}", slot_model.model.provider(), slot_model.model.id()),
                        "Wakeup deferred: peak window"
                    );
                    return Ok(WakeAct::Deferred);
                }
                let fallback_model = peak_fb
                    .clone()
                    .or_else(|| self.models.fallback_for_stage(slot, complexity));
                // #2786: терминальный 429 хода в журнале сессии (промпт
                // отдаёт 200 сразу, отказ модели приходит асинхронно) —
                // фолбэк алиаса и continuation в ту же сессию.
                if let Some(act) = self
                    .recover_rate_limited_turn(
                        board,
                        policy,
                        task,
                        slot,
                        session,
                        global_active,
                        fallback_model.as_ref(),
                    )
                    .await?
                {
                    return Ok(act);
                }
                let journal_fb = self.journal_fallback_active(
                    &board.board,
                    task.number(),
                    slot,
                    self.clock.now_ms(),
                );
                // #1923: карта моделей сменилась (#1919) — живая сессия
                // держит stale-модель с рождения. Актуализируем её по
                // текущей карте ДО любого хода: раунд-промпта, re-entry
                // тестера и wakeup по свежим комментам. Идемпотентность —
                // в адаптере: совпадающая модель не шлёт POST. Отказ —
                // Err без seen-маркера, доставка повторится тиком (#1288).
                // #2739: подряд идущие 429-отказы доставки (>= порога)
                // переводят цель актуализации на фолбэк алиаса —
                // живая сессия не ступорится на мёртвой основной модели;
                // успешная доставка сбрасывает streak и сессия вернётся
                // на основную следующим актуализированным ходом.
                let streak = self.rate_limit_streak(&board.board, task.number(), slot);
                let target_model = if let Some(fb) = &peak_fb {
                    fb.clone()
                } else if journal_fb {
                    fallback_model.clone().unwrap_or_else(|| slot_model.clone())
                } else if streak >= crate::pipeline::tick::RATE_LIMIT_FALLBACK_THRESHOLD {
                    match self.models.fallback_for_stage(slot, complexity) {
                        Some(fb) => {
                            tracing::info!(
                                event = "wakeup.rate_limit_fallback",
                                number = task.number(),
                                slot = naming::slot_key(slot),
                                streak,
                                main = %format!("{}/{}", slot_model.model.provider(), slot_model.model.id()),
                                fallback = %format!("{}/{}", fb.model.provider(), fb.model.id()),
                                "Повторные 429 доставки: сессия актуализируется на фолбэк-модель алиаса"
                            );
                            fb
                        }
                        None => slot_model.clone(),
                    }
                } else {
                    slot_model.clone()
                };
                // Занятой (mid tool-loop) сессии модель не перебиваем (#3024):
                // свитч действует со следующего шага и ломает идущий ход —
                // прецедент прод-инцидента 23.12: актуализация на основную
                // вернула сессию с ручного фолбэка обратно в usage-лимит.
                // Промпт дальше идёт на текущей модели сессии; актуализация
                // повторится следующим тиком на idle-границе.
                let mid_tool_loop = matches!(
                    self.sessions
                        .project(&board.project)
                        .last_assistant_reply(session)
                        .await,
                    Ok(Some(reply)) if reply.finish.as_deref() == Some("tool-calls")
                );
                let model_changed = if mid_tool_loop {
                    tracing::debug!(
                        event = "wakeup.model_actualize_skipped_busy",
                        number = task.number(),
                        slot = naming::slot_key(slot),
                        "Сессия в tool-loop: актуализация модели пропущена до idle-границы (#3024)"
                    );
                    false
                } else {
                    self.actualize_session_model(
                        board,
                        task.number(),
                        session,
                        &target_model,
                        task.direct(),
                    )
                    .await?
                };
                if model_changed && peak_fb.is_some() {
                    tracing::info!(
                        event = "wakeup.peak_fallback",
                        number = task.number(),
                        slot = naming::slot_key(slot),
                        main = %format!("{}/{}", slot_model.model.provider(), slot_model.model.id()),
                        fallback = %format!("{}/{}", target_model.model.provider(), target_model.model.id()),
                        "Пик-окно: живая сессия переведена на фолбэк-модель алиаса"
                    );
                }
                // Граница дева (#1993): компакт и вердикт идут в ту же
                // сессию до разбора комментов — после компакции вердикт
                // перестаёт быть свежим по ADR-050.
                if slot == Slot::Dev {
                    if let Some(act) = self
                        .deliver_dev_boundary(
                            board,
                            task,
                            session,
                            CupGate {
                                policy,
                                active_now: global_active,
                            },
                        )
                        .await?
                    {
                        return Ok(act);
                    }
                    // Возврат из паузы (#2271 срез D): тот же прецедент,
                    // без компакции — после границы плана, до комментов.
                    if let Some(act) = self
                        .deliver_dev_resume(
                            board,
                            task,
                            session,
                            CupGate {
                                policy,
                                active_now: global_active,
                            },
                        )
                        .await?
                    {
                        return Ok(act);
                    }
                }
                // Раунд-промпт мастер-сессии (#1626 срез 2) — та же политика
                // запуска, что у будильника
                if let Some(act) = self
                    .deliver_round_prompt(
                        board,
                        task,
                        slot,
                        session,
                        CupGate {
                            policy,
                            active_now: global_active,
                        },
                    )
                    .await?
                {
                    return Ok(act);
                }
            }
            Liveness::Unknown => {
                tracing::warn!(event = "wakeup.liveness_unknown", number = task.number(),
                    session = %session,
                    "Liveness unknown (гейт недоступен?) — без respawn, повтор на тике");
                return Ok(WakeAct::None);
            }
            Liveness::Dead => {
                // #1616 (срез 4): контракт #1357 безусловен — direct-строке
                // фабрика никого не спавнит, включая респавн по мёртвой
                // сессии; строка тихо ждёт владельца (оживление/чистка
                // ячейки — его ходы), исход None — без эскалаций
                if task.direct() {
                    tracing::debug!(
                        event = "respawn.held_direct",
                        number = task.number(),
                        slot = naming::slot_key(slot),
                        "Респавн direct-строки запрещён контрактом #1357 — строка ждёт владельца"
                    );
                    return Ok(WakeAct::None);
                }
                // Second source (#1072→#1163): сессия в списке исполнителя —
                // проба солгала (serve-шторм 13.11 давал 404 живым ходам);
                // респавн отменяется, вердикт уйдёт wakeup-путём на тике,
                // когда проба вернётся к правде. Штормы false-dead закрыты
                // этим чеком — кулдаун-чек на респавн не вешается: он
                // замедлял бы attention-механику (луп-гвард) в 5 раз
                // (эскалация петли час вместо ~15 мин).
                if sighting_known(ctx.sightings.unwrap_or(&[]), session) {
                    tracing::warn!(event = "wakeup.second_source_alive", number = task.number(),
                        session = %session,
                        "Проба Dead при живой сессии в списке исполнителя — респавн отменён");
                    return Ok(WakeAct::None);
                }
                // Env-гард на респавне (ревью Common-2 + зрение #1263):
                // сеанс ячейки мёртв по-настоящему, но в env строки может
                // жить сирота из crash-окна — респавн поверх живого хода =
                // тот же класс дубля, что и на plain-пути. Слепой скан —
                // респавн без зрения невозможен, hold до восстановления.
                match self.spawn_hold(ctx, board, task, slot, self.clock.now_ms()) {
                    Some(SpawnHold::BlindScan) => {
                        tracing::info!(
                            event = "respawn.held_blind_scan",
                            number = task.number(),
                            slot = naming::slot_key(slot),
                            "Респавн держится: список исполнителя недоступен — спавн без зрения невозможен (#1263)"
                        );
                        return Ok(WakeAct::GuardedBlind);
                    }
                    Some(SpawnHold::Live) => {
                        tracing::warn!(
                            event = "respawn.held_live_session",
                            number = task.number(),
                            slot = naming::slot_key(slot),
                            "Респавн держится: живая сессия в env строки (second source #1163)"
                        );
                        return Ok(WakeAct::Guarded);
                    }
                    None => {}
                }
                // респавн = фактический спавн — полный гейт (пик + CUP).
                // Пик фильтруется по сдвинутой модели слота (#1689/#1680).
                let spawn = Action::Spawn { slot };
                let complexity = task.complexity();
                let slot_model = self.models.for_stage(slot, complexity);
                // Пик-фолбэк (#2738): гейт и спавн идут по эффективной
                // модели — в пик респавн не ждёт окна, а уходит на фолбэк.
                let effective_model =
                    self.models
                        .peak_model_for_stage(slot, complexity, policy.peak.holds(now));
                let respawn_override =
                    (effective_model != slot_model).then_some(effective_model.clone());
                let slot_policy = crate::spawn_models::peak_policy_for_model(
                    policy,
                    &effective_model,
                    self.models.peak_provider(),
                );
                if gate_with_high_bypass(
                    task,
                    &spawn,
                    slot_policy,
                    global_active,
                    now,
                    crate::spawn_models::peak_high_bypass(slot),
                ) != Gate::Allowed
                {
                    tracing::info!(
                        event = "respawn.held_by_policy",
                        number = task.number(),
                        complexity = crate::naming::complexity_name(complexity),
                        shift = complexity.tier_delta(),
                        alias = self.models.alias_for_stage(slot, complexity).as_str(),
                        model = %format!("{}/{}", slot_model.model.provider(), slot_model.model.id()),
                        "Respawn held: пик-окно/CUP"
                    );
                    return Ok(WakeAct::Deferred);
                }
                match self
                    .respawn_dead_stage(board, task, slot, session, respawn_override)
                    .await
                {
                    Ok(true) => return Ok(WakeAct::Respawned),
                    // луп-гвард эскалировал (Needs attention, без спавна) —
                    // счётчик запусков не трогаем, сталл-пасс мягко откажется
                    Ok(false) => return Ok(WakeAct::None),
                    // анти-ре-энтри (#1288): отказ респавна — включая
                    // SessionNotFound сирота-пути (404 промпта свежей
                    // сессии) — не возвращается в маршрутизацию потери;
                    // лог и ретрай следующим тиком
                    Err(e) => {
                        self.log_action_failed(out, task, e);
                        return Ok(WakeAct::None);
                    }
                }
            }
        }
        let comments = self.board.latest_comments(task.number()).await?;
        // Единое правило хвоста (#1993): курсор принадлежит паре слот+сессия.
        let seen = self
            .state
            .last_comment_id_for(&board.board, task.number(), slot, session);
        // Рождение читателя (#2281/#2320): метка спавна слота читается
        // до хвоста — без курсора первый wakeup несёт всё новее рождения.
        let spawned_at = self.state.last_spawn_ms(&board.board, task.number(), slot);
        let tail = tail_after_seen(comments, seen.as_deref(), spawned_at);
        let Some(last) = tail.last().cloned() else {
            // Журнал пуст при открытом маркере тестера (#1607): будить
            // нечем — вход доставляет re-entry wake; иначе тихий пропуск.
            if slot == Slot::Test
                && self
                    .state
                    .round_reentry_pending(&board.board, task.number())
            {
                return self
                    .deliver_tester_reentry(board, task, session, global_active, policy)
                    .await;
            }
            return Ok(WakeAct::None);
        };
        {
            let sessions = self.sessions.project(&board.project);
            let activity = sessions.last_activity_ms(session).await?;
            // Рождение читателя: метка спавна слота прочитана выше
            // (нужна и хвосту без курсора, и срезу рождения здесь).
            // Реестр-коммент, изданный до рождения сессии, никогда не был
            // для неё «новым» — спавн-промпт несёт контекст (#1204).
            let fresh = last.created_ms > activity.unwrap_or(0);
            // Ход завершён (последнее сообщение сессии — финальный ответ
            // агента): коммиты хвоста созданы во время хода — активность
            // всегда новее, fresh=false навсегда; доставляем сразу после
            // ответа агента (High-1 #1206: недостижимая «активность
            // застынет ниже коммента» заменена честным idle-критерием)
            let idle = !fresh && self.session_idle(board, session).await;
            if fresh || idle {
                let foreign =
                    self.slice_self_echo(task.number(), &tail, activity, spawned_at, slot, session);
                // Адресованные комменты (#2007: вопрос/ответ роли) держателя
                // не будят — он не адресат. Читаются карточкой; курсор за
                // них уходит, иначе они всплывут следующим тиком.
                let foreign: Vec<&CommentRef> = foreign
                    .into_iter()
                    .filter(|c| {
                        !self
                            .state
                            .addressed_comment(&board.board, task.number(), &c.id)
                    })
                    // Каналы (#2399): в промпт слота едут видимые ему каналы
                    // (своя пара + пользовательский + системный) плюс
                    // межпарное исключение доставки (#2687/#2695);
                    // курсор и решение о пробуждении — по полному хвосту.
                    .filter(|c| wakeup_delivers_to(c.channel, slot))
                    .collect();
                if foreign.is_empty() {
                    let all_addressed = tail.iter().all(|c| {
                        self.state
                            .addressed_comment(&board.board, task.number(), &c.id)
                    });
                    if all_addressed {
                        self.state.set_last_comment_id_for(
                            &board.board,
                            task.number(),
                            slot,
                            session,
                            &last.id,
                        );
                    }
                    // Хвост целиком свой (#1204): эхо-будки нет. Поглощение
                    // (тихий сдвиг бейзлайна) допустимо, только когда читатель
                    // родился после хвоста — такой хвост не достанется этому
                    // слоту ни в одном будущем раунде. Читатель старше хвоста
                    // (автор: вердикт опубликован в его же ход) — коммент
                    // адресован СЛЕДУЮЩЕМУ держателю: seen не двигается,
                    // иначе тик в окне «вердикт опубликован → статус
                    // переведён» съедает доставку держателю (#1533).
                    if spawned_at.is_some_and(|ms| ms > last.created_ms) {
                        self.state.set_last_comment_id_for(
                            &board.board,
                            task.number(),
                            slot,
                            session,
                            &last.id,
                        );
                    }
                    // Re-entry тестера без чужих комментов (#1607): хвост
                    // целиком свой — будить нечем, вход доставляет re-entry
                    // wake. Маркер гасится только доставкой (Woke);
                    // Deferred/Err и занятая сессия — маркер открыт, ретрай.
                    if slot == Slot::Test
                        && self
                            .state
                            .round_reentry_pending(&board.board, task.number())
                    {
                        return self
                            .deliver_tester_reentry(board, task, session, global_active, policy)
                            .await;
                    }
                    return Ok(WakeAct::None);
                }
                // CUP-гвард (#1231): доставка промпта — новый ход, тот же
                // LLM-слот, что и спавн. «Будильник будит уже учтённую
                // строку» было неверно: idle-сессия в подсчёт капа не
                // входит. При полном капе — отложить, seen не писать:
                // доставка повторится на свободном тике, комменты не
                // теряются (см. WakeAct::Deferred).
                if global_active >= policy.cup {
                    tracing::info!(
                        event = "wakeup.held_cup",
                        number = task.number(),
                        active = global_active,
                        cap = policy.cup,
                        // будильник достижим только при сессии на слоте
                        // стадии — тир продолжений всегда
                        tier = "continuation",
                        "Wakeup held: CUP cap"
                    );
                    return Ok(WakeAct::Deferred);
                }
                let body = foreign
                    .iter()
                    .map(|c| wakeup_comment_text(c, slot))
                    .collect::<Vec<_>>()
                    .join("\n\n---\n\n");
                // Пин агента слота перед ходом (#1300): именованным слотам —
                // no-op (сессия уже носит агента), легаси-дев-сессии —
                // фикс класса «wake перебросил кости» резолва исполнителя.
                // Отказ — Err без seen: доставка повторится следующим тиком.
                if let Some(agent) = Agent::of_slot(slot) {
                    sessions.switch_agent(session, agent).await?;
                }
                sessions
                    .prompt(
                        session,
                        &format!(
                            "Wakeup: new comments on task #{}:\n\n{}",
                            task.number(),
                            body
                        ),
                    )
                    .await?;
                let (delivered_ids, delivered_actors) = comment_stamps(&foreign);
                tracing::info!(
                    event = "wakeup.delivered",
                    number = task.number(),
                    tail = tail.len(),
                    idle,
                    comment_ids = %delivered_ids,
                    actors = %delivered_actors,
                    "Wakeup delivered"
                );
                self.state.set_last_comment_id_for(
                    &board.board,
                    task.number(),
                    slot,
                    session,
                    &last.id,
                );
                // Вход с чужим хвостом — доставкой владеет wakeup (#1607):
                // re-entry wake тестера на этот раунд больше не нужен.
                if slot == Slot::Test {
                    self.state
                        .clear_round_reentry_pending(&board.board, task.number());
                }
                return Ok(WakeAct::Woke);
            }
            // Агент ещё работает (последнее сообщение — промпт/tool-call):
            // seen НЕ пишем, доставка повторится на тике после ответа
            Ok(WakeAct::None)
        }
    }

    /// Срез хвоста для держащей сессии (#1204, #1533, #2016, #2682):
    /// коммент, изданный до рождения сессии, покрыт спавн-промптом и не
    /// приходит wakeup'ом — независимо от реестра серверных постов.
    /// Реестровый пост не свежее активности сессии — своё эхо, ход после
    /// поста двигает активность (инвариант ADR-050). Тождество роли
    /// автора держателю (#2682): штамп равен actor_kind слота (дев-семья
    /// Design/Dev срезает оба штампа пары) — свой пост в любом окне,
    /// включая fresh-окно тика ADR-122; доступность активности не нужна,
    /// тождество роли достоверно. Чужие вердикты и свежие юзерские
    /// комменты будят. Реестровый член (#2789) сверяется с
    /// идентичностью читателя: метка чужой сессии/внешнего
    /// исполнителя хвост не срезает — только своё эхо (ADR-050).
    fn slice_self_echo<'a>(
        &self,
        number: u64,
        tail: &'a [CommentRef],
        activity: Option<u64>,
        spawned_at: Option<u64>,
        slot: Slot,
        reader_session: &str,
    ) -> Vec<&'a CommentRef> {
        let own_kinds: &[&str] = match slot {
            Slot::Design | Slot::Dev => &["design", "developer"],
            s => &[s.actor_kind()],
        };
        let mut foreign: Vec<&CommentRef> = Vec::with_capacity(tail.len());
        let mut sliced: Vec<&CommentRef> = Vec::new();
        for c in tail {
            // Рождение читателя (#2016, Low-4): коммент, изданный до
            // спавна сессии, покрыт спавн-промптом (task_get в нём) —
            // не приходит wakeup'ом, даже если это не реестровый пост.
            let born_before = spawned_at.is_some_and(|at| c.created_ms <= at);
            // Своя роль (#2682): автор — та же роль (семья у дев-пары).
            let own_role = own_kinds.contains(&c.actor_kind.as_str());
            // Own-эхо по реестру: пост, изданный в ходе этой сессии.
            // #2789: метка посессионна — сверка с идентичностью
            // читателя (его сессией): чужой релей и пост внешнего
            // исполнителя хвост держателя не срезают.
            let own_registry = self.state.own_comment(&c.id, Some(reader_session))
                && activity.is_some_and(|at| c.created_ms <= at);
            if born_before || own_role || own_registry {
                sliced.push(c);
            } else {
                foreign.push(c);
            }
        }
        if !sliced.is_empty() {
            let (sliced_ids, sliced_actors) = comment_stamps(&sliced);
            tracing::info!(
                event = "wakeup.self_echo_sliced",
                number,
                own = sliced.len(),
                foreign = foreign.len(),
                comment_ids = %sliced_ids,
                actors = %sliced_actors,
                "Self-echo sliced: own comments do not wake the holder"
            );
        }
        foreign
    }

    /// Ход сессии завершён: последнее сообщение — финальный ассистентский
    /// ответ (после него нет ни промптов, ни tool-call'ов). Err трактуем
    /// консервативно («не завершён») — пинги и доставки не спешат.
    /// Гейтвей — исполнителя проекта (#1203).
    pub(crate) async fn session_idle(&self, board: &BoardPlan, session: &str) -> bool {
        // Один критерий «ход завершён» на будильник и вопросы (#2007, Low-2).
        super::questions::idle_on(self.sessions.project(&board.project).as_ref(), session).await
    }

    /// Текущий streak подряд идущих 429-отказов доставки (#2739).
    fn rate_limit_streak(&self, board: &str, number: u64, slot: Slot) -> u32 {
        self.rate_limit_streaks
            .lock()
            .expect("rate limit streaks")
            .get(&(
                board.to_string(),
                number,
                naming::slot_key(slot).to_string(),
            ))
            .copied()
            .unwrap_or(0)
    }

    /// Исход пути доставки → streak (#2739): rate-limited ошибка
    /// инкрементит, успешная доставка (Woke/Respawned) сбрасывает,
    /// прочие исходы streak не двигают.
    pub(crate) fn record_rate_limit_outcome(
        &self,
        board: &str,
        task: &Task,
        outcome: &UsecaseResult<WakeAct>,
    ) {
        let Some(slot) = task.stage_slot() else {
            return;
        };
        match outcome {
            Err(e) if e.is_rate_limited() => {
                self.note_rate_limit(board, task.number(), slot);
            }
            Ok(WakeAct::Woke | WakeAct::Respawned) => {
                self.clear_rate_limit_streak(board, task.number(), slot);
            }
            _ => {}
        }
    }

    /// Инкремент streak одной строки (#2742: пик-abort continuation).
    pub(crate) fn note_rate_limit(&self, board: &str, number: u64, slot: Slot) {
        let key = (
            board.to_string(),
            number,
            naming::slot_key(slot).to_string(),
        );
        let mut streaks = self.rate_limit_streaks.lock().expect("rate limit streaks");
        *streaks.entry(key).or_insert(0) += 1;
    }

    /// Сброс streak одной строки (#2742).
    pub(crate) fn clear_rate_limit_streak(&self, board: &str, number: u64, slot: Slot) {
        let key = (
            board.to_string(),
            number,
            naming::slot_key(slot).to_string(),
        );
        self.rate_limit_streaks
            .lock()
            .expect("rate limit streaks")
            .remove(&key);
    }

    /// Актуализация модели перед любым промптом в живую сессию (#1923):
    /// wakeup по комментам, раунд-промпт, re-entry тестера, мягкий пинг —
    /// один контракт и один event. Ok(false) означает, что
    /// модель уже совпадала: действие в лог не пишем (ревью Low-1).
    /// Direct-строки (#2878) гейтит вызывающий флагом `direct`: сессию
    /// не трогаем вообще (даже без POST проверки) — промпт уходит в
    /// текущую модель сессии; защитные rescue-свитчи (журнальный
    /// recovery, peak-preempt) живут отдельными путями и не гейтятся.
    pub(crate) async fn actualize_session_model(
        &self,
        board: &BoardPlan,
        number: u64,
        session: &str,
        model: &uwuwu_domain::SpawnModel,
        direct: bool,
    ) -> UsecaseResult<bool> {
        if direct {
            tracing::debug!(
                event = "wakeup.model_actualize_skipped_direct",
                number,
                "Direct-строка: актуализация модели пропущена (#2878)"
            );
            return Ok(false);
        }
        let target = format!("{}/{}", model.model.provider(), model.model.id());
        match self
            .sessions
            .project(&board.project)
            .switch_model(session, model.clone())
            .await
        {
            Ok(changed) => {
                if changed {
                    tracing::info!(
                        event = "wakeup.model_actualized",
                        number,
                        model = %target,
                        variant = model.variant.as_deref().unwrap_or("default"),
                        "Модель живой сессии приведена к текущей карте"
                    );
                } else {
                    tracing::debug!(
                        event = "wakeup.model_unchanged",
                        number,
                        model = %target,
                        "Модель живой сессии уже соответствует карте"
                    );
                }
                Ok(changed)
            }
            Err(e) => {
                tracing::warn!(
                    event = "wakeup.model_switch_failed",
                    number,
                    model = %target,
                    error = %e,
                    "Не удалось актуализировать модель живой сессии — доставка повторится тиком"
                );
                Err(e)
            }
        }
    }

    /// Респавн мёртвой сессии стадии через луп-гвард (attention-механика:
    /// респавн = повтор слота при неизменном статусе; >2 → Needs attention).
    /// Политика запуска (пик/CUP) проверена вызывающим wakeup-путём.
    /// Возвращает true, если спавн состоялся (эскалация — false).
    async fn respawn_dead_stage(
        &self,
        board: &BoardPlan,
        task: &Task,
        slot: Slot,
        session: &str,
        model_override: Option<uwuwu_domain::SpawnModel>,
    ) -> UsecaseResult<bool> {
        tracing::warn!(event = "wakeup.dead_session", number = task.number(),
            session = %session, "Stage session dead: respawn через луп-гвард");
        // Снапшот до регистрации — точка отката hold'а префлайта (#2519):
        // отказ McpPreflight не заряжает гвард (сессия не создавалась).
        let prev_loop = self.state.spawn_loop(&board.board, task.number(), slot);
        let mut guard = prev_loop
            .map(|(status, repeats)| {
                let mut g = SpawnLoop::new(status);
                for _ in 0..repeats {
                    g.register_spawn(status);
                }
                g
            })
            .unwrap_or_else(|| SpawnLoop::new(task.status()));
        if guard.register_spawn(task.status()) == LoopOutcome::Escalate {
            tracing::warn!(
                event = "respawn.loop_escalated",
                number = task.number(),
                slot = naming::slot_key(slot),
                "Dead-respawn loop >2: Needs attention"
            );
            self.board
                .set_status(&board.board, task.number(), Status::NeedsAttention)
                .await?;
            self.board
                .post_comment(
                    task.number(),
                    &format!(
                        "⚠︎ Respawn loop: the `{}` stage session dies and respawns \
                         >2 times without status progress ({:?}). Owner's triage.",
                        naming::slot_key(slot),
                        task.status()
                    ),
                )
                .await?;
            return Ok(false);
        }
        self.state.set_spawn_loop(
            &board.board,
            task.number(),
            slot,
            guard.status(),
            guard.repeats(),
        );
        if let Some(fb) = &model_override {
            let main_model = self.models.for_stage(slot, task.complexity());
            tracing::info!(
                event = "spawn.peak_fallback",
                number = task.number(),
                slot = naming::slot_key(slot),
                main = %format!("{}/{}", main_model.model.provider(), main_model.model.id()),
                fallback = %format!("{}/{}", fb.model.provider(), fb.model.id()),
                "Пик-окно: респавн этапа на фолбэк-модели алиаса вместо ожидания"
            );
        }
        let fresh = match self.spawn_stage(board, task, slot, model_override).await {
            Ok(fresh) => fresh,
            Err(e) if e.is_mcp_preflight() => {
                // Hold префлайта (#2519): спавна не было — откатить гвард
                // к до-регистрационному состоянию и выйти Ok(false) без
                // эскалации (текст про умирающие сессии был бы ложью:
                // отказал гейт авторизации, а не сессии). Следующий тик
                // повторит респавн с незаряженным гвардом.
                let (status, repeats) = prev_loop.unwrap_or((task.status(), 0));
                self.state
                    .set_spawn_loop(&board.board, task.number(), slot, status, repeats);
                tracing::warn!(
                    event = "spawn.held_mcp_preflight",
                    number = task.number(),
                    slot = naming::slot_key(slot),
                    error = %e,
                    "Respawn held: префлайт MCP-авторизации отказал — луп-гвард откачен, ретрай следующим тиком"
                );
                return Ok(false);
            }
            Err(e) => return Err(e),
        };
        // кулдаун едина с plain-путём (#1163): заряд до записи ячейки —
        // отказ set_session не открывает респавн-шторм (ночь 15.11)
        self.state
            .mark_spawn(&board.board, task.number(), slot, self.clock.now_ms());
        if let Err(e) = self
            .board
            .set_session(&board.board, task.number(), slot, &fresh)
            .await
        {
            // сирота (#1163): сеанс без ячейки гасим — будить его некому
            let _ = self
                .sessions
                .project(&board.project)
                .delete_session(&fresh)
                .await;
            return Err(e);
        }
        Ok(true)
    }

    /// Маршрутизация потерянной сессии стадии (#1288): классифицированный
    /// SessionNotFound доставки приходит из обеих Err-веток
    /// observe_stage_session. Руки: сессия в списке исполнителя (десинк) —
    /// счётчик и парковка, респавн запрещён анти-дублем (список — источник
    /// истины гарда спавна, #1163/#1263); сессии нет в списке —
    /// resurrection гвардами Dead-ветки (env-гард → пик/CUP →
    /// respawn_dead_stage с луп-гвардом). Отказы респавна обрабатываются
    /// внутри (анти-ре-энтри: повторного входа в маршрутизацию в том же
    /// тике нет).
    pub(crate) async fn session_lost_pass(
        &self,
        board: &BoardPlan,
        plan: &TickPlan,
        task: &Task,
        global_active: usize,
        ctx: &RowContext<'_>,
        out: &mut TickOutcome,
    ) -> UsecaseResult<LostAct> {
        // обе Err-ветки — stage-пути со слотом и сессией в ячейке;
        // раскладка вне контракта — no-op исход (исход учтён логом Err)
        let Some(slot) = task.stage_slot() else {
            return Ok(LostAct::Counted);
        };
        let Some(session) = task.session_of(slot) else {
            return Ok(LostAct::Counted);
        };
        let Some(sightings) = ctx.sightings else {
            tracing::info!(
                event = "lost.held_blind_scan",
                number = task.number(),
                slot = naming::slot_key(slot),
                "Сессия потеряна, список исполнителя недоступен — держим без зрения (#1263)"
            );
            return Ok(LostAct::GuardedBlind);
        };
        if sighting_known(sightings, session) {
            return self.session_lost_desync(board, task, slot).await;
        }
        // #1616 (срез 4): resurrection-рука — тоже спавн; direct-строке
        // запрещён контрактом #1357 безусловно. Исход Counted: счётчик
        // потерянных доставок ведётся, респавна и эскалаций нет — строка
        // ждёт владельца
        if task.direct() {
            tracing::debug!(
                event = "lost.held_direct",
                number = task.number(),
                slot = naming::slot_key(slot),
                "Респавн потерянной сессии direct-строки запрещён контрактом #1357"
            );
            return Ok(LostAct::Counted);
        }
        // resurrection-рука: исполнитель сам подтвердил отсутствие сессии
        if matches!(
            self.spawn_hold(ctx, board, task, slot, self.clock.now_ms()),
            Some(SpawnHold::Live)
        ) {
            tracing::warn!(
                event = "lost.held_live_session",
                number = task.number(),
                slot = naming::slot_key(slot),
                "Респавн потерянной сессии держится: живая сестра в env строки"
            );
            return Ok(LostAct::Guarded);
        }
        let spawn = Action::Spawn { slot };
        let complexity = task.complexity();
        let slot_model = self.models.for_stage(slot, complexity);
        // Пик-фолбэк (#2738) — как у wakeup-респавна выше.
        let effective_model = self.models.peak_model_for_stage(
            slot,
            complexity,
            plan.policy.peak.holds(self.clock.utc_minute()),
        );
        let respawn_override = (effective_model != slot_model).then_some(effective_model.clone());
        let slot_policy = crate::spawn_models::peak_policy_for_model(
            plan.policy,
            &effective_model,
            self.models.peak_provider(),
        );
        if gate_with_high_bypass(
            task,
            &spawn,
            slot_policy,
            global_active,
            self.clock.utc_minute(),
            crate::spawn_models::peak_high_bypass(slot),
        ) != Gate::Allowed
        {
            tracing::info!(
                event = "lost.held_by_policy",
                number = task.number(),
                complexity = crate::naming::complexity_name(complexity),
                shift = complexity.tier_delta(),
                alias = self.models.alias_for_stage(slot, complexity).as_str(),
                model = %format!("{}/{}", slot_model.model.provider(), slot_model.model.id()),
                "Respawn потерянной сессии held: пик/CUP"
            );
            return Ok(LostAct::Deferred);
        }
        match self
            .respawn_dead_stage(board, task, slot, session, respawn_override)
            .await
        {
            Ok(true) => {
                // resurrection удалась — серия потерянных доставок прервана
                self.state.clear_lost_session(&board.board, task.number());
                Ok(LostAct::Respawned)
            }
            // луп-гвард эскалировал сам (Needs attention) — исход учтён им
            Ok(false) => Ok(LostAct::Counted),
            // анти-ре-энтри: отказ респавна не возвращается в маршрутизацию
            Err(e) => {
                self.log_action_failed(out, task, e);
                Ok(LostAct::Counted)
            }
        }
    }

    /// Десинк-рука: исполнитель числит сессию живой, но доставку
    /// отклоняет (класс serve-рассинхрона/шторма 13.11). Респавн
    /// запрещён анти-дублем; счётчик потерянных доставок
    /// (статус-тегированный) до порога → Needs attention с причиной.
    async fn session_lost_desync(
        &self,
        board: &BoardPlan,
        task: &Task,
        slot: Slot,
    ) -> UsecaseResult<LostAct> {
        let (prev_status, count) = self
            .state
            .lost_session(&board.board, task.number())
            .map(|(st, c)| (Some(st), c))
            .unwrap_or((None, 0));
        let count = if prev_status.as_ref() == Some(&task.status()) {
            count
        } else {
            0
        };
        let next = count + 1;
        self.state
            .mark_lost_session(&board.board, task.number(), task.status());
        if next < crate::runtime_values::session_lost_escalate_after() {
            tracing::warn!(
                event = "lost.desync_counted",
                number = task.number(),
                slot = naming::slot_key(slot),
                count = next,
                "Доставка 404 при живом списке исполнителя — счётчик потери"
            );
            return Ok(LostAct::Counted);
        }
        tracing::warn!(
            event = "lost.escalated",
            number = task.number(),
            slot = naming::slot_key(slot),
            "Сессия потеряна: доставка 404 при живом списке — порог неудач"
        );
        self.board
            .set_status(&board.board, task.number(), Status::NeedsAttention)
            .await?;
        self.board
            .post_comment(
                task.number(),
                &format!(
                    "⚠︎ Session lost: delivery to the `{}` stage session is rejected \
                     by the executor (404) while the session list is alive — the \
                     {} failure threshold is hit. The row is in \
                     Needs attention, owner's triage.",
                    naming::slot_key(slot),
                    crate::runtime_values::session_lost_escalate_after()
                ),
            )
            .await?;
        self.state.clear_lost_session(&board.board, task.number());
        Ok(LostAct::Escalated)
    }

    /// Автомерж (#1232): проба PR → мерж (строка остаётся в Review — Done
    /// всегда за владельцем) / bounce в работу. Ветка без PR — возврат в
    /// работу (PR ещё не создан); docs-only до сюда не доходит (домен
    /// automerge_ready не прощупывает безветочные ячейки — Vcs::Local и
    /// Artifact, #1155 — и PR-ячейки с URL не PR-формы: wiki/issues/blob
    /// с фабричной веткой, #1286 — мержить нечего, строка ждёт владельца).
    /// Возвращает `Merged` — PR смержен этим вызовом (счётчик тика);
    /// семантические bounce инкрементят out.automerge_bounced (#1519).
    /// `ClosedTerminal` (#2613) — закрытый целевой PR: bounce нет, эпизодную
    /// публикацию и пропуск очистки маркера делает вызывающий (delivery.rs).
    pub async fn automerge(
        &self,
        board: &BoardPlan,
        task: &Task,
        out: &mut TickOutcome,
    ) -> UsecaseResult<AutomergeOutcome> {
        use crate::ports::PrState;
        let probe = match self
            .prs
            .probe(
                &board.repo,
                task.pr().map(|u| u.as_str()),
                task.branch().map(|b| b.as_str()),
            )
            .await
        {
            Ok(probe) => probe,
            Err(e) if e.is_pr_transient() => {
                // #2466 (граница владельца, вариант 1): инфраструктурный
                // отказ пробы — состояние PR неизвестно, bounce ложен
                // (инстанс #2391: 401 на смерженном PR зацикленно отбивал
                // строку). Ошибка уходит наверх: эпизодную публикацию
                // одного комментария делает delivery.rs.
                return Err(e);
            }
            Err(e) => {
                // #2422 (слово владельца): definitive-отказ пробы — строку
                // в In Progress, а не вечный Review с одним комментом:
                // разработчик чинит на месте и возвращает строку в ревью сам.
                self.bounce(board, task, &format!("probe refused: {e}"), out)
                    .await?;
                return Ok(AutomergeOutcome::Other);
            }
        };
        if probe.state == PrState::Pending {
            tracing::info!(
                event = "automerge.pending",
                number = task.number(),
                "Automerge: PR pending (mergeable/чекси считаются) — ждём следующего тика"
            );
            return Ok(AutomergeOutcome::Other);
        }
        if let PrState::Deferred {
            reset_epoch,
            retry_after_secs,
        } = probe.state.clone()
        {
            // #2439 NFT-3 (слово владельца 14.12.2026): квотный отказ —
            // ожидание до reset, как Pending; bounce по #2422 остаётся
            // для Permission и прочих Err пробы.
            tracing::info!(
                event = "automerge.deferred",
                number = task.number(),
                reset_epoch = ?reset_epoch,
                retry_after_secs = ?retry_after_secs,
                "Automerge: квота GitHub исчерпана — строка ждёт reset в Review без bounce (#2439)"
            );
            return Ok(AutomergeOutcome::Other);
        }
        match probe.state {
            PrState::Pending | PrState::Deferred { .. } => {
                unreachable!("pending/deferred обработаны выше")
            }
            // Уже влит (вручную или раньше, либо ячейка пуста/протухла, а
            // веточная проба нашла смерженный PR — state=all, ревью Common
            // #1519): no-op — merge-API не зовётся, строка остаётся в Review
            // и ждёт владельца (инцидент #1151/#1162: ложный bounce
            // вручную смерженной строки недопустим). Резолв известен —
            // canonical ячейка дозаполняется, Done-кандидат не остаётся
            // без ссылки на артефакт; отказ записи — warn без bounce
            // (строка и так ждёт владельца, мержа не будет).
            PrState::Merged => {
                if let Some(url) = probe.url.as_deref() {
                    if let Err(e) = self.fill_cell_if_differs(board, task, url).await {
                        tracing::warn!(
                            event = "automerge.pr_cell_fill_failed",
                            number = task.number(),
                            error = %e,
                            "Automerge: дозаполнение смерженного PR не удалось — строка ждёт владельца в Review"
                        );
                    }
                }
                tracing::info!(
                    event = "automerge.merged",
                    number = task.number(),
                    "Automerge: PR уже смержен — строка ждёт владельца в Review"
                );
                Ok(AutomergeOutcome::Other)
            }
            PrState::Foreign => {
                tracing::info!(
                    event = "automerge.foreign",
                    number = task.number(),
                    "Automerge: PR-URL неуправляемого вендора — строка ждёт владельца в Review (#1269)"
                );
                Ok(AutomergeOutcome::Other)
            }
            PrState::Missing => {
                self.bounce(board, task, "branch set, PR not found", out)
                    .await?;
                Ok(AutomergeOutcome::Other)
            }
            PrState::Closed { head_ref } => {
                // #2613 вариант В: собственный закрытый PR (голова == ветка
                // строки) — bounce как прежде; целевой закрытый PR в ячейке
                // (чужая/неизвестная голова или пустая ветка строки) —
                // терминально в Review: петля на origa#2565 разорвана здесь.
                if closed_is_own_head(&head_ref, task.branch().map(|b| b.as_str())) {
                    self.bounce(board, task, "PR closed without a merge", out)
                        .await?;
                    Ok(AutomergeOutcome::Other)
                } else {
                    tracing::info!(
                        event = "automerge.closed_terminal",
                        number = task.number(),
                        head_ref = ?head_ref,
                        branch = task.branch().map(|b| b.as_str()).unwrap_or(""),
                        "Automerge: PR в ячейке закрыт без мержа, голова не ветка строки — строка остаётся в Review (#2613)"
                    );
                    Ok(AutomergeOutcome::ClosedTerminal {
                        url: probe
                            .url
                            .clone()
                            .or_else(|| task.pr().map(|u| u.as_str().to_string())),
                        head_ref,
                    })
                }
            }
            PrState::Open {
                mergeable: false, ..
            } => {
                self.bounce(board, task, "PR conflicts with master", out)
                    .await?;
                Ok(AutomergeOutcome::Other)
            }
            PrState::Open {
                ci_green: false, ..
            } => {
                self.bounce(board, task, "PR has red CI", out).await?;
                Ok(AutomergeOutcome::Other)
            }
            PrState::Open {
                mergeable: true,
                ci_green: true,
                ci_verified: _,
                base_fresh: false,
            } => {
                // #2189: зелёный чек — снимок merge-рефа на момент рана.
                // Базовая ветка ушла после него (имя — из base.ref адаптера,
                // ADR-077: не везде master): текстового конфликта может не
                // быть, но проверенного сочетания «голова + текущая база»
                // нет — мерж не выполняется, строка уходит обновлять ветку
                tracing::info!(
                    event = "automerge.stale_base",
                    number = task.number(),
                    "Automerge: базовая ветка ушла после рана — свежесть не доказана, мерж пропущен"
                );
                self.bounce(
                    board,
                    task,
                    "базовая ветка ушла после рана — обнови ветку, верни в «Ревью результата»",
                    out,
                )
                .await?;
                Ok(AutomergeOutcome::Other)
            }
            PrState::Open {
                mergeable: true,
                ci_green: true,
                ci_verified: _,
                base_fresh: true,
            } => {
                // Дозаполнение canonical PR-ячейки (#1519): вердикт о
                // конкретном PR есть, ячейка пуста или несёт протухший URL —
                // пишем резолв до мержа; отказ записи — bounce (канон
                // UC-01, авторемонт без мержа); мерж по
                // probe-верифицированному URL — мержится ровно то, что
                // прощупано.
                let url = match probe.url.as_deref() {
                    Some(u) => u,
                    None => {
                        // Defensive: на текущих гейтвеях недостижимо
                        // (Open = вердикт о конкретном PR) — текст без
                        // «not found», чтобы не лгал о причине
                        self.bounce(board, task, "probe resolved no PR URL", out)
                            .await?;
                        return Ok(AutomergeOutcome::Other);
                    }
                };
                if let Err(e) = self.fill_cell_if_differs(board, task, url).await {
                    self.bounce(board, task, &format!("PR cell fill failed: {e}"), out)
                        .await?;
                    return Ok(AutomergeOutcome::Other);
                }
                match self.prs.merge(&board.repo, url).await {
                    Ok(()) => {
                        // мерж без закрытия: строка остаётся в Review —
                        // финализация (Done) всегда за владельцем (#1232).
                        // Ok = «принято форжем»: GitHub — немедленный мерж,
                        // Gitea (#1848) — мерж ИЛИ нативное расписание
                        // авто-мержа (201 schedule / 409 already-scheduled
                        // на ретраях тика, пока висят required-чеки);
                        // факт мержа добирает следующий probe (Merged)
                        tracing::info!(
                            event = "automerge.accepted",
                            number = task.number(),
                            "Automerge: мерж принят форжем (мерж или нативное расписание Gitea) — строка остаётся в Review"
                        );
                        Ok(AutomergeOutcome::Merged)
                    }
                    Err(e) => {
                        // #2440 (инстанс #2425): merge-API может отказать
                        // гонкой уже идущего мержа («405 Merge already in
                        // progress») — мерж по факту состоялся. Перепроба
                        // перед bounce: Merged/Pending — не отказ, строка
                        // остаётся в Review (следующий тик добьёт факт);
                        // прочие исходы — bounce с исходной причиной.
                        let reprobe = self
                            .prs
                            .probe(&board.repo, Some(url), task.branch().map(|b| b.as_str()))
                            .await;
                        match reprobe {
                            Ok(p)
                                if matches!(
                                    p.state,
                                    PrState::Merged | PrState::Pending | PrState::Deferred { .. }
                                ) =>
                            {
                                tracing::info!(
                                    event = "automerge.merge_race_resolved",
                                    number = task.number(),
                                    state = ?p.state,
                                    "Automerge: отказ мержа оказался гонкой — перепроба не bounce"
                                );
                                Ok(AutomergeOutcome::Other)
                            }
                            // #2613 (явное сужение UC-86 ровно здесь): перепроба
                            // Closed с чужой/неизвестной головой — терминально
                            // без bounce; своя голова уходит в bounce ниже с
                            // исходной причиной, как UC-86 сегодня.
                            Ok(p) if matches!(&p.state, PrState::Closed { head_ref } if !closed_is_own_head(head_ref, task.branch().map(|b| b.as_str()))) =>
                            {
                                let head_ref = match &p.state {
                                    PrState::Closed { head_ref } => head_ref.clone(),
                                    _ => None,
                                };
                                tracing::info!(
                                    event = "automerge.closed_terminal",
                                    number = task.number(),
                                    head_ref = ?head_ref,
                                    branch = task.branch().map(|b| b.as_str()).unwrap_or(""),
                                    "Automerge: перепроба после отказа мержа — закрытый целевой PR, строка остаётся в Review (#2613)"
                                );
                                Ok(AutomergeOutcome::ClosedTerminal {
                                    url: p.url.clone().or_else(|| Some(url.to_string())),
                                    head_ref,
                                })
                            }
                            // #2631 (инстанс #2359): ошибка мержа — класс
                            // already-in-progress, а перепроба ещё видит PR
                            // открытым любой формы: мерж реально идёт,
                            // GitHub просто ещё не показал его смерженным.
                            // Ожидание без bounce: эпизодный след ставит
                            // delivery.rs, следующим тиком мерж
                            // предлагается снова; форма Open на этом тике
                            // не раскладывается (конфликт/красный CI/stale
                            // разложит обычная проба следующего тика).
                            Ok(p)
                                if e.is_pr_merge_in_progress()
                                    && matches!(p.state, PrState::Open { .. }) =>
                            {
                                tracing::info!(
                                    event = "automerge.merge_in_progress",
                                    number = task.number(),
                                    "Automerge: мерж уже идёт в форже, перепроба ещё видит PR открытым — ожидание без bounce (#2631)"
                                );
                                Ok(AutomergeOutcome::MergeInProgress {
                                    url: p.url.clone().unwrap_or_else(|| url.to_string()),
                                })
                            }
                            // #2631, граница 3 плана (прецедент #2466):
                            // перепроба отказала инфраструктурно — состояние
                            // PR неизвестно, ложный bounce не положен.
                            Err(reprobe_err)
                                if e.is_pr_merge_in_progress() && reprobe_err.is_pr_transient() =>
                            {
                                tracing::info!(
                                    event = "automerge.merge_in_progress",
                                    number = task.number(),
                                    "Automerge: мерж уже идёт в форже, перепроба инфраструктурно отказала — ожидание без bounce (#2631)"
                                );
                                Ok(AutomergeOutcome::MergeInProgress {
                                    url: url.to_string(),
                                })
                            }
                            _ => {
                                self.bounce(board, task, &format!("merge failed: {e}"), out)
                                    .await?;
                                Ok(AutomergeOutcome::Other)
                            }
                        }
                    }
                }
            }
        }
    }

    /// Дозаполнение canonical PR-ячейки, если она расходится с резолвом
    /// (#1519; ревью Low раунда 3 — единая точка «записать, если
    /// расходится» вместо дубля в Merged/Open ветках): живая ячейка не
    /// переписывается, запись логируется. Err — отказ записи, решение
    /// (bounce/warn) за вызывающей веткой. URL резолва парсится здесь
    /// один раз — дальше в порты идёт доменный \`&PrUrl\`.
    async fn fill_cell_if_differs(
        &self,
        board: &BoardPlan,
        task: &Task,
        url: &str,
    ) -> UsecaseResult<()> {
        if task.pr().map(|u| u.as_str()) == Some(url) {
            return Ok(());
        }
        let parsed = uwuwu_domain::PrUrl::parse(url)
            .ok_or_else(|| UsecaseError::Board(format!("PR «{url}» is not an http(s) URL")))?;
        self.board
            .set_pr(&board.board, task.number(), &parsed)
            .await?;
        tracing::info!(
            event = "automerge.pr_cell_filled",
            number = task.number(),
            url,
            "Automerge: canonical PR-ячейка дозаполнена резолвом (#1519)"
        );
        Ok(())
    }

    /// Bounce в In Progress с комментом-причиной (канон UC-01) — единая
    /// точка инкремента `automerge_bounced` (#1519, ревью Low: правило
    /// «семантический bounce = +1» живёт здесь, не на сайтах вызова).
    async fn bounce(
        &self,
        board: &BoardPlan,
        task: &Task,
        why: &str,
        out: &mut TickOutcome,
    ) -> UsecaseResult<()> {
        self.board
            .set_status(&board.board, task.number(), Status::InProgress)
            .await?;
        self.board
            .post_comment(task.number(), &format!("Automerge: back to work — {why}."))
            .await?;
        tracing::info!(
            event = "automerge.bounce",
            number = task.number(),
            why,
            "Automerge: bounce"
        );
        out.automerge_bounced += 1;
        Ok(())
    }
}

/// Хвост непрочитанных: всё после последнего доставленного (seen). За один
/// непрерывный ход агента копятся несколько комментов (вердикт ревьювера +
/// ответ владельца) — доставка только последнего поглощала промежуточные
/// навсегда (#1206). Единое правило для будильника и границы дева (#1993).
/// Материал раунда: комменты новее последней активности сессии, кроме
/// адресованных роли (#2007) — вопрос и ответ Q&A держателя не касаются.
/// Без пробы активности границы свежести нет: пусто (fail-closed, журнал
/// целиком в промпт не едет).
pub(crate) fn fresh_round_comments<'a>(
    comments: &'a [CommentRef],
    activity: Option<u64>,
    addressed: &dyn Fn(&str) -> bool,
) -> Vec<&'a CommentRef> {
    comments
        .iter()
        .filter(|c| activity.is_some_and(|at| c.created_ms > at))
        .filter(|c| !addressed(&c.id))
        .collect()
}

/// Канонический хвост после курсора: комменты строго за `seen`.
/// Без курсора (нет или вымылся) и с меткой рождения читателя
/// (`spawned_at`, #2281/#2320) — все комменты новее рождения: первый
/// wakeup не теряет промежуточные вердикты. Пустой фильтр рождения
/// запрещён: прежнее поведение (последний) сохраняет поглощение
/// бейзлайна в actions. Объём принят явно: метка слота может быть
/// старой (внешний claim без нового спавна) — первый wakeup несёт
/// журнал с рождения, курсор после доставки встаёт на последний.
pub(crate) fn tail_after_seen(
    comments: Vec<CommentRef>,
    seen: Option<&str>,
    spawned_at: Option<u64>,
) -> Vec<CommentRef> {
    let born_tail = |comments: Vec<CommentRef>| -> Vec<CommentRef> {
        if let Some(at) = spawned_at {
            let fresh: Vec<CommentRef> = comments
                .iter()
                .filter(|c| c.created_ms > at)
                .cloned()
                .collect();
            if !fresh.is_empty() {
                return fresh;
            }
        }
        comments.into_iter().next_back().into_iter().collect()
    };
    match seen {
        Some(seen_id) => match comments.iter().position(|c| c.id == seen_id) {
            Some(i) => comments.into_iter().skip(i + 1).collect(),
            None => born_tail(comments),
        },
        None => born_tail(comments),
    }
}

/// Тайтл конвейерной сессии: `#<номер> <эмодзи стадии> <тайтл>` (задача
/// #1212); единая точка сборки — bootstrap наследует тем же значением.
fn session_title(task: &Task, slot: Slot) -> String {
    format!("#{} {} {}", task.number(), slot.emoji(), task.title())
}

/// Маркеры слотов в spawn_prompt — контракт мок-стенда:
/// `mock_opencode::stage_action_of_prompt` классифицирует спавн по этим
/// фрагментам (импортирует константу). Методика стадии живёт в дефе агента;
/// сервер шлёт данные, маркер и указатель, а контракт хода (UC-11) и
/// bootstrap-подсказки (UC-05) остаются в этом промпте.
pub const STAGE_PROMPTS: &[(Slot, &str)] = &[
    (Slot::Design, "stage=developer/design"),
    (Slot::Dev, "stage=developer/dev"),
    (Slot::PlanReview, "stage=plan-reviewer"),
    (Slot::ResultReview, "stage=code-quality-reviewer"),
    (Slot::Test, "stage=tester"),
    (Slot::TestReview, "stage=test-reviewer"),
];

/// Re-entry промпт тестера (#1607): третий легальный выход хода —
/// вопрос другой роли задачи (#2007). Носитель контракта, пин —
/// `prompt_carrier_tests`.
pub(crate) fn tester_reentry_prompt(number: u64) -> String {
    format!(
        "Repeat testing round for task #{number}: run the delta per Delta mode (agents/tester.md) — verdict only after a real delta run. \
         If the owner answered a Needs attention question, fix the reply in the body and pass owner_answer when clearing it, with your session (echo $OPENCODE_SESSION_ID) in the same task_edit call — a factory call with owner_answer but no valid session is refused before the mutation (#2789); the server itself posts the reply verbatim as the owner's comment in the user channel; do not post your own copy. If the receipt reports NOT relayed, post the owner word yourself. \
         If you asked another role of this task a question (tools.uwuwu.task_ask), you may end the turn — the answer arrives as a wakeup."
    )
}

/// Правило доставки wakeup'а (#2695, B2 симметрично #2687): видимый
/// слоту канал — всегда; единственное межпарное исключение этой ветки —
/// вердикт ревьюера результата (канал Dev) слоту Test на входе в Testing.
/// Доменное `visible_to_slot` (US-30, чтение спавн-контекста) не тронуто:
/// исключение живёт только в точке доставки. Симметричная клауза #2687
/// (канал Test → слот Dev) добавится в эту же функцию при ребейзе второго
/// по мержу — второго правила не заводится.
pub(crate) fn wakeup_delivers_to(channel: CommentChannel, slot: Slot) -> bool {
    channel.visible_to_slot(slot) || (slot == Slot::Test && channel == CommentChannel::Dev)
}

/// Текст коммента в wakeup-промпте (#2695): межпарно доставленный коммент
/// помечается каналом — тело чужой пары без метки читается как свой
/// контекст.
fn wakeup_comment_text(c: &CommentRef, slot: Slot) -> String {
    if c.channel.visible_to_slot(slot) {
        c.body.clone()
    } else {
        format!("[channel {}]\n{}", naming::channel_name(c.channel), c.body)
    }
}

/// Текст указателя спавн-среза (#2695, решение владельца А): свежий спавн
/// тестера читает вердикт ревьюера в канале dev перед работой — спавн-
/// контекст по-прежнему режется видимыми каналами слота, указатель ведёт
/// отдельным чтением (образец — `tester_fail_hint` #2687). Предикат —
/// сам слот Test: тестер спавнится только в Testing, куда строка попадает
/// после вердикта ревьюера.
fn reviewer_verdict_hint(slot: Slot) -> &'static str {
    if slot == Slot::Test {
        "Reviewer verdict: the latest reviewer verdict of this round is in the \"dev\" channel — \
         read it (task_get(…, comments_channel: \"dev\")) before working.\n"
    } else {
        ""
    }
}

/// Сессия известна фабрике до промпта — id уходит примером `task_claim`
/// литералом: внутри Code Mode у агента нет `process.env` (#2116).
pub(crate) fn spawn_prompt(board: &BoardPlan, task: &Task, slot: Slot, session: &str) -> String {
    let stage = STAGE_PROMPTS
        .iter()
        .find(|(s, _)| *s == slot)
        .map(|(_, m)| *m)
        .unwrap_or_default();
    let agent = Agent::of_slot(slot)
        .map(naming::agent_name)
        .unwrap_or_default();
    // Заявка дев-слота — только дев-семейству: ревью- и тест-сессии
    // приписывает фабрика, и пример из шаблона не должен звать их туда.
    let claim_hint = match slot {
        Slot::Design | Slot::Dev => format!(
            "\n- claim the dev slot: tools.uwuwu.task_claim({{number: {number}, session: \"{session}\"}})",
            number = task.number(),
            session = session
        ),
        _ => String::new(),
    };
    let own_channel = CommentChannel::of_slot(slot)
        .map(crate::naming::channel_name)
        .unwrap_or_default();
    let reviewer_hint = reviewer_verdict_hint(slot);
    let finish = match slot {
        Slot::Design => "plan into the body → set the status to «Plan review»",
        Slot::Dev => "code/CI/PR/report ready → set the status to «Result review»",
        Slot::PlanReview => {
            "verdict in a comment → approve/request_changes and the status per the verdict"
        }
        Slot::ResultReview => {
            "verdict in a comment → approve/request_changes and the status per the verdict"
        }
        Slot::Test => {
            "pass/fail verdict in a comment → pass: with (tester) commits — «Testing review»; without — «Review»; fail — In Progress"
        }
        Slot::TestReview => {
            "verdict in a comment → «Review» (clean) or «Testing» (findings) per the verdict"
        }
    };
    format!(
        "Task #{number} «{title}» (board «{board}», project {project}).\n\
         You are a uwuwu pipeline agent (repo canon). {stage}.\n\
         Methodology: agents/{agent}.md (loaded by opencode as your agent definition).\n\
         Comment channels (#2399): your stage pair channel is «{own_channel}» — verdicts and\n\
         pair discussion go via task_comment with channel: \"{own_channel}\" passed explicitly\n\
         (the dev-family session cell resolves to Dev, so Design passes «design» explicitly);\n\
         questions/reports to the owner go to channel: \"user\". Read context with\n\
         task_get(…, comments_channel: \"{own_channel}\") for your pair and comments_channel: \"user\" for the owner thread.\n\
         {reviewer_hint}\
         \n\
         ⚠ Turn contract: your session SLEEPS after the reply — the pipeline will not\n\
         continue until you close the transaction. Do not end the turn without one of:\n\
         1) a status transition (tools.uwuwu.task_edit({{number: {number}, project: \"{project}\", status: …}})): {finish};\n\
         2) a question to the owner in a comment (tools.uwuwu.task_comment) + status\n\
         «Needs attention»;\n\
         3) a question to another role of this task (tools.uwuwu.task_ask) — you may end\n\
         the turn: the answer arrives as a wakeup, the stall contour is suppressed until\n\
         the answer or its TTL;\n\
         4) a long-running command still running in the tool's background mode — end the\n\
         turn with a one-line interim text naming the command and what its completion\n\
         will bring; the completion wakeup resumes the turn.\n\
         Waiting is never foreground `sleep`, a polling loop (`until ...; do sleep ...;\n\
         done` and timeout/SECONDS equivalents), or a detached process (`(... ) &`,\n\
         `nohup ... &`): those forms have no completion notification by construction.\n\
         A background job lives only while serve lives; after a wakeup about a cancelled\n\
         background command, re-check the actual state yourself instead of waiting for\n\
         the lost notification. A run longer than an hour is split into parts or gets a\n\
         comment on the task.\n\
         «Worked and went silent» = the row hangs until the pipeline auto-ping\n\
         (15 min after a finished turn, up to 60 min while the turn is in progress).\n\
         \n\
         After the owner answers a question in Needs attention: fix the reply in the body \
         and call tools.uwuwu.task_edit with owner_answer set to that reply and the source \
         status — the gate requires it; pass session: \"{session}\" in the same call — a \
         factory call with owner_answer but no valid session is refused before the \
         mutation (#2789). When the transition uses owner_answer, the server \
         itself posts the reply verbatim as the owner's comment in the user channel — \
         do not post your own copy of the owner's reply. If the receipt reports NOT \
         relayed, post the owner word yourself. A word that does not clear Needs \
         attention through owner_answer: record it as a comment in the user channel as before.\n\
         \n\
         The platform goes through the uwuwu server MCP tools (Code Mode: tools.uwuwu.*):\n\
         - task body and comments: tools.uwuwu.task_get({{number: {number}, project: \"{project}\"}})\n\
         - owner persona (read first): tools.uwuwu.person_show()\n\
         - project canon docs: tools.uwuwu.docs_ls({{path: \"Projects/{project}\"}}), then tools.uwuwu.docs_read({{slug: \"<name from the listing>\"}}) for README, Design Spec, the deployment doc, and runbooks on the task topic. Never guess a slug: a doc absent from the folder is a normal skip\n\
         - run the task: tools.uwuwu.task_edit({{number: {number}, project: \"{project}\", status: …}}) / tools.uwuwu.task_comment({{number: {number}, text: …, session: \"{session}\"}}) — the status call always names the board project; comment and claim are number-addressed{claim_hint}\n\
         \n\
         AGENTS.md priority (#2321): the task-worktree copy is canonical; the global master copy may lag — on conflict the worktree copy wins.\n\
         Work per the AGENTS.md canon; reports and questions go in comments (tools.uwuwu.task_comment).",
        number = task.number(),
        title = task.title(),
        board = board.board,
        project = board.project,
        agent = agent,
    )
}

// Бюджет команды task-env — [pipeline] task_env_command_budget_ms (uwuwu#1798);
// батч env-gc носит свой бюджет прохода (env_gc.rs). #1526.
