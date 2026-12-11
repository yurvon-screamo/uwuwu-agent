//! Вики: PostgreSQL-адаптер (прод), разовый импорт архива хаба и
//! append-математика (общая с memory-стендом).

pub(crate) mod append;
pub(crate) mod archive;
pub(crate) mod bootstrap;
mod postgres_wiki;

pub(crate) use append::append_to;
pub use postgres_wiki::PostgresWiki;
