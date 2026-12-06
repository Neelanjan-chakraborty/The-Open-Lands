//! SpacetimeDB mirror: an [`OutboxSink`] that forwards every outbox event to a
//! single reducer, `apply_outbox_event(topic, idempotency_key, payload_json)`,
//! over SpacetimeDB's HTTP API.
//!
//! PostgreSQL stays authoritative; the module treats the idempotency key as
//! the identity of an event (see `docs/SPACETIMEDB.md`). The sink is off
//! unless explicitly enabled. An event is acknowledged in the outbox only when
//! the reducer returned success, so a failure of any kind (network, timeout,
//! rejection) leaves it queued for a retry.

use std::time::Duration;

use serde_json::{Value, json};

use crate::OutboxSink;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpacetimeConfig {
    pub base_url: String,
    pub database: String,
    pub token: Option<String>,
}

impl SpacetimeConfig {
    /// `None` unless `SPACETIMEDB_ENABLED=true` and URL and database are set.
    #[must_use]
    pub fn from_env() -> Option<Self> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Option<Self> {
        if get("SPACETIMEDB_ENABLED").as_deref() != Some("true") {
            return None;
        }
        let base_url = get("SPACETIMEDB_URL")?.trim_end_matches('/').to_string();
        let database = get("SPACETIMEDB_DATABASE")?;
        (!base_url.is_empty() && !database.is_empty()).then(|| Self {
            base_url,
            database,
            token: get("SPACETIMEDB_TOKEN").filter(|token| !token.is_empty()),
        })
    }

    #[must_use]
    pub fn reducer_url(&self, reducer: &str) -> String {
        format!(
            "{}/v1/database/{}/call/{reducer}",
            self.base_url, self.database
        )
    }

    #[must_use]
    pub fn sql_url(&self) -> String {
        format!("{}/v1/database/{}/sql", self.base_url, self.database)
    }
}

/// HTTP to the SpacetimeDB server; injected so the mapping is testable and so
/// the binary decides timeouts.
pub trait Transport: Send + Sync {
    /// POST a JSON body (a reducer call). `Err` carries the server's message.
    fn post(&self, url: &str, bearer: Option<&str>, body: &Value) -> Result<(), String>;

    /// POST a SQL text and return the parsed JSON response.
    fn sql(&self, _url: &str, _bearer: Option<&str>, _query: &str) -> Result<Value, String> {
        Err("sql is not supported by this transport".into())
    }
}

/// A blocking HTTP transport with a hard timeout.
pub struct HttpTransport {
    agent: ureq::Agent,
}

impl HttpTransport {
    #[must_use]
    pub fn new(timeout: Duration) -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .build()
            .into();
        Self { agent }
    }
}

fn read_error(response: &mut ureq::http::Response<ureq::Body>) -> String {
    let status = response.status();
    let body = response.body_mut().read_to_string().unwrap_or_default();
    format!("{status}: {}", body.trim())
}

impl Transport for HttpTransport {
    fn post(&self, url: &str, bearer: Option<&str>, body: &Value) -> Result<(), String> {
        let mut request = self.agent.post(url);
        if let Some(token) = bearer {
            request = request.header("Authorization", &format!("Bearer {token}"));
        }
        let mut response = request
            .header("Content-Type", "application/json")
            .send(body.to_string())
            .map_err(|error| error.to_string())?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(read_error(&mut response))
        }
    }

    fn sql(&self, url: &str, bearer: Option<&str>, query: &str) -> Result<Value, String> {
        let mut request = self.agent.post(url);
        if let Some(token) = bearer {
            request = request.header("Authorization", &format!("Bearer {token}"));
        }
        let mut response = request.send(query).map_err(|error| error.to_string())?;
        if response.status().is_success() {
            response
                .body_mut()
                .read_json::<Value>()
                .map_err(|error| error.to_string())
        } else {
            Err(read_error(&mut response))
        }
    }
}

pub struct SpacetimeSink<T: Transport> {
    config: SpacetimeConfig,
    transport: T,
}

impl<T: Transport> SpacetimeSink<T> {
    pub fn new(config: SpacetimeConfig, transport: T) -> Self {
        Self { config, transport }
    }
}

/// A reducer's arguments are a positional JSON array.
#[must_use]
pub fn event_args(topic: &str, idempotency_key: &str, payload: &Value) -> Value {
    json!([topic, idempotency_key, payload.to_string()])
}

impl<T: Transport> OutboxSink for SpacetimeSink<T> {
    fn deliver(&self, topic: &str, idempotency_key: &str, payload: &Value) -> Result<(), String> {
        self.transport.post(
            &self.config.reducer_url("apply_outbox_event"),
            self.config.token.as_deref(),
            &event_args(topic, idempotency_key, payload),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct Recorder(Mutex<Vec<(String, Option<String>, Value)>>, bool);

    impl Transport for &Recorder {
        fn post(&self, url: &str, bearer: Option<&str>, body: &Value) -> Result<(), String> {
            if self.1 {
                return Err("503 unavailable".into());
            }
            self.0
                .lock()
                .unwrap()
                .push((url.into(), bearer.map(Into::into), body.clone()));
            Ok(())
        }
    }

    fn config() -> SpacetimeConfig {
        SpacetimeConfig {
            base_url: "http://stdb:3000".into(),
            database: "tol".into(),
            token: Some("secret".into()),
        }
    }

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key| {
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| (*v).to_string())
        }
    }

    #[test]
    fn disabled_unless_explicitly_enabled_and_complete() {
        assert!(SpacetimeConfig::from_lookup(env(&[])).is_none());
        let url = ("SPACETIMEDB_URL", "http://h:3000/");
        let db = ("SPACETIMEDB_DATABASE", "tol");
        assert!(
            SpacetimeConfig::from_lookup(env(&[url, db])).is_none(),
            "needs the flag"
        );
        let on = ("SPACETIMEDB_ENABLED", "true");
        assert!(
            SpacetimeConfig::from_lookup(env(&[on, url])).is_none(),
            "needs a database"
        );
        let configured = SpacetimeConfig::from_lookup(env(&[on, url, db])).unwrap();
        assert_eq!(configured.base_url, "http://h:3000");
        assert!(configured.token.is_none());
    }

    #[test]
    fn events_become_one_idempotent_reducer_call() {
        let recorder = Recorder::default();
        let sink = SpacetimeSink::new(config(), &recorder);
        sink.deliver("territory", "key-1", &json!({"tile": 7}))
            .unwrap();
        let calls = recorder.0.lock().unwrap();
        assert_eq!(
            calls[0].0,
            "http://stdb:3000/v1/database/tol/call/apply_outbox_event"
        );
        assert_eq!(calls[0].1.as_deref(), Some("secret"));
        assert_eq!(calls[0].2, json!(["territory", "key-1", "{\"tile\":7}"]));
    }

    #[test]
    fn a_failing_server_surfaces_as_a_retry() {
        let recorder = Recorder(Mutex::default(), true);
        let sink = SpacetimeSink::new(config(), &recorder);
        assert!(sink.deliver("t", "k", &json!({})).is_err());
    }
}
