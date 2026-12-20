//! Захват tracing-событий для пина лога исхода пробы (#2709):
//! слой кладёт уровень и поля каждого события. Вынесено из
//! `outcome_log_tests.rs` под лимит 200 строк; образец —
//! `BlindShrinkCapture` (`tasks/write_tests.rs`). Детерминизм
//! держится на глобальном роутере `.init_array`
//! (`pipeline/degraded_list_support.rs`): `Interest::always` до
//! старта тестовых потоков, иначе первый заход потока без
//! диспетчера на callsite фиксирует `Interest::never`.

use std::sync::{Arc, Mutex};

#[derive(Default, Clone)]
pub(crate) struct OutcomeCapture(pub(crate) Arc<Mutex<Vec<Captured>>>);

#[derive(Debug, Clone)]
pub(crate) struct Captured {
    pub(crate) level: String,
    fields: Vec<(String, String)>,
}

impl Captured {
    pub(crate) fn field(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// Строковое поле как есть: событие пишет строки через
    /// `record_str`, debug-формы у полей нет.
    pub(crate) fn field_norm(&self, name: &str) -> Option<String> {
        self.field(name).map(str::to_string)
    }
}

struct OutcomeVisitor<'a>(&'a mut Vec<(String, String)>);

impl tracing::field::Visit for OutcomeVisitor<'_> {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.0.push((field.name().to_string(), value.to_string()));
    }
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0
            .push((field.name().to_string(), format!("{value:?}")));
    }
    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        self.0.push((field.name().to_string(), value.to_string()));
    }
    fn record_i64(&mut self, field: &tracing::field::Field, value: i64) {
        self.0.push((field.name().to_string(), value.to_string()));
    }
    fn record_bool(&mut self, field: &tracing::field::Field, value: bool) {
        self.0.push((field.name().to_string(), value.to_string()));
    }
    fn record_f64(&mut self, field: &tracing::field::Field, value: f64) {
        self.0.push((field.name().to_string(), value.to_string()));
    }
}

impl<S> tracing_subscriber::layer::Layer<S> for OutcomeCapture
where
    S: tracing::Subscriber + for<'lookup> tracing_subscriber::registry::LookupSpan<'lookup>,
{
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut fields = Vec::new();
        event.record(&mut OutcomeVisitor(&mut fields));
        self.0.lock().expect("захват исхода пробы").push(Captured {
            level: event.metadata().level().to_string(),
            fields,
        });
    }
}
