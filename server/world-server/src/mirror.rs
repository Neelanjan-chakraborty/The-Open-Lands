//! Reconciliation between PostgreSQL (authoritative) and the SpacetimeDB
//! mirror. The two databases cannot share a transaction, so agreement is
//! established by comparison: every mirrored entity has a canonical row in a
//! `mirror_<entity>` view; the module keeps `(version, digest)` per entity.
//!
//! A run finds rows that are missing, extra or different, outbox events that
//! PostgreSQL considers delivered but the mirror never applied, and events
//! stuck in retry. With repair enabled it resends state *at the snapshot
//! version*, which the module ignores if it already holds anything newer, so a
//! repair can never overwrite newer state. Every finding and repair is written
//! to `sync_audit`; progress is checkpointed in `sync_checkpoint`.

use std::collections::{BTreeMap, HashMap};

use chrono::Utc;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{SpacetimeConfig, Transport, WorldService, event_args};

pub const ENTITIES: [&str; 11] = [
    "player",
    "settlement",
    "tile",
    "province",
    "kingdom",
    "member",
    "alliance",
    "building",
    "army",
    "resource",
    "grant",
];

/// Events retried this many times without success are reported as stuck.
const STUCK_ATTEMPTS: i32 = 8;

/// Canonical JSON (sorted keys) so both databases hash the same text.
#[must_use]
pub fn canonical(value: &Value) -> String {
    fn walk(value: &Value, out: &mut String) {
        match value {
            Value::Object(map) => {
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                out.push('{');
                for (i, key) in keys.into_iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&Value::String(key.clone()).to_string());
                    out.push(':');
                    walk(&map[key], out);
                }
                out.push('}');
            }
            Value::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    walk(item, out);
                }
                out.push(']');
            }
            other => out.push_str(&other.to_string()),
        }
    }
    let mut out = String::new();
    walk(value, &mut out);
    out
}

#[must_use]
pub fn digest(value: &Value) -> String {
    hex::encode(Sha256::digest(canonical(value).as_bytes()))
}

/// Calls and queries against one SpacetimeDB database.
pub struct Mirror<T: Transport> {
    config: SpacetimeConfig,
    transport: T,
}

impl<T: Transport> Mirror<T> {
    pub fn new(config: SpacetimeConfig, transport: T) -> Self {
        Self { config, transport }
    }

    /// Deliver one event exactly as the outbox sink would.
    pub fn deliver(&self, topic: &str, key: &str, payload: &Value) -> Result<(), String> {
        self.transport.post(
            &self.config.reducer_url("apply_outbox_event"),
            self.config.token.as_deref(),
            &event_args(topic, key, payload),
        )
    }

    /// Run one SQL query and return its rows.
    pub fn query(&self, sql: &str) -> Result<Vec<Vec<Value>>, String> {
        let response =
            self.transport
                .sql(&self.config.sql_url(), self.config.token.as_deref(), sql)?;
        let rows = response
            .get(0)
            .and_then(|set| set.get("rows"))
            .and_then(Value::as_array)
            .ok_or("unexpected SQL response")?;
        Ok(rows
            .iter()
            .map(|row| row.as_array().cloned().unwrap_or_default())
            .collect())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Discrepancy {
    pub entity: String,
    pub id: Option<String>,
    pub kind: &'static str,
    pub detail: Value,
}

#[derive(Debug, Clone, Default)]
pub struct MirrorReport {
    pub run_id: Uuid,
    pub discrepancies: Vec<Discrepancy>,
    pub repaired: usize,
    pub repair_failed: usize,
    pub rows_postgres: BTreeMap<String, i64>,
    pub rows_mirror: BTreeMap<String, i64>,
}

impl MirrorReport {
    #[must_use]
    pub fn of_kind(&self, kind: &str) -> Vec<&Discrepancy> {
        self.discrepancies
            .iter()
            .filter(|d| d.kind == kind)
            .collect()
    }
}

#[derive(Debug, Clone)]
struct MirrorRow {
    version_us: i64,
    digest: String,
    deleted: bool,
}

macro_rules! entity_rows {
    ($($entity:literal),*) => {
        fn entity_query(entity: &str) -> Option<&'static str> {
            match entity {
                $($entity => Some(concat!(
                    "SELECT id, data FROM mirror_", $entity, " WHERE world_id = $1 ORDER BY id"
                )),)*
                _ => None,
            }
        }
    };
}
entity_rows!(
    "player",
    "settlement",
    "tile",
    "province",
    "kingdom",
    "member",
    "alliance",
    "building",
    "army",
    "resource",
    "grant"
);

fn sql_text(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

impl WorldService {
    async fn db_micros(&self) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp()) * 1000000)::bigint")
            .fetch_one(self.pool())
            .await
    }

    async fn audit(
        &self,
        run: Uuid,
        entity: &str,
        id: Option<&str>,
        kind: &str,
        detail: &Value,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO sync_audit (world_id, run_id, at, entity, entity_id, kind, detail) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(self.record().id)
        .bind(run)
        .bind(Utc::now())
        .bind(entity)
        .bind(id)
        .bind(kind)
        .bind(detail)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Compare PostgreSQL with the mirror; optionally repair what differs.
    pub async fn reconcile_mirror<T: Transport>(
        &self,
        mirror: &Mirror<T>,
        repair: bool,
    ) -> Result<MirrorReport, ReconcileError> {
        let run = Uuid::new_v4();
        let mut report = MirrorReport {
            run_id: run,
            ..MirrorReport::default()
        };

        let mut held: HashMap<(String, String), MirrorRow> = HashMap::new();
        for row in
            mirror.query("SELECT entity, id, version_us, digest, deleted FROM entity_version")?
        {
            if let [entity, id, version, digest, deleted] = row.as_slice() {
                held.insert(
                    (
                        entity.as_str().unwrap_or_default().to_string(),
                        id.as_str().unwrap_or_default().to_string(),
                    ),
                    MirrorRow {
                        version_us: version.as_i64().unwrap_or_default(),
                        digest: digest.as_str().unwrap_or_default().to_string(),
                        deleted: deleted.as_bool().unwrap_or_default(),
                    },
                );
            }
        }

        for entity in ENTITIES {
            let snapshot = self.db_micros().await?;
            let sql = entity_query(entity).ok_or(ReconcileError::Entity)?;
            let rows: Vec<(String, Value)> = sqlx::query_as(sql)
                .bind(self.record().id)
                .fetch_all(self.pool())
                .await?;
            report.rows_postgres.insert(
                entity.to_string(),
                i64::try_from(rows.len()).unwrap_or(i64::MAX),
            );
            let mirror_live = held
                .iter()
                .filter(|((e, _), row)| e == entity && !row.deleted)
                .count();
            report.rows_mirror.insert(
                entity.to_string(),
                i64::try_from(mirror_live).unwrap_or(i64::MAX),
            );

            let mut seen = std::collections::HashSet::new();
            let mut found = Vec::new();
            for (id, data) in &rows {
                seen.insert(id.clone());
                let wanted = digest(data);
                match held.get(&(entity.to_string(), id.clone())) {
                    Some(row) if !row.deleted && row.digest == wanted => {}
                    // Resources have no trigger: drift is expected and is
                    // what the periodic snapshot is for.
                    Some(row) if entity == "resource" && row.version_us <= snapshot => {
                        found.push((
                            "resource_drift",
                            id.clone(),
                            data.clone(),
                            json!({"mirror_version": row.version_us}),
                        ));
                    }
                    None => found.push((
                        "missing_in_mirror",
                        id.clone(),
                        data.clone(),
                        json!({"digest": wanted}),
                    )),
                    Some(row) if row.deleted => found.push((
                        "missing_in_mirror",
                        id.clone(),
                        data.clone(),
                        json!({"digest": wanted, "mirror": "tombstone", "mirror_version": row.version_us}),
                    )),
                    Some(row) if row.version_us > snapshot => found.push((
                        "mirror_newer",
                        id.clone(),
                        data.clone(),
                        json!({"mirror_version": row.version_us, "snapshot": snapshot}),
                    )),
                    Some(row) => found.push((
                        "digest_mismatch",
                        id.clone(),
                        data.clone(),
                        json!({"postgres": wanted, "mirror": row.digest, "mirror_version": row.version_us}),
                    )),
                }
            }
            let extras: Vec<(String, MirrorRow)> = held
                .iter()
                .filter(|((e, id), row)| e == entity && !row.deleted && !seen.contains(id))
                .map(|((_, id), row)| (id.clone(), row.clone()))
                .collect();

            let mut counted = 0_i32;
            for (kind, id, data, detail) in found {
                let counts = kind != "resource_drift";
                if counts {
                    counted += 1;
                    self.audit(run, entity, Some(&id), kind, &detail).await?;
                    report.discrepancies.push(Discrepancy {
                        entity: entity.to_string(),
                        id: Some(id.clone()),
                        kind: match kind {
                            "missing_in_mirror" => "missing_in_mirror",
                            "mirror_newer" => "mirror_newer",
                            _ => "digest_mismatch",
                        },
                        detail: detail.clone(),
                    });
                }
                if repair && kind != "mirror_newer" {
                    let payload = json!({"entity": entity, "op": "upsert", "id": id,
                        "version": snapshot, "data": data});
                    let key = format!("repair:{run}:{entity}:{id}");
                    match mirror.deliver(&format!("state.{entity}"), &key, &payload) {
                        Ok(()) => {
                            report.repaired += 1;
                            if counts {
                                self.audit(
                                    run,
                                    entity,
                                    Some(&id),
                                    "repaired",
                                    &json!({"from": kind}),
                                )
                                .await?;
                            }
                        }
                        Err(error) => {
                            report.repair_failed += 1;
                            self.audit(
                                run,
                                entity,
                                Some(&id),
                                "repair_failed",
                                &json!({"error": error}),
                            )
                            .await?;
                        }
                    }
                }
            }
            for (id, row) in extras {
                let newer = row.version_us > snapshot;
                let kind = if newer {
                    "mirror_newer"
                } else {
                    "extra_in_mirror"
                };
                counted += 1;
                let detail = json!({"mirror_version": row.version_us, "snapshot": snapshot});
                self.audit(run, entity, Some(&id), kind, &detail).await?;
                report.discrepancies.push(Discrepancy {
                    entity: entity.to_string(),
                    id: Some(id.clone()),
                    kind,
                    detail,
                });
                if repair && !newer {
                    let payload = json!({"entity": entity, "op": "delete", "id": id,
                        "version": snapshot, "data": null});
                    let key = format!("repair:{run}:{entity}:{id}:delete");
                    match mirror.deliver(&format!("state.{entity}"), &key, &payload) {
                        Ok(()) => {
                            report.repaired += 1;
                            self.audit(run, entity, Some(&id), "repaired", &json!({"from": kind}))
                                .await?;
                        }
                        Err(error) => {
                            report.repair_failed += 1;
                            self.audit(
                                run,
                                entity,
                                Some(&id),
                                "repair_failed",
                                &json!({"error": error}),
                            )
                            .await?;
                        }
                    }
                }
            }

            sqlx::query(
                "INSERT INTO sync_checkpoint (world_id, entity, last_run_at, rows_postgres, rows_mirror, discrepancies) \
                 VALUES ($1, $2, $3, $4, $5, $6) \
                 ON CONFLICT (world_id, entity) DO UPDATE SET last_run_at = EXCLUDED.last_run_at, \
                   rows_postgres = EXCLUDED.rows_postgres, rows_mirror = EXCLUDED.rows_mirror, \
                   discrepancies = EXCLUDED.discrepancies",
            )
            .bind(self.record().id)
            .bind(entity)
            .bind(Utc::now())
            .bind(report.rows_postgres[entity])
            .bind(report.rows_mirror[entity])
            .bind(counted)
            .execute(self.pool())
            .await?;
        }

        self.verify_outbox(mirror, repair, &mut report).await?;
        self.audit(
            run,
            "*",
            None,
            "run_summary",
            &json!({
                "discrepancies": report.discrepancies.len(),
                "repaired": report.repaired,
                "repair_failed": report.repair_failed,
                "repair_enabled": repair,
            }),
        )
        .await?;
        Ok(report)
    }

    /// Events PostgreSQL marked delivered must exist in the mirror's applied
    /// log; the checkpoint remembers how far that has been verified.
    async fn verify_outbox<T: Transport>(
        &self,
        mirror: &Mirror<T>,
        repair: bool,
        report: &mut MirrorReport,
    ) -> Result<(), ReconcileError> {
        let run = report.run_id;
        let after: i64 = sqlx::query_scalar(
            "SELECT COALESCE((SELECT last_outbox_id FROM sync_checkpoint WHERE world_id = $1 AND entity = '_outbox'), 0)",
        )
        .bind(self.record().id)
        .fetch_one(self.pool())
        .await?;
        let delivered: Vec<(i64, String, String, Value)> = sqlx::query_as(
            "SELECT id, topic, idempotency_key, payload FROM outbox \
             WHERE world_id = $1 AND delivered_at IS NOT NULL AND id > $2 ORDER BY id LIMIT 1000",
        )
        .bind(self.record().id)
        .bind(after)
        .fetch_all(self.pool())
        .await?;

        let mut applied = std::collections::HashSet::new();
        for chunk in delivered.chunks(40) {
            let list = chunk
                .iter()
                .map(|(_, _, key, _)| format!("key = {}", sql_text(key)))
                .collect::<Vec<_>>()
                .join(" OR ");
            // (SpacetimeDB SQL has no IN list.)
            for row in mirror.query(&format!("SELECT key FROM applied_event WHERE {list}"))? {
                if let Some(key) = row.first().and_then(Value::as_str) {
                    applied.insert(key.to_string());
                }
            }
        }
        let mut verified_to = after;
        let mut blocked = false;
        for (id, topic, key, payload) in &delivered {
            if applied.contains(key) {
                if !blocked {
                    verified_to = *id;
                }
                continue;
            }
            let detail = json!({"outbox_id": id, "topic": topic});
            self.audit(run, "outbox", Some(key), "undelivered_event", &detail)
                .await?;
            report.discrepancies.push(Discrepancy {
                entity: "outbox".into(),
                id: Some(key.clone()),
                kind: "undelivered_event",
                detail,
            });
            if repair {
                match mirror.deliver(topic, key, payload) {
                    Ok(()) => {
                        report.repaired += 1;
                        self.audit(
                            run,
                            "outbox",
                            Some(key),
                            "repaired",
                            &json!({"redelivered": true}),
                        )
                        .await?;
                        if !blocked {
                            verified_to = *id;
                        }
                        continue;
                    }
                    Err(error) => {
                        report.repair_failed += 1;
                        self.audit(
                            run,
                            "outbox",
                            Some(key),
                            "repair_failed",
                            &json!({"error": error}),
                        )
                        .await?;
                    }
                }
            }
            blocked = true;
        }
        sqlx::query(
            "INSERT INTO sync_checkpoint (world_id, entity, last_run_at, last_outbox_id, rows_postgres, rows_mirror, discrepancies) \
             VALUES ($1, '_outbox', $2, $3, $4, $4, 0) \
             ON CONFLICT (world_id, entity) DO UPDATE SET last_run_at = EXCLUDED.last_run_at, \
               last_outbox_id = EXCLUDED.last_outbox_id",
        )
        .bind(self.record().id)
        .bind(Utc::now())
        .bind(verified_to)
        .bind(i64::try_from(delivered.len()).unwrap_or(i64::MAX))
        .execute(self.pool())
        .await?;

        let stuck: Vec<(i64, String, i32)> = sqlx::query_as(
            "SELECT id, idempotency_key, attempts FROM outbox \
             WHERE world_id = $1 AND delivered_at IS NULL AND attempts >= $2 ORDER BY id LIMIT 100",
        )
        .bind(self.record().id)
        .bind(STUCK_ATTEMPTS)
        .fetch_all(self.pool())
        .await?;
        for (id, key, attempts) in stuck {
            let detail = json!({"outbox_id": id, "attempts": attempts});
            self.audit(run, "outbox", Some(&key), "stuck_event", &detail)
                .await?;
            report.discrepancies.push(Discrepancy {
                entity: "outbox".into(),
                id: Some(key),
                kind: "stuck_event",
                detail,
            });
        }
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ReconcileError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("mirror error: {0}")]
    Mirror(String),
    #[error("unknown entity")]
    Entity,
}

impl From<String> for ReconcileError {
    fn from(message: String) -> Self {
        Self::Mirror(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every chronicle kind the game can write must be accepted by the module,
    /// or its outbox events would be rejected forever.
    #[test]
    fn the_module_accepts_every_chronicle_kind() {
        let chronicle = include_str!("chronicle.rs");
        let module = include_str!("../../../spacetime/tol-mirror/src/lib.rs");
        let kinds: Vec<&str> = chronicle
            .lines()
            .filter_map(|line| {
                let line = line.trim_start();
                let rest = line.strip_prefix('"')?;
                let (kind, tail) = rest.split_once('"')?;
                tail.trim_start().starts_with("=>").then_some(kind)
            })
            .collect();
        assert!(kinds.len() > 20, "found the narrative arms: {kinds:?}");
        for kind in kinds {
            assert!(
                module.contains(&format!("\"{kind}\"")),
                "the SpacetimeDB module does not accept chronicle kind `{kind}`"
            );
        }
    }

    #[test]
    fn digests_ignore_key_order_and_spacing() {
        let a = json!({"b": 1, "a": {"y": null, "x": [1, 2]}});
        let b: Value = serde_json::from_str(r#"{ "a": {"x":[1,2], "y":null}, "b": 1 }"#).unwrap();
        assert_eq!(digest(&a), digest(&b));
        assert_ne!(
            digest(&a),
            digest(&json!({"b": 2, "a": {"y": null, "x": [1, 2]}}))
        );
    }
}
