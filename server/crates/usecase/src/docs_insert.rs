//! Атомарная выдача глобального ID строки таблицы (#2614): чистая функция
//! от контента; адаптер вызывает её под блокировкой строки дока в одной транзакции.
use crate::docs_ids::{canonical_digits, fence_free_lines, first_cell_id};
pub use crate::docs_ids::{
    doc_hash40, duplicate_message, duplicate_worsening, DuplicateWorsening, IdClass,
};
use crate::fm_guard::{self, AppendFm};
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertPlan {
    pub next: String,
    pub issued_id: String,
    pub anchor_line: usize,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InsertRefusal {
    AnchorNotFound,
    AnchorMulti(Vec<usize>),
    IdPlaceholder(String),
    RowShape(String),
    Overflow,
}
impl InsertRefusal {
    pub fn message(&self, slug: &str, content: &str) -> String {
        match self {
            Self::AnchorNotFound => format!(
                "refused: anchor-not-found — «{slug}» has no occurrence of the fragment; \
                 current doc_hash: {}; nothing was written",
                doc_hash40(content)
            ),
            Self::AnchorMulti(lines) => format!(
                "refused: anchor-multi — «{slug}» has {} occurrences of the fragment \
                 (lines {}); widen the fragment; nothing was written",
                lines.len(),
                lines
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::IdPlaceholder(d) => {
                format!("refused: id-placeholder — «{slug}»: {d}; nothing was written")
            }
            Self::RowShape(d) => {
                format!("refused: row-shape — «{slug}»: {d}; nothing was written")
            }
            Self::Overflow => format!(
                "refused: id-overflow — «{slug}»: number space exhausted; nothing was written"
            ),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertOutcome {
    pub issued_id: String,
    pub anchor_line: usize,
    pub bytes_before: usize,
    pub bytes_after: usize,
    pub lines_before: usize,
    pub lines_after: usize,
    pub hash_before: String,
    pub hash_after: String,
    pub fm: AppendFm,
}
fn next_number(content: &str, class: IdClass) -> Result<u64, InsertRefusal> {
    let mut max: Option<u64> = None;
    for line in fence_free_lines(content) {
        if let Some((c, digits)) = first_cell_id(line) {
            if c == class {
                let v: u64 = digits.parse().map_err(|_| InsertRefusal::Overflow)?;
                max = Some(max.map_or(v, |m| m.max(v)));
            }
        }
    }
    match max {
        None => Ok(1),
        Some(m) => m.checked_add(1).ok_or(InsertRefusal::Overflow),
    }
}
fn validate_template(t: &str) -> Result<String, InsertRefusal> {
    let count = t.matches("{id}").count();
    if count != 1 {
        return Err(InsertRefusal::IdPlaceholder(format!(
            "row template must contain exactly one {{id}} placeholder (found {count}); \
             a literal number is never accepted"
        )));
    }
    if t.contains(['\n', '\r']) {
        return Err(InsertRefusal::RowShape(
            "row template must be a single line".into(),
        ));
    }
    let row = t.trim_end();
    let at = row.find("{id}").expect("count checked");
    let first = row.find('|');
    let second = first.and_then(|f| row[f + 1..].find('|').map(|s| f + 1 + s));
    match (first, second) {
        (Some(f), Some(s)) if at > f && at < s => Ok(row.to_string()),
        (Some(_), Some(_)) => Err(InsertRefusal::IdPlaceholder(
            "{id} must lie inside the first cell of the row template".into(),
        )),
        _ => Err(InsertRefusal::RowShape(
            "row template must be a table row starting with '|' and a second '|' \
             after the first cell"
                .into(),
        )),
    }
}
pub fn plan_insert(
    content: &str,
    anchor: &str,
    class: IdClass,
    row_template: &str,
) -> Result<InsertPlan, InsertRefusal> {
    let template = validate_template(row_template)?;
    if anchor.is_empty() {
        return Err(InsertRefusal::AnchorNotFound);
    }
    let hits: Vec<usize> = content.match_indices(anchor).map(|(at, _)| at).collect();
    if hits.is_empty() {
        return Err(InsertRefusal::AnchorNotFound);
    }
    if hits.len() > 1 {
        let lines = hits
            .iter()
            .map(|at| 1 + content[..*at].matches('\n').count())
            .collect();
        return Err(InsertRefusal::AnchorMulti(lines));
    }
    let issued_id = format!("{}-{}", class.prefix(), next_number(content, class)?);
    let row = template.replacen("{id}", &issued_id, 1);
    let cell_ok = row.trim_start().starts_with('|')
        && first_cell_id(&row).is_some_and(|(c, d)| {
            c == class && canonical_digits(d) == issued_id[class.prefix().len() + 1..]
        });
    if !cell_ok {
        return Err(InsertRefusal::RowShape(format!(
            "first cell after substitution must be exactly {issued_id}"
        )));
    }
    let anchor_end = hits[0] + anchor.len();
    let (mut start, mut idx) = (0usize, 0usize);
    for seg in content.split_inclusive('\n') {
        let end = start + seg.len();
        if anchor_end <= end {
            let sep = if seg.ends_with("\r\n") {
                "\r\n"
            } else if seg.ends_with('\n') {
                "\n"
            } else {
                ""
            };
            let inserted = if sep.is_empty() {
                format!("\n{row}")
            } else {
                format!("{row}{sep}")
            };
            return Ok(InsertPlan {
                next: format!("{}{}{}", &content[..end], inserted, &content[end..]),
                issued_id,
                anchor_line: idx + 1,
            });
        }
        start = end;
        idx += 1;
    }
    // Недостижимо при непустом якоре (совпадение найдено выше).
    Ok(InsertPlan {
        next: format!("{content}\n{row}"),
        issued_id,
        anchor_line: idx,
    })
}
pub fn apply_insert(
    content: &str,
    anchor: &str,
    class: IdClass,
    row_template: &str,
    now: &str,
) -> Result<(String, InsertPlan, AppendFm), InsertRefusal> {
    let plan = plan_insert(content, anchor, class, row_template)?;
    let (stamped, fm) = fm_guard::stamp_lastmod(&plan.next, now);
    Ok((stamped, plan, fm))
}
pub fn outcome_of(before: &str, after: &str, plan: &InsertPlan, fm: AppendFm) -> InsertOutcome {
    InsertOutcome {
        issued_id: plan.issued_id.clone(),
        anchor_line: plan.anchor_line,
        bytes_before: before.len(),
        bytes_after: after.len(),
        lines_before: crate::docs_ids::line_count(before),
        lines_after: crate::docs_ids::line_count(after),
        hash_before: doc_hash40(before),
        hash_after: doc_hash40(after),
        fm,
    }
}
#[cfg(test)]
#[path = "docs_insert_tests.rs"]
mod docs_insert_tests;
