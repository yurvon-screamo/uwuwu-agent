//! Сессии и login-nonce (#1814): всё с TTL и эвикцией.
//! Неаутентифицированный рост памяти закрыт: nonce чистятся по TTL,
//! сверх капа вытесняется старейший; сессии — idle/absolute TTL.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

/// Строка сессии владельца: CSRF формы, one-shot одобрения, метки.
pub struct SessionRow {
    pub csrf: Option<String>,
    pub approvals: Vec<(String, bool)>,
    pub active_ms: u64,
    pub created_ms: u64,
}

/// Сессия живёт сутки бездействия, максимум неделю с создания.
pub const SESSION_IDLE_MS: u64 = 24 * 60 * 60 * 1000;
pub const SESSION_ABS_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// Nonce формы логина: 10 минут и кап — вытеснение старейшего.
pub const NONCE_TTL_MS: u64 = 10 * 60 * 1000;
pub const NONCE_CAP: usize = 4096;

pub struct Sessions {
    map: Mutex<HashMap<String, SessionRow>>,
    nonces: Mutex<BTreeMap<(u64, String), ()>>,
}

impl Sessions {
    pub fn new() -> Self {
        Self {
            map: Mutex::new(HashMap::new()),
            nonces: Mutex::new(BTreeMap::new()),
        }
    }

    /// Эвикция: вызывается на каждом OAuth-запросе (middleware).
    pub fn purge(&self, now_ms: u64) {
        if let Ok(mut map) = self.map.lock() {
            map.retain(|_, row| {
                now_ms.saturating_sub(row.active_ms) <= SESSION_IDLE_MS
                    && now_ms.saturating_sub(row.created_ms) <= SESSION_ABS_MS
            });
        }
        if let Ok(mut nonces) = self.nonces.lock() {
            nonces.retain(|(exp, _), _| *exp > now_ms);
            while nonces.len() > NONCE_CAP {
                nonces.pop_first();
            }
        }
    }

    /// Выдать nonce; сверх капа вытесняется старейший (юзер переоткроет).
    pub fn issue_nonce(&self, now_ms: u64) -> String {
        let nonce = uuid::Uuid::new_v4().to_string();
        if let Ok(mut nonces) = self.nonces.lock() {
            nonces.retain(|(exp, _), _| *exp > now_ms);
            while nonces.len() >= NONCE_CAP {
                nonces.pop_first();
            }
            nonces.insert((now_ms.saturating_add(NONCE_TTL_MS), nonce.clone()), ());
        }
        nonce
    }

    /// Снять nonce (одноразовый); протухший — отказ.
    pub fn take_nonce(&self, nonce: &str, now_ms: u64) -> bool {
        let Ok(mut nonces) = self.nonces.lock() else {
            return false;
        };
        let key = nonces
            .iter()
            .find(|((_, n), _)| n == nonce)
            .map(|(k, _)| k.clone());
        match key {
            Some(k) if k.0 >= now_ms => {
                nonces.remove(&k);
                true
            }
            _ => false,
        }
    }

    pub fn with_map<T>(&self, f: impl FnOnce(&mut HashMap<String, SessionRow>) -> T) -> T {
        let mut map = self.map.lock().expect("oauth session lock");
        f(&mut map)
    }
}

impl Default for Sessions {
    fn default() -> Self {
        Self::new()
    }
}
