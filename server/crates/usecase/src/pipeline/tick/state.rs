use super::*;
use std::sync::Mutex;

/// Гейт CUP на доставке мягкого пинга (#1313): пинг — запуск хода,
/// слот выделяется как будильнику/спавну. Бандл «политика + занятость» —
/// один смысловой вход вердикт-прохода сталл-детекта; с #1626 — и
/// доставки раунд-промпта мастер-сессии (actions.rs).
#[derive(Debug, Clone, Copy)]
pub(crate) struct CupGate {
    pub(crate) policy: SpawnPolicy,
    pub(crate) active_now: usize,
}

impl CupGate {
    /// Кап полон — новый ход не выдаётся.
    pub(crate) fn full(&self) -> bool {
        self.active_now >= self.policy.cup
    }
}

/// Причина hold спавна: зрение недоступно или в env живая сестра.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpawnHold {
    /// Список исполнителя проекта недоступен — спавн без зрения невозможен,
    /// hold до восстановления скана (#1263).
    BlindScan,
    /// Живая сессия той же семьи в env строки (#1163).
    Live,
}

/// Кандидат-жертва преемпшена (#1259): busy low/empty-строка доски, чей
/// слот CUP может быть отдан кандидату строже нижнего ранга. Срез H
/// (#2271, формулировка #2242): в пул также попадают нестрочные
/// дример- и крон-сессии рангом Empty — опознание по union-скану:
/// агент `dreamer` или тайтл «⏰ …» (канон спавна кронов, crons.rs).
/// Боты и ручные сессии владельца в пул не попадают никогда (UC-05).
#[derive(Clone)]
pub(crate) struct PreemptCandidate {
    /// Гейтвей исполнителя жертвы (abort/delete — через него): для
    /// строчных — гейтвей проекта, для нестрочных — исполнителя,
    /// в чьём списке сессии найдена (#2271 срез H).
    pub gw: Gateway,
    /// Нестрочная жертва: ячейки/слота нет, гашение без снятия ячейки.
    pub nonrow: bool,
    /// Доска и слот жертвы: сброс луп-гварда/кулдауна и снятие ячейки
    /// на месте гашения (#1412).
    pub board: String,
    pub slot: Slot,
    pub number: u64,
    pub session: String,
    pub priority: Priority,
    /// ms спавна слота жертвы: детерминизм выбора (свежее — раньше).
    pub spawned_ms: u64,
}

/// Пул жертв тика: собирается в run() из union-скана, расходуется
/// HeldCup-ветками spawn_branch (по одной жертве на отдачу слота).
/// Mutex — не для параллелизма (доски обходятся последовательно):
/// interior mutability для изъятия жертв между досками сквозь await
/// и Send-ность будущего тика.
#[derive(Default)]
pub(crate) struct PreemptPool {
    candidates: Mutex<Vec<PreemptCandidate>>,
}

impl PreemptPool {
    pub(super) fn push(&self, c: PreemptCandidate) {
        self.candidates.lock().unwrap().push(c);
    }

    /// Взять жертву для кандидата: строго ниже рангом; среди подходящих —
    /// минимальный ранг, при равенстве — свежее заспавненная (контекст
    /// младше — дешевле потерять). Достаёт из пула (повторное гашение
    /// одной жертвы в тике невозможно).
    /// Снять уже погашенную пиком сессию из пула преемпшена (#2206):
    /// одна и та же busy-жертва не гасится дважды за тик — иначе второе
    /// гашение (`delete` + `clear_session`) ломает инвариант пика
    /// «сессия и ячейка живы» и дважды вычитает слот из капа.
    pub(super) fn drop_session(&self, session: &str) {
        self.candidates
            .lock()
            .unwrap()
            .retain(|c| c.session != session);
    }

    pub(super) fn take(&self, waiter: &Task) -> Option<PreemptCandidate> {
        let mut cands = self.candidates.lock().unwrap();
        let idx = cands
            .iter()
            .enumerate()
            .filter(|(_, c)| uwuwu_domain::can_preempt(waiter.priority(), c.priority))
            .min_by_key(|(_, c)| {
                (
                    std::cmp::Reverse(c.priority.rank()),
                    std::cmp::Reverse(c.spawned_ms),
                )
            })
            .map(|(i, _)| i)?;
        Some(cands.remove(idx))
    }
}

/// Жертва пик-гашения (#2206): идущий ход строки на целевом провайдере.
/// Отбор — по busy из union-скана; сессия и ячейка остаются живыми,
/// поэтому слот и состояние спавна тут не трогаются.
#[derive(Debug, Clone)]
pub(crate) struct PeakAbortCandidate {
    pub(super) project: String,
    pub(super) board: String,
    pub(super) number: u64,
    pub(super) slot: Slot,
    pub(super) session: String,
    /// Пик-фолбэк слота на момент отбора (#2742): задан — после
    /// abort ход продолжается на фолбэк-модели в той же сессии.
    pub(super) fallback_model: Option<uwuwu_domain::SpawnModel>,
}

/// Глобальная очередь кандидатов тика (#1586): строки всех досок
/// упорядочиваются до обхода — сначала продолжения, затем новые;
/// внутри тира — приоритет, доска в порядке конфига, порядок строк.
/// Классификация по снапшоту до round_transition — см. домен.
/// Дебаг-гейт одной строки (мок-E2E): `UWUWU_ONLY_TASK=<number>`.
pub(crate) fn collect_candidates<'b>(
    boards: &mut [(&'b BoardPlan, Vec<Task>)],
    only: Option<u64>,
) -> Vec<(usize, usize, &'b BoardPlan, Task)> {
    let mut rows = Vec::new();
    for (bi, (board, tasks)) in boards.iter_mut().enumerate() {
        for (ri, t) in tasks.drain(..).enumerate() {
            if only.is_some_and(|n| t.number() != n) {
                continue;
            }
            rows.push((bi, ri, *board, t));
        }
    }
    rows.sort_by_key(|(bi, ri, _board, t)| {
        (
            !uwuwu_domain::is_continuation(t),
            t.priority().rank(),
            *bi,
            *ri,
        )
    });
    rows
}

/// Live-набор строк («board:number») для гигиены контура вопросов (#2007).
/// None — зрение неполное: хоть одна доска не прочитана, и её строки
/// отсутствуют в снапшоте. prune по неполному набору снёс бы открытые
/// вопросы, кап и индекс адресованных целой доски (путь деградации #1503;
/// канон — `analyst.rs` и `dreamer.rs`: «полное зрение — условие prune»).
pub(crate) fn question_live_rows(
    boards: &[(&BoardPlan, Vec<Task>)],
    boards_failed: &[String],
) -> Option<HashSet<String>> {
    if !boards_failed.is_empty() {
        return None;
    }
    Some(
        boards
            .iter()
            .flat_map(|(bp, tasks)| {
                tasks
                    .iter()
                    .map(move |t| format!("{}:{}", bp.board, t.number()))
            })
            .collect(),
    )
}

/// Прунинг карты границы возвратов мёртвого хода (#2793): записи строк,
/// отсутствующих в снапшоте досок, снимаются. Набор строится по
/// `boards` до `collect_candidates` и дебаг-фильтра `UWUWU_ONLY_TASK`
/// (прецедент `question_live_rows`): отладочный фильтр одного тика не
/// должен стирать границы прочих строк. Неполное зрение
/// (`boards_failed`) — пруна нет.
pub(crate) fn prune_turn_returns(
    map: &mut std::collections::HashMap<TurnBoundKey, TurnReturnRecord>,
    boards: &[(&BoardPlan, Vec<Task>)],
    boards_failed: &[String],
) {
    if !boards_failed.is_empty() {
        return;
    }
    let live: std::collections::HashSet<(&str, u64)> = boards
        .iter()
        .flat_map(|(bp, tasks)| tasks.iter().map(move |t| (bp.board.as_str(), t.number())))
        .collect();
    map.retain(|k, _| live.contains(&(k.0.as_str(), k.1)));
}
