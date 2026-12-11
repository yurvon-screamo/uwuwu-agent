//! GitHub Git Data писатель ассетов ботов (uwuwu#2216): blob -> tree ->
//! commit -> ref ff-only. Переехал из wiki/gitwiki.rs одним методом
//! commit_bytes: вики теперь в PostgreSQL, git-писатель остался только
//! у медиа-канала ботов (docs/bot/…). Если строка #2278 сносит ботов
//! раньше мерджа этой задачи, модуль умирает вместе с ними.

use serde_json::{json, Value};
use uwuwu_usecase::{UsecaseError, UsecaseResult};

pub struct GitWriter {
    repo: String,
    branch: String,
    token: String,
    http: reqwest::Client,
}

impl GitWriter {
    pub fn new(repo: String, branch: String, token: String) -> Self {
        Self {
            repo,
            branch,
            token,
            http: reqwest::Client::builder()
                .user_agent(concat!("uwuwu-server/", env!("CARGO_PKG_VERSION")))
                .build()
                .expect("reqwest client"),
        }
    }

    async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> UsecaseResult<(reqwest::StatusCode, Value)> {
        let mut req = self
            .http
            .request(method, format!("https://api.github.com{path}"))
            .bearer_auth(&self.token)
            .header("Accept", "application/vnd.github+json");
        if let Some(b) = body {
            req = req.json(&b);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| UsecaseError::Board(format!("gitwriter transport {path}: {e}")))?;
        let status = resp.status();
        let headers = resp.headers().clone();
        let text = resp
            .text()
            .await
            .map_err(|e| UsecaseError::Board(format!("gitwriter body {path}: {e}")))?;
        if let Some(fail) = crate::gherr::classify(status, &headers) {
            return Err(Self::err(format!("{path}: {fail}")));
        }
        let value = if text.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::Null)
        };
        Ok((status, value))
    }

    fn err(msg: String) -> UsecaseError {
        UsecaseError::Board(format!("gitwriter: {msg}"))
    }

    /// Коммит бинарного файла (ассеты ботов, #1171): blob — base64.
    pub async fn commit_bytes(
        &self,
        path: &str,
        content: &[u8],
        message: &str,
    ) -> UsecaseResult<()> {
        let (_, blob) = self
            .call(
                reqwest::Method::POST,
                &format!("/repos/{}/git/blobs", self.repo),
                Some(json!({
                    "content": base64_encode(content),
                    "encoding": "base64"
                })),
            )
            .await?;
        let blob_sha = blob["sha"].as_str().unwrap_or_default().to_string();
        let entry = json!({ "path": path, "mode": "100644", "type": "blob", "sha": blob_sha });
        self.commit_tree(json!([entry]), message).await?;
        Ok(())
    }

    /// ref -> commit -> base tree -> новый tree -> commit -> ff update_ref.
    async fn commit_tree(&self, tree: Value, message: &str) -> UsecaseResult<String> {
        let (_, head) = self
            .call(
                reqwest::Method::GET,
                &format!("/repos/{}/git/ref/heads/{}", self.repo, self.branch),
                None,
            )
            .await?;
        let head_sha = head["object"]["sha"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if head_sha.is_empty() {
            return Err(Self::err(format!("no ref heads/{}", self.branch)));
        }
        let (_, commit) = self
            .call(
                reqwest::Method::GET,
                &format!("/repos/{}/git/commits/{head_sha}", self.repo),
                None,
            )
            .await?;
        let base_tree = commit["tree"]["sha"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let (_, tree_resp) = self
            .call(
                reqwest::Method::POST,
                &format!("/repos/{}/git/trees", self.repo),
                Some(json!({ "base_tree": base_tree, "tree": tree })),
            )
            .await?;
        let tree_sha = tree_resp["sha"].as_str().unwrap_or_default().to_string();
        let (_, new_commit) = self
            .call(
                reqwest::Method::POST,
                &format!("/repos/{}/git/commits", self.repo),
                Some(json!({ "message": message, "tree": tree_sha, "parents": [head_sha] })),
            )
            .await?;
        let new_sha = new_commit["sha"].as_str().unwrap_or_default().to_string();
        let (status, resp) = self
            .call(
                reqwest::Method::PATCH,
                &format!("/repos/{}/git/refs/heads/{}", self.repo, self.branch),
                Some(json!({ "sha": new_sha })),
            )
            .await?;
        let fast_forward =
            status.is_success() && resp["object"]["sha"].as_str() == Some(new_sha.as_str());
        if !fast_forward {
            return Err(UsecaseError::RaceRef(format!(
                "gitwriter: update_ref not fast-forward (HTTP {status}) — a competing commit"
            )));
        }
        Ok(new_sha)
    }
}

/// Стандартный base64-энкодер с паддингом (#1171).
pub fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_known_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"a"), "YQ==");
        assert_eq!(base64_encode(b"ab"), "YWI=");
        assert_eq!(base64_encode(b"abc"), "YWJj");
        assert_eq!(base64_encode(&[255, 7, 128, 64, 13]), "/weAQA0=");
    }
}
