//! At-least-once delivery of the outbox to external mirrors.
//!
//! The sink is a seam: today it logs; a SpacetimeDB mirror (or any other
//! consumer) implements [`OutboxSink`] without touching the ownership rules.
//! Consumers must treat the idempotency key as the identity of an event.

use chrono::TimeDelta;
use serde_json::Value;

use crate::WorldService;

pub trait OutboxSink: Send + Sync {
    /// Deliver one event. Returning an error schedules a retry with backoff.
    fn deliver(&self, topic: &str, idempotency_key: &str, payload: &Value) -> Result<(), String>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct LogSink;

impl OutboxSink for LogSink {
    fn deliver(&self, topic: &str, idempotency_key: &str, _payload: &Value) -> Result<(), String> {
        tracing::info!(topic, idempotency_key, "outbox event delivered");
        Ok(())
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DispatchReport {
    pub delivered: usize,
    pub failed: usize,
}

impl WorldService {
    pub async fn dispatch_outbox(
        &self,
        sink: &dyn OutboxSink,
        limit: i64,
    ) -> Result<DispatchReport, sqlx::Error> {
        let now = self.now();
        let mut tx = self.pool().begin().await?;
        let rows: Vec<(i64, String, String, Value, i32)> = sqlx::query_as(
            "SELECT id, topic, idempotency_key, payload, attempts FROM outbox \
             WHERE world_id = $1 AND delivered_at IS NULL AND next_attempt_at <= $2 \
             ORDER BY id LIMIT $3 FOR UPDATE SKIP LOCKED",
        )
        .bind(self.record().id)
        .bind(now)
        .bind(limit)
        .fetch_all(&mut *tx)
        .await?;
        let mut report = DispatchReport::default();
        for (id, topic, key, payload, attempts) in rows {
            match sink.deliver(&topic, &key, &payload) {
                Ok(()) => {
                    sqlx::query("UPDATE outbox SET delivered_at = $2, attempts = attempts + 1 WHERE id = $1")
                        .bind(id)
                        .bind(now)
                        .execute(&mut *tx)
                        .await?;
                    report.delivered += 1;
                }
                Err(error) => {
                    tracing::warn!(topic, key, error, "outbox delivery failed; will retry");
                    let backoff = TimeDelta::seconds((5_i64 << attempts.clamp(0, 10)).min(3_600));
                    sqlx::query("UPDATE outbox SET attempts = attempts + 1, next_attempt_at = $2 WHERE id = $1")
                        .bind(id)
                        .bind(now + backoff)
                        .execute(&mut *tx)
                        .await?;
                    report.failed += 1;
                }
            }
        }
        tx.commit().await?;
        Ok(report)
    }
}
