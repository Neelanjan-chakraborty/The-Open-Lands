//! Kingdom laws and policies: who may do what, set by the ruler, recorded,
//! and active after a delay. Permissions are evaluated live on every action,
//! so a change reaches existing members without migrating anything, and it
//! never rewrites a transaction already in flight (offers, treaties, sieges).

use chrono::{DateTime, TimeDelta, Utc};
use serde_json::Value;
use sqlx::{FromRow, Postgres, Transaction};
use tol_core::policy;
use tol_model::PlayerId;
use uuid::Uuid;

use crate::{KingdomError, WorldService};

#[derive(Debug, Clone)]
pub struct PolicyView {
    pub key: String,
    pub active: Value,
    pub pending: Option<Value>,
    pub effective_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, FromRow)]
pub struct PolicyLogRow {
    pub id: i64,
    pub key: String,
    pub old_value: Option<Value>,
    pub new_value: Value,
    pub changed_by: Option<Uuid>,
    pub changed_at: DateTime<Utc>,
    pub effective_at: DateTime<Utc>,
}

impl WorldService {
    /// The value of `key` in force for a kingdom right now.
    pub(crate) async fn active_policy(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        kingdom: Uuid,
        key: &str,
    ) -> Result<Value, sqlx::Error> {
        let row: Option<(Value, Option<Value>, Option<DateTime<Utc>>)> = sqlx::query_as(
            "SELECT value, pending_value, effective_at FROM kingdom_policies \
             WHERE kingdom_id = $1 AND key = $2",
        )
        .bind(kingdom)
        .bind(key)
        .fetch_optional(&mut **tx)
        .await?;
        Ok(match row {
            Some((_, Some(pending), Some(at))) if at <= self.now() => pending,
            Some((value, ..)) => value,
            None => policy::default_value(key).unwrap_or(Value::Null),
        })
    }

    /// The player's kingdom and role, if any.
    pub(crate) async fn role_in_kingdom(
        tx: &mut Transaction<'static, Postgres>,
        player: Uuid,
    ) -> Result<Option<(Uuid, String)>, sqlx::Error> {
        sqlx::query_as("SELECT kingdom_id, role FROM kingdom_members WHERE player_id = $1")
            .bind(player)
            .fetch_optional(&mut **tx)
            .await
    }

    /// May this player act under a policy that the ruler may delegate to governors?
    pub(crate) async fn delegated(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        player: Uuid,
        key: &str,
        delegated_value: &str,
    ) -> Result<bool, sqlx::Error> {
        let Some((kingdom, role)) = Self::role_in_kingdom(tx, player).await? else {
            return Ok(false);
        };
        if role == "ruler" {
            return Ok(true);
        }
        Ok(role == "governor"
            && self.active_policy(tx, kingdom, key).await?.as_str() == Some(delegated_value))
    }

    /// Ruler-only: schedule a policy change. It is logged now and active after
    /// the configured delay.
    pub async fn set_policy(
        &self,
        ruler: PlayerId,
        key: &str,
        value: Value,
    ) -> Result<PolicyView, KingdomError> {
        let now = self.now();
        policy::validate(key, &value).map_err(KingdomError::PolicyInvalid)?;
        let mut tx = self.pool().begin().await?;
        let (kingdom, is_ruler) = Self::leader_of(&mut tx, ruler.as_uuid()).await?;
        let kingdom = kingdom.ok_or(KingdomError::NotInKingdom)?;
        if !is_ruler {
            return Err(KingdomError::NotRuler);
        }
        let current = self.active_policy(&mut tx, kingdom, key).await?;
        let effective = now + TimeDelta::hours(self.economy().territory.policy_delay_hours);
        // Promote a change that already came into force, then queue the new one.
        sqlx::query(
            "INSERT INTO kingdom_policies (kingdom_id, key, value, pending_value, effective_at, \
             changed_by, changed_at) VALUES ($1, $2, $3, $4, $5, $6, $7) \
             ON CONFLICT (kingdom_id, key) DO UPDATE SET value = $3, pending_value = $4, \
             effective_at = $5, changed_by = $6, changed_at = $7",
        )
        .bind(kingdom)
        .bind(key)
        .bind(&current)
        .bind(&value)
        .bind(effective)
        .bind(ruler.as_uuid())
        .bind(now)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO kingdom_policy_log (kingdom_id, key, old_value, new_value, changed_by, \
             changed_at, effective_at) VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(kingdom)
        .bind(key)
        .bind(&current)
        .bind(&value)
        .bind(ruler.as_uuid())
        .bind(now)
        .bind(effective)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(PolicyView {
            key: key.to_string(),
            active: current,
            pending: Some(value),
            effective_at: Some(effective),
        })
    }

    /// Every known policy with its active value and any scheduled change.
    pub async fn policies_of(&self, player: PlayerId) -> Result<Vec<PolicyView>, KingdomError> {
        let mut tx = self.pool().begin().await?;
        let kingdom = Self::kingdom_of(&mut tx, player.as_uuid())
            .await?
            .ok_or(KingdomError::NotInKingdom)?;
        let mut views = Vec::new();
        for key in policy::KEYS {
            let active = self.active_policy(&mut tx, kingdom, key).await?;
            let scheduled: Option<(Option<Value>, Option<DateTime<Utc>>)> = sqlx::query_as(
                "SELECT pending_value, effective_at FROM kingdom_policies WHERE kingdom_id = $1 AND key = $2",
            )
            .bind(kingdom)
            .bind(key)
            .fetch_optional(&mut *tx)
            .await?;
            let (pending, effective_at) = match scheduled {
                Some((Some(value), Some(at))) if at > self.now() => (Some(value), Some(at)),
                _ => (None, None),
            };
            views.push(PolicyView {
                key: key.to_string(),
                active,
                pending,
                effective_at,
            });
        }
        Ok(views)
    }

    pub async fn policy_log(
        &self,
        player: PlayerId,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<PolicyLogRow>, KingdomError> {
        let mut tx = self.pool().begin().await?;
        let kingdom = Self::kingdom_of(&mut tx, player.as_uuid())
            .await?
            .ok_or(KingdomError::NotInKingdom)?;
        Ok(sqlx::query_as::<_, PolicyLogRow>(
            "SELECT id, key, old_value, new_value, changed_by, changed_at, effective_at \
             FROM kingdom_policy_log WHERE kingdom_id = $1 AND ($2::bigint IS NULL OR id < $2) \
             ORDER BY id DESC LIMIT $3",
        )
        .bind(kingdom)
        .bind(before)
        .bind(limit.clamp(1, 100))
        .fetch_all(&mut *tx)
        .await?)
    }
}
