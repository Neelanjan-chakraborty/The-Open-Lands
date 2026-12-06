//! The world's memory: an append-only chronicle plus the outbox that mirrors
//! every ownership change to external consumers.
//!
//! Both are written in the same transaction as the change they describe and
//! keyed by a deterministic event key, so replaying a transition can never
//! record it twice.

use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::{FromRow, Postgres, Transaction};
use tol_model::AxialCoord;
use uuid::Uuid;

use crate::WorldService;

const NAMESPACE: Uuid = Uuid::from_u128(0x6f70_656e_6c61_6e64_7300_0000_0000_0001);

#[derive(Debug, Clone, Default)]
pub(crate) struct Entry {
    pub kind: &'static str,
    /// Deterministic idempotency key, e.g. `siege:{id}:captured`.
    pub key: String,
    pub province: Option<i64>,
    pub tile: Option<AxialCoord>,
    pub actor: Option<Uuid>,
    pub actor_kingdom: Option<Uuid>,
    pub from: Option<Uuid>,
    pub from_kingdom: Option<Uuid>,
    pub to: Option<Uuid>,
    pub to_kingdom: Option<Uuid>,
    pub payload: Value,
    pub at: Option<DateTime<Utc>>,
}

impl WorldService {
    async fn player_name(
        tx: &mut Transaction<'static, Postgres>,
        id: Option<Uuid>,
    ) -> Result<String, sqlx::Error> {
        let Some(id) = id else {
            return Ok("unknown hands".to_string());
        };
        let name: Option<(String,)> =
            sqlx::query_as("SELECT display_name FROM players WHERE id = $1")
                .bind(id)
                .fetch_optional(&mut **tx)
                .await?;
        Ok(name.map_or_else(|| "a lost soul".to_string(), |(name,)| name))
    }

    async fn kingdom_name(
        tx: &mut Transaction<'static, Postgres>,
        id: Option<Uuid>,
    ) -> Result<Option<String>, sqlx::Error> {
        let Some(id) = id else {
            return Ok(None);
        };
        let name: Option<(String,)> = sqlx::query_as("SELECT name FROM kingdoms WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
        Ok(name.map(|(name,)| name))
    }

    /// Record a historical event and queue it for delivery. Returns `false`
    /// when the same event was already recorded.
    pub(crate) async fn chronicle(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        entry: Entry,
    ) -> Result<bool, sqlx::Error> {
        let at = entry.at.unwrap_or_else(|| self.now());
        let event_id = Uuid::new_v5(&NAMESPACE, entry.key.as_bytes());
        let actor = Self::player_name(tx, entry.actor).await?;
        let from = Self::player_name(tx, entry.from).await?;
        let to = Self::player_name(tx, entry.to).await?;
        let to_kingdom = Self::kingdom_name(tx, entry.to_kingdom.or(entry.actor_kingdom)).await?;
        let from_kingdom = Self::kingdom_name(tx, entry.from_kingdom).await?;
        let place = entry
            .tile
            .map_or_else(String::new, |tile| format!("({}, {})", tile.q, tile.r));
        let under = to_kingdom
            .as_ref()
            .map_or_else(String::new, |name| format!(" under the banner of {name}"));
        let narrative = match entry.kind {
            "homeland_founded" => format!("{to} founded a permanent homeland at {place}."),
            "territory_claimed" => format!("{to} claimed the frontier at {place}."),
            "territory_abandoned" => format!("{from} abandoned the frontier at {place}."),
            "war_declared" => format!("{actor} declared war on {to} !."),
            "war_ended" => format!("The war between {actor} and {to} came to an end."),
            "siege_started" => {
                format!("{actor} laid siege to the lands of {from} in the province of {place}.")
            }
            "occupation_started" => {
                format!("{actor} occupied the province of {place}, held by {from}.")
            }
            "homeland_occupied" => format!(
                "The homeland of {from} at {place} was occupied by {actor}; it remains theirs."
            ),
            "homeland_relieved" => format!(
                "The occupation of {from}'s homeland at {place} ended; the people returned to their hearths."
            ),
            "province_captured" => format!(
                "After a siege, the province of {place} passed from {from} to {to}{under}. \
                 The settlements remained standing under new administration."
            ),
            "province_liberated" => {
                format!("{actor} liberated the province of {place} from {from}.")
            }
            "siege_lifted" => format!("The siege of {from}'s province at {place} was lifted."),
            "governor_appointed" => {
                format!("{to} was appointed governor of the province at {place}.")
            }
            "kingdom_founded" => format!(
                "{actor} founded the kingdom of {}.",
                to_kingdom.clone().unwrap_or_default()
            ),
            "kingdom_joined" => {
                format!("{actor} joined {}.", to_kingdom.clone().unwrap_or_default())
            }
            "kingdom_left" => format!(
                "{actor} left {}; their homeland and people remain.",
                from_kingdom.clone().unwrap_or_default()
            ),
            "independence_declared" => format!(
                "{actor} declared independence from {}.",
                from_kingdom.clone().unwrap_or_default()
            ),
            "kingdom_collapsed" => format!(
                "The kingdom of {} collapsed. Its people kept their homes and went their own ways.",
                from_kingdom.clone().unwrap_or_default()
            ),
            "kingdom_succession" => format!(
                "{to} became ruler of {}.",
                to_kingdom.clone().unwrap_or_default()
            ),
            "province_ceded" => format!(
                "By treaty, the province of {place} was ceded; its settlements stayed standing under new administration{under}."
            ),
            "vassalage_sworn" => format!("{from_kingdom:?} bent the knee to {to_kingdom:?}."),
            "peace_signed" => format!("{actor} and {to} signed a peace."),
            "alliance_formed" => format!("{actor} and {to} sealed an alliance."),
            "alliance_ended" => format!("The alliance between {actor} and {to} ran its course."),
            "alliance_broken" => format!("{actor} broke their pact with {to}."),
            "reconciled" => {
                "The registrars repaired a discrepancy in the land records.".to_string()
            }
            other => other.to_string(),
        };

        let inserted = sqlx::query(
            r#"
            INSERT INTO chronicle
                (event_id, world_id, kind, province_id, q, r, actor_player_id, actor_kingdom_id,
                 from_player_id, from_kingdom_id, to_player_id, to_kingdom_id, payload,
                 narrative, occurred_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
            ON CONFLICT (event_id) DO NOTHING
            "#,
        )
        .bind(event_id)
        .bind(self.record().id)
        .bind(entry.kind)
        .bind(entry.province)
        .bind(entry.tile.map(|tile| tile.q))
        .bind(entry.tile.map(|tile| tile.r))
        .bind(entry.actor)
        .bind(entry.actor_kingdom)
        .bind(entry.from)
        .bind(entry.from_kingdom)
        .bind(entry.to)
        .bind(entry.to_kingdom)
        .bind(&entry.payload)
        .bind(&narrative)
        .bind(at)
        .execute(&mut **tx)
        .await?
        .rows_affected()
            == 1;

        if inserted {
            sqlx::query(
                "INSERT INTO outbox (world_id, topic, idempotency_key, payload, next_attempt_at) \
                 VALUES ($1, $2, $3, $4, $5) ON CONFLICT (idempotency_key) DO NOTHING",
            )
            .bind(self.record().id)
            .bind(entry.kind)
            .bind(&entry.key)
            .bind(json!({
                "event_id": event_id,
                "kind": entry.kind,
                "province_id": entry.province,
                "q": entry.tile.map(|tile| tile.q),
                "r": entry.tile.map(|tile| tile.r),
                "actor_player_id": entry.actor,
                "from_player_id": entry.from,
                "to_player_id": entry.to,
                "to_kingdom_id": entry.to_kingdom,
                "payload": entry.payload,
                "occurred_at": at,
            }))
            .bind(at)
            .execute(&mut **tx)
            .await?;
        }
        Ok(inserted)
    }

    /// The most recent chronicle entries, optionally filtered.
    pub async fn chronicle_entries(
        &self,
        player: Option<Uuid>,
        province: Option<(i32, i32)>,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<ChronicleRow>, sqlx::Error> {
        sqlx::query_as::<_, ChronicleRow>(
            "SELECT c.id, c.kind, c.q, c.r, c.actor_player_id, c.from_player_id, c.to_player_id, \
             c.narrative, c.occurred_at FROM chronicle c \
             LEFT JOIN provinces p ON p.id = c.province_id \
             WHERE c.world_id = $1 \
               AND ($2::uuid IS NULL OR c.actor_player_id = $2 OR c.from_player_id = $2 \
                    OR c.to_player_id = $2) \
               AND ($3::int IS NULL OR (p.center_q = $3 AND p.center_r = $4)) \
               AND ($5::bigint IS NULL OR c.id < $5) \
             ORDER BY c.id DESC LIMIT $6",
        )
        .bind(self.record().id)
        .bind(player)
        .bind(province.map(|(q, _)| q))
        .bind(province.map(|(_, r)| r))
        .bind(before)
        .bind(limit.clamp(1, 100))
        .fetch_all(self.pool())
        .await
    }
}

#[derive(Debug, Clone, FromRow)]
pub struct ChronicleRow {
    pub id: i64,
    pub kind: String,
    pub q: Option<i32>,
    pub r: Option<i32>,
    pub actor_player_id: Option<Uuid>,
    pub from_player_id: Option<Uuid>,
    pub to_player_id: Option<Uuid>,
    pub narrative: String,
    pub occurred_at: DateTime<Utc>,
}
