//! Desire paths: counting how often armies cross each tile (see `tol_core::traffic`).

use chrono::{DateTime, Utc};
use sqlx::{Postgres, Transaction};
use tol_core::traffic;
use tol_model::AxialCoord;

use crate::{error::EconomyError, service::WorldService};

impl WorldService {
    /// Add one crossing to every tile of a march, decaying what was there since its last use.
    pub(crate) async fn record_traffic(
        &self,
        transaction: &mut Transaction<'static, Postgres>,
        tiles: &[AxialCoord],
        now: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        let (qs, rs): (Vec<i32>, Vec<i32>) = tiles.iter().map(|t| (t.q, t.r)).unzip();
        sqlx::query(
            "INSERT INTO tile_traffic (world_id, q, r, wear, updated_at) \
             SELECT $1, t.q, t.r, 1, $4 FROM unnest($2::int[], $3::int[]) AS t(q, r) \
             ON CONFLICT (world_id, q, r) DO UPDATE SET \
                 wear = tile_traffic.wear * power(0.5, \
                        GREATEST(EXTRACT(EPOCH FROM ($4 - tile_traffic.updated_at)), 0) / $5) + 1, \
                 updated_at = $4",
        )
        .bind(self.record().id)
        .bind(&qs)
        .bind(&rs)
        .bind(now)
        .bind(traffic::HALF_LIFE_SECS)
        .execute(&mut **transaction)
        .await?;
        Ok(())
    }

    /// Tiles near `center` worn enough to show a path, with their current wear.
    pub async fn traffic(
        &self,
        center: AxialCoord,
        radius: i32,
    ) -> Result<Vec<(i32, i32, f64)>, EconomyError> {
        let radius = radius.clamp(1, 60);
        let now = self.now();
        let rows: Vec<(i32, i32, f64, DateTime<Utc>)> = sqlx::query_as(
            "SELECT q, r, wear, updated_at FROM tile_traffic \
             WHERE world_id = $1 AND q BETWEEN $2 - $4 AND $2 + $4 AND r BETWEEN $3 - $4 AND $3 + $4",
        )
        .bind(self.record().id)
        .bind(center.q)
        .bind(center.r)
        .bind(radius)
        .fetch_all(self.pool())
        .await?;
        Ok(rows
            .into_iter()
            .map(|(q, r, wear, at)| {
                let elapsed = (now - at).num_milliseconds() as f64 / 1000.0;
                (q, r, traffic::decayed(wear, elapsed))
            })
            .filter(|(_, _, wear)| *wear >= traffic::FAINT)
            .collect())
    }
}
