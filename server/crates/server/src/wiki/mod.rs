//! Вики: PostgreSQL-адаптер (прод) и append-математика (общая с memory-стендом).

pub(crate) mod append;
mod postgres_wiki;

pub(crate) use append::append_to;
pub use postgres_wiki::PostgresWiki;
