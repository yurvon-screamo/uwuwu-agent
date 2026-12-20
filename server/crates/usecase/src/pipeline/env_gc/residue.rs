//! Эпизоды env-остатков (#2359, FAIL — #2848): вердикты скрипта
//! Dirty/NoRepo/Foreign/Fail по закрытым строкам, чей env автоснос не
//! берёт. Ключ —
//! (board, number, closed_at), как у EnvGcGone: закрытие отделяет
//! новую жизнь строки после reopen от прежнего эпизода. Первый
//! эпизод ключа в процессе — warn `env.gc_residue` вызывающего кода;
//! повторы инкрементят repeats молча.
//!
//! Записи живут в памяти процесса: рестарт сбрасывает их (то же
//! допущение, что у EnvGcGone) — первый тик после рестарта даст по
//! одному warn на каждый активный остаток. Размер остатков сервер
//! не узнаёт: его даёт живая инвентаризация крона (#2359 срез 3).

use std::collections::HashMap;
use std::sync::Mutex;

/// Вердикт-остаток: env закрытой строки скрипт не снёс.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResidueVerdict {
    Dirty,
    NoRepo,
    Foreign,
    Fail,
}

impl ResidueVerdict {
    /// Глагол скрипта — стабильный литерал для логов и диагностики.
    pub fn name(self) -> &'static str {
        match self {
            Self::Dirty => "DIRTY",
            Self::NoRepo => "NOREPO",
            Self::Foreign => "FOREIGN",
            Self::Fail => "FAIL",
        }
    }
}

/// Ключ эпизода остатка. `closed_at` отделяет новую жизнь строки
/// после reopen от прежнего эпизода.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ResidueKey {
    board: String,
    number: u64,
    closed_at: u64,
}

impl ResidueKey {
    fn new(board: &str, number: u64, closed_at: Option<u64>) -> Option<Self> {
        // Кандидатом бывает только строка с датой закрытия
        // (domain/src/task.rs: closed_older_than).
        closed_at.map(|closed_at| Self {
            board: board.to_owned(),
            number,
            closed_at,
        })
    }
}

#[derive(Debug, Clone, Copy)]
struct ResidueEntry {
    verdict: ResidueVerdict,
    repeats: u64,
}

/// Активные эпизоды остатков процесса. Снятие — по явному сносу env
/// (SWEPT/UNTRACKED/ABSENT скрипта): остаток разрешён.
#[derive(Debug, Default)]
pub struct EnvGcResidue {
    rows: Mutex<HashMap<ResidueKey, ResidueEntry>>,
}

impl EnvGcResidue {
    /// Фиксация эпизода. `true` — ключ новый (нужен warn вызывающему);
    /// повтор инкрементит repeats и обновляет вердикт (грязь могла
    /// смениться классом между тиками).
    pub fn record(
        &self,
        board: &str,
        number: u64,
        closed_at: Option<u64>,
        verdict: ResidueVerdict,
    ) -> bool {
        let Some(key) = ResidueKey::new(board, number, closed_at) else {
            return false;
        };
        let mut rows = self.rows.lock().expect("env-gc residue lock");
        match rows.get_mut(&key) {
            Some(entry) => {
                entry.verdict = verdict;
                entry.repeats += 1;
                false
            }
            None => {
                rows.insert(
                    key,
                    ResidueEntry {
                        verdict,
                        repeats: 0,
                    },
                );
                true
            }
        }
    }

    /// Снятие остатков строки по всем жизням (board, number): env
    /// снесён или отсутствует — эпизоды закрыты, включая ключи
    /// прежних закрытий, пережившие reopen (review #2359: иначе
    /// residue монотонно завышен внутри жизни процесса).
    pub fn clear_row(&self, board: &str, number: u64) {
        let mut rows = self.rows.lock().expect("env-gc residue lock");
        rows.retain(|key, _| !(key.board == board && key.number == number));
    }

    /// Сводка для completed-события прохода по доске: (активных
    /// ключей этой доски, суммарные repeats по ним). completed —
    /// событие конкретной доски; глобальный счётчик чужих досок
    /// сюда не несём (review #2359).
    pub fn snapshot(&self, board: &str) -> (usize, u64) {
        let rows = self.rows.lock().expect("env-gc residue lock");
        let mine: Vec<&ResidueEntry> = rows
            .iter()
            .filter(|(key, _)| key.board == board)
            .map(|(_, entry)| entry)
            .collect();
        (
            mine.len(),
            mine.iter().map(|entry| entry.repeats).sum::<u64>(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_episode_records_and_repeats_count() {
        let residue = EnvGcResidue::default();
        assert!(residue.record("b", 7, Some(100), ResidueVerdict::Dirty));
        assert!(!residue.record("b", 7, Some(100), ResidueVerdict::Dirty));
        assert!(!residue.record("b", 7, Some(100), ResidueVerdict::NoRepo));
        assert_eq!(residue.snapshot("b"), (1, 2));
        assert_eq!(residue.snapshot("other"), (0, 0));
    }

    #[test]
    fn closed_at_separates_lives_and_clear_row_forgets_all() {
        let residue = EnvGcResidue::default();
        assert!(residue.record("b", 7, Some(100), ResidueVerdict::Dirty));
        // Reopen + новое закрытие — другой ключ, эпизод новый.
        assert!(residue.record("b", 7, Some(200), ResidueVerdict::Dirty));
        assert!(residue.record("other", 7, Some(100), ResidueVerdict::Dirty));
        residue.clear_row("b", 7);
        // Обе жизни доски b сняты; чужая доска не задета.
        assert_eq!(residue.snapshot("b"), (0, 0));
        assert_eq!(residue.snapshot("other"), (1, 0));
    }

    #[test]
    fn no_closed_at_no_episode() {
        let residue = EnvGcResidue::default();
        assert!(!residue.record("b", 7, None, ResidueVerdict::Foreign));
        assert_eq!(residue.snapshot("b"), (0, 0));
        assert_eq!(ResidueVerdict::Foreign.name(), "FOREIGN");
        assert_eq!(ResidueVerdict::Fail.name(), "FAIL");
    }
}
