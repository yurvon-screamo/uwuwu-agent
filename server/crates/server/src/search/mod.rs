//! Поиск: эмбеддинги локальной Ollama embeddinggemma-2 (#1687) и
//! PostgreSQL/pgvector-бэкенд (uwuwu#2216): HNSW + tsvector GIN в
//! search_chunks, инкремент по doc_hash в search_meta.

mod pg_backend;
mod pg_issue_cache;
mod pg_reindex;
pub(crate) mod pg_state;
mod semantic;

pub use pg_backend::PgSemanticBackend;
pub use semantic::{embed_model, Embedder, OllamaEmbeddings};

/// Документов за один тик semantic-sync: емкостный гард, а не квотный
/// (#1363 → #1687). Лимита по времени нет — тик идёт до завершения (#1730);
/// остальные сайдкары ограничены `[pipeline] sidecar_timeout_ms`.
/// Значение — из `[search] semantic_sync_budget` config.toml (uwuwu#1726).
pub fn semantic_sync_budget() -> usize {
    uwuwu_usecase::runtime_values::semantic_sync_budget()
}
