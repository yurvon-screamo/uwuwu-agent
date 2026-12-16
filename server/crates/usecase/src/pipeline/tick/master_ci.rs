//! Watcher красного master (uwuwu#2492 срез 2, #2634): красный required CI
//! на голове master → ровно одна открытая задача на репозиторий (эпизод).
//! Дедуп тремя рубежами: персистентный маркер TickStateStore, поиск открытой
//! строки эпизода по префиксу тайтла в снапшоте досок тика, уникальность
//! тайтла create.

use super::*;
use crate::ports::{MasterCiHead, MasterCiMark, MasterCiVerdict, MasterCiVerdictMark};
use crate::tasks::write::NewTask;
use uwuwu_domain::TaskType;

const MASTER_BRANCH: &str = "master";

/// Детерминированный тайтл задачи эпизода (третий рубеж дедупа).
pub(super) fn master_ci_title(repo: &str, sha: &str) -> String {
    let sha7: String = sha.chars().take(7).collect();
    format!("master красный ({repo}): required CI упал на {sha7}")
}

/// Открытый эпизод репозитория (#2634, UC-1): минимальная по номеру
/// не-терминальная watcher-строка репозитория на любой голове. Префикс
/// с закрывающей скобкой и двоеточием: a/c не матчит тайтл a/cd.
fn open_episode_task(repo: &str, tasks: &[Task]) -> Option<u64> {
    let prefix = format!("master красный ({repo}):");
    tasks
        .iter()
        .filter(|t| t.title().starts_with(&prefix) && !t.status().is_terminal())
        .map(|t| t.number())
        .min()
}

/// Ревалидация маркера (#2634, Q2): задача маркера ещё открыта в снапшоте.
/// Терминальна или отсутствует в полном снапшоте — замыкания нет.
fn marked_task_open(tasks: &[Task], number: u64) -> bool {
    tasks
        .iter()
        .any(|t| t.number() == number && !t.status().is_terminal())
}

fn mark_new(sha: &str, verdict: MasterCiVerdictMark, now_ms: u64) -> MasterCiMark {
    MasterCiMark {
        sha: sha.to_string(),
        verdict,
        task: None,
        title_taken: false,
        failed_required: Vec::new(),
        run_urls: Vec::new(),
        checked_ms: now_ms,
    }
}

fn create_body(repo: &str, sha: &str, failed: &[String], urls: &[String], now_ms: u64) -> String {
    let mut body = format!(
        "## Постановка\n\nWatcher красного master (uwuwu#2492) завёл эту строку: required CI упал на голове master, а чинить его некому — красной осталась бы до следующего PR, жертвуя его CI.\n\n- Репозиторий: {repo}\n- Голова master: {sha}\n- Проба: {now_ms} ms epoch\n"
    );
    if !failed.is_empty() {
        body.push_str("- Упавшие required-чеки:\n");
        for (i, name) in failed.iter().enumerate() {
            match urls.get(i).filter(|u| !u.is_empty()) {
                Some(url) => body.push_str(&format!("  - {name} — {url}\n")),
                None => body.push_str(&format!("  - {name}\n")),
            }
        }
    }
    body.push_str(
        "\nРазбор — по канону триажа: симптом зарегистрирован, причину называет разбор на стадии фикса.\n",
    );
    body
}

/// Пин текста дубля живого create — тест в tick_tests/master_ci.rs
/// гоняет настоящий TaskWriteUseCase: перефразировка текстов в
/// tasks/write/create.rs и title.rs обязана держать обе фразы.
pub(crate) fn is_title_taken(error: &crate::error::UsecaseError) -> bool {
    let text = error.to_string();
    text.contains("already exists") || text.contains("already taken")
}

impl TickUseCase {
    /// Проход до обхода строк (рядом с question_pass), только Live:
    /// в Observe ни проб, ни записей. None любого порта — инертен.
    pub(super) async fn master_ci_pass(
        &self,
        boards: &[(&BoardPlan, Vec<Task>)],
        now_ms: u64,
        out: &mut TickOutcome,
    ) {
        if self.master_ci.is_none() || self.writer.is_none() {
            return;
        }
        let reprobe_ms = crate::runtime_values::master_ci_reprobe_ms();
        for (bp, tasks) in boards {
            if bp.master_ci_applies {
                self.master_ci_board(bp, tasks, now_ms, reprobe_ms, out)
                    .await;
            }
        }
    }

    async fn master_ci_board(
        &self,
        bp: &BoardPlan,
        tasks: &[Task],
        now_ms: u64,
        reprobe_ms: u64,
        out: &mut TickOutcome,
    ) {
        let Some(probe) = self.master_ci.as_ref() else {
            return;
        };
        // Доска с флагом, но без репозитория: проба в /repos//branches —
        // шум в логе каждый тик; пропуск до любой сети.
        if bp.repo.trim().is_empty() {
            return;
        }
        let head = match probe.head_sha(&bp.repo, MASTER_BRANCH).await {
            Ok(MasterCiHead::Sha(sha)) => sha,
            Ok(MasterCiHead::Deferred) => return,
            Err(e) => {
                tracing::warn!(event = "master_ci.probe_failed", board = %bp.board,
                    repo = %bp.repo, error = %e,
                    "Проба головы master отказала — эпизод следующего тика");
                return;
            }
        };
        if let Some(m) = self.state.master_ci_mark(&bp.board, &bp.repo) {
            if m.sha == head
                && self
                    .master_ci_same_sha(bp, tasks, &m, now_ms, reprobe_ms, out)
                    .await
            {
                return;
            }
        }
        self.master_ci_full(bp, tasks, &head, now_ms, out).await;
    }

    /// Тот же sha, что в маркере: true = эпизод закрыт без полного
    /// зонда; false = нужен полный зонд (Pending после окна перепроба).
    async fn master_ci_same_sha(
        &self,
        bp: &BoardPlan,
        tasks: &[Task],
        m: &MasterCiMark,
        now_ms: u64,
        reprobe_ms: u64,
        out: &mut TickOutcome,
    ) -> bool {
        match m.verdict {
            MasterCiVerdictMark::Green | MasterCiVerdictMark::Uncovered => true,
            MasterCiVerdictMark::Pending => now_ms.saturating_sub(m.checked_ms) < reprobe_ms,
            MasterCiVerdictMark::Red => match m.task {
                // Ревалидация (#2634): замыкание только пока задача
                // маркера открыта; закрыта/отсутствует — полный зонд.
                Some(n) => marked_task_open(tasks, n),
                None => {
                    // Зонда чеков нет: поиск открытого эпизода первым
                    // (до гейтов окна перепроба и title_taken), затем
                    // повторный create в окне перепроба.
                    if let Some(found) = open_episode_task(&bp.repo, tasks) {
                        let mut next = m.clone();
                        next.task = Some(found);
                        next.checked_ms = now_ms;
                        self.state
                            .set_master_ci_mark(&bp.board, &bp.repo, Some(next));
                        return true;
                    }
                    if m.title_taken || now_ms.saturating_sub(m.checked_ms) < reprobe_ms {
                        return true;
                    }
                    self.master_ci_create(bp, &m.sha, &m.failed_required, &m.run_urls, now_ms, out)
                        .await;
                    true
                }
            },
        }
    }

    /// Полный зонд при смене sha или отсутствии маркера.
    async fn master_ci_full(
        &self,
        bp: &BoardPlan,
        tasks: &[Task],
        head: &str,
        now_ms: u64,
        out: &mut TickOutcome,
    ) {
        let Some(probe) = self.master_ci.as_ref() else {
            return;
        };
        let verdict = match probe.master_ci(&bp.repo, MASTER_BRANCH, head).await {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(event = "master_ci.probe_failed", board = %bp.board,
                    repo = %bp.repo, error = %e,
                    "Зондирование required CI отказало — эпизод следующего тика");
                return;
            }
        };
        match verdict {
            MasterCiVerdict::Deferred => {}
            MasterCiVerdict::Green => {
                self.set_mark(bp, mark_new(head, MasterCiVerdictMark::Green, now_ms))
            }
            MasterCiVerdict::Uncovered => {
                tracing::warn!(event = "master_ci.uncovered", board = %bp.board,
                    repo = %bp.repo, sha = %head,
                    "Required ни в classic protection, ни в branch rules: watcher репозиторий не покрывает");
                self.set_mark(bp, mark_new(head, MasterCiVerdictMark::Uncovered, now_ms));
            }
            MasterCiVerdict::Pending => {
                self.set_mark(bp, mark_new(head, MasterCiVerdictMark::Pending, now_ms))
            }
            MasterCiVerdict::Red {
                failed_required,
                run_urls,
            } => {
                // Кросс-sha рубеж (#2634): открытая строка эпизода на
                // любой голове подавляет create; маркер — на новую
                // голову с её номером и свежим зондом.
                if let Some(found) = open_episode_task(&bp.repo, tasks) {
                    let mut m = mark_new(head, MasterCiVerdictMark::Red, now_ms);
                    m.task = Some(found);
                    m.failed_required = failed_required;
                    m.run_urls = run_urls;
                    self.set_mark(bp, m);
                    return;
                }
                self.master_ci_create(bp, head, &failed_required, &run_urls, now_ms, out)
                    .await;
            }
        }
    }

    fn set_mark(&self, bp: &BoardPlan, mark: MasterCiMark) {
        self.state
            .set_master_ci_mark(&bp.board, &bp.repo, Some(mark));
    }

    async fn master_ci_create(
        &self,
        bp: &BoardPlan,
        sha: &str,
        failed: &[String],
        urls: &[String],
        now_ms: u64,
        out: &mut TickOutcome,
    ) {
        let Some(writer) = self.writer.as_ref() else {
            return;
        };
        let spec = NewTask {
            title: master_ci_title(&bp.repo, sha),
            statement: create_body(&bp.repo, sha, failed, urls, now_ms),
            result: String::new(),
            kind: Some(TaskType::Bug),
            priority: "high".to_string(),
            complexity: "regular".to_string(),
            automerge: true,
            direct: false,
            depth: None,
            draft: false,
        };
        match writer.create(&bp.project, spec).await {
            Ok(receipt) => {
                out.master_red_flagged += 1;
                tracing::warn!(event = "master_ci.red", board = %bp.board,
                    repo = %bp.repo, sha = %sha, task = receipt.number,
                    "Required CI на голове master красный — заведена задача");
                let mut m = mark_new(sha, MasterCiVerdictMark::Red, now_ms);
                m.task = Some(receipt.number);
                m.failed_required = failed.to_vec();
                m.run_urls = urls.to_vec();
                self.set_mark(bp, m);
            }
            Err(e) => {
                let title_taken = is_title_taken(&e);
                if !title_taken {
                    tracing::warn!(event = "master_ci.create_failed", board = %bp.board,
                        repo = %bp.repo, sha = %sha, error = %e,
                        "Создание задачи о красном master отказало — повтор в окне перепроба");
                }
                let mut m = mark_new(sha, MasterCiVerdictMark::Red, now_ms);
                m.title_taken = title_taken;
                m.failed_required = failed.to_vec();
                m.run_urls = urls.to_vec();
                self.set_mark(bp, m);
            }
        }
    }
}
