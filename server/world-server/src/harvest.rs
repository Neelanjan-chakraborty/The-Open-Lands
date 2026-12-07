//! Harvesting props: cutting trees, foraging bushes, quarrying rocks, mining ore, reaping crops.
//!
//! Which props exist is a pure function of the world seed (`tol_core::props`), so the server only stores what has
//! been taken (`harvested_props`) and when it grows back. A player may harvest on land they own, and on free land within `HARVEST_REACH` of their capital.

use chrono::{DateTime, TimeDelta, Utc};
use serde_json::json;
use tol_core::{props, worldgen};
use tol_model::{AxialCoord, PlayerId, ResourceKind};
use uuid::Uuid;

use crate::{economy::CollectOutcome, error::EconomyError, service::WorldService};
use tol_config::ResourceCost;

/// How far from your capital (in tiles) you may harvest on land nobody owns.
pub const HARVEST_REACH: i32 = 6;

/// A prop that is gone for now.
#[derive(Debug, Clone)]
pub struct DepletedProp {
    pub q: i32,
    pub r: i32,
    pub index: u8,
    pub respawn_at: DateTime<Utc>,
}

impl WorldService {
    pub async fn harvest(
        &self,
        player_id: PlayerId,
        coord: AxialCoord,
        index: u8,
    ) -> Result<CollectOutcome, EconomyError> {
        let config = self.config();
        if !worldgen::contains(&config, coord) {
            return Err(EconomyError::InvalidLocation);
        }
        let prop = props::tile_props(&config, coord)
            .into_iter()
            .find(|p| p.index == index)
            .ok_or(EconomyError::InvalidLocation)?;
        let reward = props::yield_of(prop.def.class).ok_or(EconomyError::NotHarvestable)?;

        let mut settled = self.begin_settled(player_id).await?;
        let owner: Option<(Option<Uuid>,)> = sqlx::query_as(
            "SELECT owner_player_id FROM world_tiles WHERE world_id = $1 AND q = $2 AND r = $3 FOR SHARE",
        )
        .bind(self.record().id)
        .bind(coord.q)
        .bind(coord.r)
        .fetch_optional(&mut *settled.transaction)
        .await?;
        // Your own land, or free land within reach of your capital (nobody else's).
        let owner = owner.and_then(|(o,)| o);
        if owner != Some(player_id.as_uuid()) {
            let free_and_near = owner.is_none() && {
                let home: (i32, i32) = sqlx::query_as("SELECT q, r FROM world_tiles WHERE id = $1")
                    .bind(settled.settlement_tile_id)
                    .fetch_one(&mut *settled.transaction)
                    .await?;
                tol_core::hex::distance(coord, AxialCoord::new(home.0, home.1)) <= HARVEST_REACH
            };
            if !free_and_near {
                return Err(EconomyError::TileNotOwned);
            }
        }
        let now = settled.now;
        let gone: Option<(DateTime<Utc>,)> = sqlx::query_as(
            "SELECT respawn_at FROM harvested_props \
             WHERE world_id = $1 AND q = $2 AND r = $3 AND prop_index = $4 FOR UPDATE",
        )
        .bind(self.record().id)
        .bind(coord.q)
        .bind(coord.r)
        .bind(i16::from(index))
        .fetch_optional(&mut *settled.transaction)
        .await?;
        if gone.is_some_and(|(until,)| until > now) {
            return Err(EconomyError::Depleted);
        }

        let kind = reward.resource;
        let stock = &mut settled.stocks[kind.index()];
        let take = reward.amount.min((stock.capacity - stock.amount).max(0));
        if take == 0 {
            return Err(EconomyError::StorageFull);
        }
        sqlx::query(
            "UPDATE player_resources SET amount = amount + $3 WHERE player_id = $1 AND resource = $2",
        )
        .bind(player_id.as_uuid())
        .bind(kind.code())
        .bind(take)
        .execute(&mut *settled.transaction)
        .await?;
        stock.amount += take;
        sqlx::query(
            "INSERT INTO harvested_props \
                (world_id, q, r, prop_index, harvested_by, harvested_at, respawn_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) \
             ON CONFLICT (world_id, q, r, prop_index) DO UPDATE \
             SET harvested_by = $5, harvested_at = $6, respawn_at = $7",
        )
        .bind(self.record().id)
        .bind(coord.q)
        .bind(coord.r)
        .bind(i16::from(index))
        .bind(player_id.as_uuid())
        .bind(now)
        .bind(now + TimeDelta::seconds(reward.regrow_seconds))
        .execute(&mut *settled.transaction)
        .await?;
        self.event(
            &mut settled.transaction,
            player_id,
            "prop.harvested",
            json!({
                "q": coord.q, "r": coord.r, "prop": index,
                "what": prop.def.key, "resource": kind.name(), "amount": take,
            }),
        )
        .await?;
        let mut gained = ResourceCost::default();
        match kind {
            ResourceKind::Food => gained.food = take,
            ResourceKind::Wood => gained.wood = take,
            ResourceKind::Stone => gained.stone = take,
            ResourceKind::Gold => gained.gold = take,
        }
        let snapshot = self.snapshot_in(&mut settled, player_id).await?;
        settled.transaction.commit().await?;
        Ok(CollectOutcome { gained, snapshot })
    }

    /// Props within `radius` tiles of `center` that have not grown back yet.
    pub async fn depleted_props(
        &self,
        center: AxialCoord,
        radius: i32,
    ) -> Result<Vec<DepletedProp>, EconomyError> {
        let radius = radius.clamp(1, 40);
        let rows: Vec<(i32, i32, i16, DateTime<Utc>)> = sqlx::query_as(
            "SELECT q, r, prop_index, respawn_at FROM harvested_props \
             WHERE world_id = $1 AND respawn_at > $2 \
               AND q BETWEEN $3 - $5 AND $3 + $5 AND r BETWEEN $4 - $5 AND $4 + $5",
        )
        .bind(self.record().id)
        .bind(self.now())
        .bind(center.q)
        .bind(center.r)
        .bind(radius)
        .fetch_all(self.pool())
        .await?;
        Ok(rows
            .into_iter()
            .map(|(q, r, index, respawn_at)| DepletedProp {
                q,
                r,
                index: index as u8,
                respawn_at,
            })
            .collect())
    }
}
