//! Vassal tribute: a share of what a vassal's members *produce*.
//!
//! The basis is the net amount a member's stock grew by during a settle
//! (production minus upkeep), so tribute can never be taken from resources
//! that were not produced, nor create resources. Debiting the vassal and
//! recording the ledger row happen in the member's own settle transaction;
//! the overlord's ruler is credited in *their* settle, through the same
//! refund path as escrow (anything that does not fit is held, not lost). No
//! transaction ever locks two players' resources, so there is no deadlock.

use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::{FromRow, Postgres, Transaction};
use tol_config::ResourceCost;
use tol_core::economy::{RESOURCE_COUNT, StockState};
use tol_model::{PlayerId, ResourceKind};
use uuid::Uuid;

use crate::{KingdomError, WorldService, chronicle::Entry};

#[derive(Debug, Clone, FromRow)]
pub struct TributeRow {
    pub id: i64,
    pub vassal_kingdom_id: Uuid,
    pub overlord_kingdom_id: Uuid,
    pub from_player_id: Option<Uuid>,
    pub resource: i16,
    pub basis: i64,
    pub percent: i32,
    pub amount: i64,
    pub status: String,
    pub period_end: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub delivered_at: Option<DateTime<Utc>>,
}

impl WorldService {
    /// Debit tribute from what the player produced during this settle.
    /// Returns the amounts actually taken (zero while suspended).
    pub(crate) async fn apply_tribute(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        player: Uuid,
        before: &[i64; RESOURCE_COUNT],
        stocks: &mut [StockState; RESOURCE_COUNT],
        at: DateTime<Utc>,
    ) -> Result<[i64; RESOURCE_COUNT], sqlx::Error> {
        let mut taken = [0_i64; RESOURCE_COUNT];
        let row: Option<(Uuid, Uuid, i32, bool, Uuid)> = sqlx::query_as(
            "SELECT v.vassal_kingdom_id, v.overlord_kingdom_id, v.tribute_percent, v.suspended, \
                    o.ruler_player_id \
             FROM kingdom_members km JOIN vassalages v ON v.vassal_kingdom_id = km.kingdom_id \
             JOIN kingdoms o ON o.id = v.overlord_kingdom_id AND o.status = 'active' \
             WHERE km.player_id = $1",
        )
        .bind(player)
        .fetch_optional(&mut **tx)
        .await?;
        let Some((vassal, overlord, percent, suspended, ruler)) = row else {
            return Ok(taken);
        };
        if percent <= 0 {
            return Ok(taken);
        }
        for kind in ResourceKind::ALL {
            let index = kind.index();
            let basis = (stocks[index].amount - before[index]).max(0);
            let due = basis * i64::from(percent) / 100;
            if due <= 0 {
                continue;
            }
            if !suspended {
                stocks[index].amount -= due;
                taken[index] = due;
            }
            sqlx::query(
                "INSERT INTO tribute_ledger (world_id, vassal_kingdom_id, overlord_kingdom_id, \
                 from_player_id, to_player_id, resource, basis, percent, amount, status, period_end, \
                 created_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $11)",
            )
            .bind(self.record().id)
            .bind(vassal)
            .bind(overlord)
            .bind(player)
            .bind(ruler)
            .bind(kind.code())
            .bind(basis)
            .bind(percent)
            .bind(due)
            .bind(if suspended { "missed" } else { "pending" })
            .bind(at)
            .execute(&mut **tx)
            .await?;
        }
        Ok(taken)
    }

    /// Credit tribute owed to this player's kingdom. Returns whether any was delivered.
    pub(crate) async fn deliver_tribute(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        player: Uuid,
    ) -> Result<bool, sqlx::Error> {
        let rows: Vec<(i64, i16, i64)> = sqlx::query_as(
            "SELECT t.id, t.resource, t.amount FROM tribute_ledger t \
             JOIN kingdoms k ON k.id = t.overlord_kingdom_id \
             WHERE t.status = 'pending' AND k.ruler_player_id = $1 ORDER BY t.id FOR UPDATE OF t",
        )
        .bind(player)
        .fetch_all(&mut **tx)
        .await?;
        if rows.is_empty() {
            return Ok(false);
        }
        let mut total = ResourceCost::default();
        for (_, resource, amount) in &rows {
            match ResourceKind::from_code(*resource) {
                Some(ResourceKind::Food) => total.food += amount,
                Some(ResourceKind::Wood) => total.wood += amount,
                Some(ResourceKind::Stone) => total.stone += amount,
                Some(ResourceKind::Gold) => total.gold += amount,
                None => {}
            }
        }
        let ids: Vec<i64> = rows.iter().map(|(id, ..)| *id).collect();
        sqlx::query(
            "UPDATE tribute_ledger SET status = 'delivered', delivered_at = $2 WHERE id = ANY($1)",
        )
        .bind(&ids)
        .bind(self.now())
        .execute(&mut **tx)
        .await?;
        self.refund(tx, player, &total, "vassal tribute").await?;
        Ok(true)
    }

    async fn overlord_of_ruler(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        ruler: PlayerId,
    ) -> Result<(Uuid, Uuid), KingdomError> {
        let (kingdom, is_ruler) = Self::leader_of(tx, ruler.as_uuid()).await?;
        let kingdom = kingdom.ok_or(KingdomError::NotInKingdom)?;
        if !is_ruler {
            return Err(KingdomError::NotRuler);
        }
        let vassal: Option<(Uuid,)> = sqlx::query_as(
            "SELECT vassal_kingdom_id FROM vassalages WHERE overlord_kingdom_id = $1 \
             ORDER BY since LIMIT 1",
        )
        .bind(kingdom)
        .fetch_optional(&mut **tx)
        .await?;
        let _ = vassal;
        Ok((kingdom, ruler.as_uuid()))
    }

    /// An overlord lowers a vassal's rate (raising it needs a new treaty the
    /// vassal agrees to), or suspends and resumes collection.
    pub async fn adjust_tribute(
        &self,
        overlord_ruler: PlayerId,
        vassal_kingdom: Uuid,
        percent: Option<i32>,
        suspended: Option<bool>,
    ) -> Result<(), KingdomError> {
        let mut tx = self.pool().begin().await?;
        let (overlord, _) = self.overlord_of_ruler(&mut tx, overlord_ruler).await?;
        let current: Option<(i32,)> = sqlx::query_as(
            "SELECT tribute_percent FROM vassalages WHERE vassal_kingdom_id = $1 \
             AND overlord_kingdom_id = $2 FOR UPDATE",
        )
        .bind(vassal_kingdom)
        .bind(overlord)
        .fetch_optional(&mut *tx)
        .await?;
        let (current,) = current.ok_or(KingdomError::KingdomNotFound)?;
        if let Some(percent) = percent {
            if percent > current {
                return Err(KingdomError::InvalidTreaty(
                    "raising tribute needs a new treaty the vassal accepts",
                ));
            }
            if percent < 0 {
                return Err(KingdomError::InvalidTreaty("tribute cannot be negative"));
            }
            sqlx::query("UPDATE vassalages SET tribute_percent = $2 WHERE vassal_kingdom_id = $1")
                .bind(vassal_kingdom)
                .bind(percent)
                .execute(&mut *tx)
                .await?;
        }
        if let Some(suspended) = suspended {
            sqlx::query("UPDATE vassalages SET suspended = $2 WHERE vassal_kingdom_id = $1")
                .bind(vassal_kingdom)
                .bind(suspended)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// An overlord frees a vassal; tribute stops from the next settle.
    pub async fn release_vassal(
        &self,
        overlord_ruler: PlayerId,
        vassal_kingdom: Uuid,
    ) -> Result<(), KingdomError> {
        let mut tx = self.pool().begin().await?;
        let (overlord, _) = self.overlord_of_ruler(&mut tx, overlord_ruler).await?;
        let removed = sqlx::query(
            "DELETE FROM vassalages WHERE vassal_kingdom_id = $1 AND overlord_kingdom_id = $2",
        )
        .bind(vassal_kingdom)
        .bind(overlord)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if removed == 0 {
            return Err(KingdomError::KingdomNotFound);
        }
        self.chronicle(
            &mut tx,
            Entry {
                kind: "independence_declared",
                key: format!(
                    "kingdom:{vassal_kingdom}:released:{}",
                    self.now().timestamp_micros()
                ),
                actor: Some(overlord_ruler.as_uuid()),
                from_kingdom: Some(vassal_kingdom),
                payload: json!({ "released_by": overlord }),
                ..Entry::default()
            },
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Tribute records for the viewer's kingdom (as vassal or overlord), newest first.
    pub async fn tribute_history(
        &self,
        player: PlayerId,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<TributeRow>, KingdomError> {
        let mut tx = self.pool().begin().await?;
        let kingdom = Self::kingdom_of(&mut tx, player.as_uuid()).await?;
        let Some(kingdom) = kingdom else {
            return Ok(Vec::new());
        };
        Ok(sqlx::query_as::<_, TributeRow>(
            "SELECT id, vassal_kingdom_id, overlord_kingdom_id, from_player_id, resource, basis, \
             percent, amount, status, period_end, created_at, delivered_at FROM tribute_ledger \
             WHERE (vassal_kingdom_id = $1 OR overlord_kingdom_id = $1) \
               AND ($2::bigint IS NULL OR id < $2) ORDER BY id DESC LIMIT $3",
        )
        .bind(kingdom)
        .bind(before)
        .bind(limit.clamp(1, 100))
        .fetch_all(&mut *tx)
        .await?)
    }
}
