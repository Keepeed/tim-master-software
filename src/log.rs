//! Logger simples: a GUI manda as mensagens para o painel de log por um canal;
//! a linha de comando imprime no console.

use std::sync::Arc;

#[derive(Clone)]
pub struct Logger(Arc<dyn Fn(String) + Send + Sync>);

impl Logger {
    pub fn new(f: impl Fn(String) + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }

    pub fn stdout() -> Self {
        Self::new(|m| println!("{m}"))
    }

    pub fn silent() -> Self {
        Self::new(|_| {})
    }

    pub fn log(&self, msg: impl Into<String>) {
        (self.0)(msg.into())
    }
}
