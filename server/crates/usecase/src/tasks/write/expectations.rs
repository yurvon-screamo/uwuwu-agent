use crate::naming;
use uwuwu_domain::{Depth, TaskType};

/// Ожидания контрольного чтения edit: Some — значение менялось и должно
/// присутствовать на носителе; None — не менялось и не сверяется.
#[derive(Clone)]
pub(crate) struct EditExpectations {
    pub(super) title: Option<String>,
    pub(super) branch: Option<String>,
    pub(super) pr: Option<String>,
    pub(super) priority: Option<String>,
    pub(super) automerge: Option<bool>,
    pub(super) depth: Option<Depth>,
    pub(super) direct: Option<bool>,
    pub(super) complexity: Option<String>,
    pub(super) kind: Option<TaskType>,
}

impl EditExpectations {
    pub(super) fn is_empty(&self) -> bool {
        matches!(
            (
                &self.title,
                &self.branch,
                &self.pr,
                &self.priority,
                self.automerge,
                self.depth,
                self.direct,
                &self.complexity,
                self.kind,
            ),
            (None, None, None, None, None, None, None, None, None)
        )
    }

    /// Несошедшие ключи последнего чтения — в текст громкой ошибки.
    pub(super) fn mismatches(&self, view: &crate::ports::IssueView) -> Vec<&'static str> {
        let mut out = Vec::new();
        if let Some(t) = &self.title {
            if view.task.title() != t {
                out.push("title");
            }
        }
        if let Some(b) = &self.branch {
            if view.task.branch().map(|x| x.as_str()) != Some(b.as_str()) {
                out.push("branch");
            }
        }
        if let Some(u) = &self.pr {
            if view.task.pr().map(|x| x.as_str()) != Some(u.as_str()) {
                out.push("PR");
            }
        }
        if let Some(p) = &self.priority {
            if view.task.priority() != crate::naming::parse_priority(p) {
                out.push("priority");
            }
        }
        if let Some(a) = self.automerge {
            if view.task.automerge() != a {
                out.push("automerge");
            }
        }
        if self.depth.is_some_and(|d| view.task.depth() != d) {
            out.push("depth");
        }
        if self.direct.is_some_and(|d| view.task.direct() != d) {
            out.push("direct");
        }
        if let Some(c) = &self.complexity {
            if view.task.complexity() != naming::parse_complexity(c) {
                out.push("complexity");
            }
        }
        if self.kind.is_some_and(|k| view.task.kind() != Some(k)) {
            out.push("type");
        }
        out
    }
}
