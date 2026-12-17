//! Minimal Chrome DevTools Protocol client over a single websocket (flat sessions).

use serde_json::{json, Value};
use std::collections::VecDeque;
use std::net::TcpStream;
use std::time::{Duration, Instant};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

pub struct Cdp {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    next_id: u64,
    pub events: VecDeque<Value>,
}

impl Cdp {
    pub fn connect(url: &str) -> Result<Self, String> {
        let (ws, _) = tungstenite::connect(url).map_err(|e| format!("CDP: {e}"))?;
        if let MaybeTlsStream::Plain(s) = ws.get_ref() {
            let _ = s.set_read_timeout(Some(Duration::from_millis(200)));
            let _ = s.set_nodelay(true);
        }
        Ok(Self { ws, next_id: 0, events: VecDeque::new() })
    }

    fn read_one(&mut self) -> Result<Option<Value>, String> {
        match self.ws.read() {
            Ok(Message::Text(t)) => Ok(serde_json::from_str(&t).ok()),
            Ok(_) => Ok(None),
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) =>
            {
                Ok(None)
            }
            Err(e) => Err(format!("Conexão com o navegador perdida: {e}")),
        }
    }

    fn stash(&mut self, v: Value) {
        if v.get("method").is_some() {
            self.events.push_back(v);
            if self.events.len() > 4000 {
                self.events.pop_front();
            }
        }
    }

    pub fn call(&mut self, session: Option<&str>, method: &str, params: Value) -> Result<Value, String> {
        self.call_t(session, method, params, Duration::from_secs(30))
    }

    pub fn call_t(
        &mut self,
        session: Option<&str>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let mut msg = json!({ "id": id, "method": method, "params": params });
        if let Some(s) = session {
            msg["sessionId"] = json!(s);
        }
        self.ws
            .send(Message::Text(msg.to_string().into()))
            .map_err(|e| format!("CDP envio: {e}"))?;
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let Some(v) = self.read_one()? else { continue };
            if v.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(err) = v.get("error") {
                    return Err(format!("{method}: {}", err["message"].as_str().unwrap_or("erro")));
                }
                return Ok(v.get("result").cloned().unwrap_or(Value::Null));
            }
            self.stash(v);
        }
        Err(format!("Tempo esgotado aguardando {method}"))
    }

    /// Reads incoming events for up to `dur`.
    pub fn pump(&mut self, dur: Duration) -> Result<(), String> {
        let deadline = Instant::now() + dur;
        while Instant::now() < deadline {
            if let Some(v) = self.read_one()? {
                self.stash(v);
            }
        }
        Ok(())
    }
}
