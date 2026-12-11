//! Порт отправки Telegram-сообщений: только send_message — потребитель
//! сигнализации ([notify], сигналы тик-лупа). Бот-контур со своими
//! методами (long-poll, скачивание) сносится отдельным срезом (#2318).

use crate::error::UsecaseResult;
use async_trait::async_trait;

#[async_trait]
pub trait TelegramGateway: Send + Sync {
    async fn send_message(&self, chat_id: i64, text: &str) -> UsecaseResult<()>;
}
