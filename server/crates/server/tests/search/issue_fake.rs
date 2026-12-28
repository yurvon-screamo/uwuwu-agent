//! Фейк IssueIndexSource с подсчётом вызовов (uwuwu#3297): метки фиксированы,
//! тела отдаются по номерам, журнал списков номеров доказывает кэш.

#![allow(dead_code)]

use std::sync::Mutex;

use uwuwu_usecase::{IssueDigest, IssueIndexSource, IssueStamp, UsecaseResult};

pub struct CountingIssues {
    pub stamps: Mutex<Vec<IssueStamp>>,
    pub bodies: Mutex<std::collections::HashMap<u64, IssueDigest>>,
    pub body_calls: Mutex<Vec<Vec<u64>>>,
}

#[async_trait::async_trait]
impl IssueIndexSource for CountingIssues {
    async fn recent_issue_stamps(&self, _limit: usize) -> UsecaseResult<Vec<IssueStamp>> {
        Ok(self.stamps.lock().expect("stamps").clone())
    }

    async fn recent_issues(
        &self,
        _limit: usize,
        numbers: &[u64],
    ) -> UsecaseResult<Vec<IssueDigest>> {
        self.body_calls
            .lock()
            .expect("calls")
            .push(numbers.to_vec());
        let bodies = self.bodies.lock().expect("bodies");
        Ok(numbers
            .iter()
            .filter_map(|n| bodies.get(n).cloned())
            .collect())
    }
}

impl CountingIssues {
    pub fn set_stamp(&self, number: u64, updated_at_us: i64) {
        let mut stamps = self.stamps.lock().expect("stamps");
        let entry = IssueStamp {
            number,
            updated_at_us,
        };
        match stamps.iter_mut().find(|s| s.number == number) {
            Some(s) => *s = entry,
            None => stamps.push(entry),
        }
    }

    pub fn set_body(&self, digest: IssueDigest) {
        self.bodies
            .lock()
            .expect("bodies")
            .insert(digest.number, digest);
    }

    pub fn calls(&self) -> Vec<Vec<u64>> {
        self.body_calls.lock().expect("calls").clone()
    }
}
pub fn task(number: u64, body: &str) -> IssueDigest {
    IssueDigest {
        number,
        title: format!("Задача {number}"),
        body: body.to_string(),
    }
}
