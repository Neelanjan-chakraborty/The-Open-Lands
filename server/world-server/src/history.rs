//! Durable combat history: rankings by period, personal and kingdom history,
//! lifetime statistics, and war reports.
//!
//! Everything reads `battle_participants`, which records the kingdom and war
//! *as they were* when each battle happened, so history survives leaving a
//! kingdom or a kingdom collapsing. All queries are indexed and paginated; no
//! history is loaded into memory.

use chrono::{DateTime, TimeDelta, Utc};
use sqlx::FromRow;
use tol_model::PlayerId;
use uuid::Uuid;

use crate::{SocialError, WorldService};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    Day,
    Week,
    Month,
    Season,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Player,
    Kingdom,
}

#[derive(Debug, Clone, FromRow)]
pub struct RankRow {
    pub rank: i64,
    pub id: Uuid,
    pub name: String,
    pub wins: i64,
    pub losses: i64,
    pub score: i64,
    pub units_deployed: i64,
    pub units_lost: i64,
}

#[derive(Debug, Clone, FromRow)]
pub struct HistoryRow {
    pub battle_id: Uuid,
    pub occurred_at: DateTime<Utc>,
    pub role: String,
    pub won: bool,
    pub opponent_player_id: Option<Uuid>,
    pub war_id: Option<Uuid>,
    pub siege_id: Option<Uuid>,
    pub homeland: bool,
    pub troops_in: serde_json::Value,
    pub troops_lost: serde_json::Value,
    pub plunder: serde_json::Value,
    pub seq: i64,
}

#[derive(Debug, Clone, Default, FromRow)]
pub struct LifetimeStats {
    pub battles: i64,
    pub wins: i64,
    pub losses: i64,
    pub units_deployed: i64,
    pub units_lost: i64,
    pub homeland_battles: i64,
    pub siege_battles: i64,
}

#[derive(Debug, Clone, FromRow)]
pub struct WarSideRow {
    pub player_id: Option<Uuid>,
    pub kingdom_id: Option<Uuid>,
    pub battles: i64,
    pub wins: i64,
    pub units_deployed: i64,
    pub units_lost: i64,
}

macro_rules! units {
    ($col:literal) => {
        concat!(
            "((",
            $col,
            "->>'spearmen')::bigint + (",
            $col,
            "->>'archers')::bigint + (",
            $col,
            "->>'cavalry')::bigint)"
        )
    };
}

macro_rules! ranking {
    ($group:literal, $name_join:literal, $name:literal, $filter:literal) => {
        concat!(
            "WITH scoped AS (SELECT ",
            $group,
            " AS id, won, ",
            "row_number() OVER (PARTITION BY ",
            $group,
            ", opponent_player_id, won, ",
            "date_trunc('day', occurred_at) ORDER BY occurred_at, id) AS nth, ",
            units!("troops_in"),
            " AS deployed, ",
            units!("troops_lost"),
            " AS lost ",
            "FROM battle_participants WHERE world_id = $1 AND occurred_at >= $2 AND ",
            $filter,
            "), ",
            "totals AS (SELECT id, count(*) FILTER (WHERE won) AS wins, ",
            "count(*) FILTER (WHERE NOT won) AS losses, ",
            "count(*) FILTER (WHERE won AND nth <= $3) * $4 AS score, ",
            "sum(deployed)::bigint AS units_deployed, sum(lost)::bigint AS units_lost ",
            "FROM scoped GROUP BY id), ",
            "ranked AS (SELECT RANK() OVER (ORDER BY score DESC, wins DESC) AS rank, t.id, ",
            $name,
            " AS name, t.wins, t.losses, t.score, t.units_deployed, t.units_lost ",
            "FROM totals t ",
            $name_join,
            ") ",
            "SELECT rank, id, name, wins, losses, score, units_deployed, units_lost FROM ranked ",
            "ORDER BY rank, id LIMIT $5 OFFSET $6"
        )
    };
}

macro_rules! history_select {
    ($filter:literal) => {
        concat!(
            "SELECT bp.battle_id, bp.occurred_at, bp.role, bp.won, bp.opponent_player_id, bp.war_id, ",
            "bp.siege_id, bp.homeland, bp.troops_in, bp.troops_lost, bp.plunder, bp.id AS seq ",
            "FROM battle_participants bp WHERE ", $filter,
            " AND ($2::bigint IS NULL OR bp.id < $2) ORDER BY bp.id DESC LIMIT $3"
        )
    };
}

impl WorldService {
    /// Full battle records of a kingdom are visible to its members and to
    /// players allied with any member; everyone else gets the summary only.
    pub async fn can_view_kingdom_record(
        &self,
        viewer: PlayerId,
        kingdom: Uuid,
    ) -> Result<bool, SocialError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM kingdom_members m WHERE m.kingdom_id = $1 \
             AND (m.player_id = $2 OR allied_players(m.player_id, $2, $3)))",
        )
        .bind(kingdom)
        .bind(viewer.as_uuid())
        .bind(self.now())
        .fetch_one(self.pool())
        .await?)
    }

    /// Totals only: no opponents, wars, troops or plunder.
    pub async fn kingdom_combat_summary(
        &self,
        kingdom: Uuid,
    ) -> Result<LifetimeStats, SocialError> {
        Ok(sqlx::query_as::<_, LifetimeStats>(concat!(
            "SELECT count(*)::bigint AS battles, ",
            "count(*) FILTER (WHERE won)::bigint AS wins, ",
            "count(*) FILTER (WHERE NOT won)::bigint AS losses, ",
            "COALESCE(sum(",
            units!("troops_in"),
            "), 0)::bigint AS units_deployed, ",
            "COALESCE(sum(",
            units!("troops_lost"),
            "), 0)::bigint AS units_lost, ",
            "count(*) FILTER (WHERE homeland)::bigint AS homeland_battles, ",
            "count(*) FILTER (WHERE siege_id IS NOT NULL)::bigint AS siege_battles ",
            "FROM battle_participants WHERE kingdom_id = $1"
        ))
        .bind(kingdom)
        .fetch_one(self.pool())
        .await?)
    }

    fn period_start(&self, period: Period) -> DateTime<Utc> {
        let now = self.now();
        match period {
            Period::Day => now - TimeDelta::days(1),
            Period::Week => now - TimeDelta::days(7),
            Period::Month => now - TimeDelta::days(30),
            Period::All => DateTime::<Utc>::from_timestamp(0, 0).unwrap_or(now),
            Period::Season => {
                let length = TimeDelta::days(self.economy().social.season_days);
                let origin = self.record().created_at;
                let elapsed = (now - origin).num_seconds().max(0);
                let seasons = elapsed / length.num_seconds().max(1);
                origin + TimeDelta::seconds(seasons * length.num_seconds())
            }
        }
    }

    /// Rankings for a period, paginated. Scoring wins against the same
    /// opponent are capped per day, so farming adds nothing.
    pub async fn combat_ranking(
        &self,
        scope: Scope,
        period: Period,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<RankRow>, SocialError> {
        let config = &self.economy().social;
        let since = self.period_start(period);
        let (limit, offset) = (limit.clamp(1, 100), offset.max(0));
        let rows = match scope {
            Scope::Player => {
                sqlx::query_as::<_, RankRow>(ranking!(
                    "player_id",
                    "JOIN players p ON p.id = t.id",
                    "p.display_name",
                    "player_id IS NOT NULL"
                ))
                .bind(self.record().id)
                .bind(since)
                .bind(config.combat_daily_pair_cap)
                .bind(config.combat_points_per_win)
                .bind(limit)
                .bind(offset)
                .fetch_all(self.pool())
                .await?
            }
            Scope::Kingdom => {
                sqlx::query_as::<_, RankRow>(ranking!(
                    "kingdom_id",
                    "JOIN kingdoms k ON k.id = t.id",
                    "k.name",
                    "kingdom_id IS NOT NULL"
                ))
                .bind(self.record().id)
                .bind(since)
                .bind(config.combat_daily_pair_cap)
                .bind(config.combat_points_per_win)
                .bind(limit)
                .bind(offset)
                .fetch_all(self.pool())
                .await?
            }
        };
        Ok(rows)
    }

    pub async fn player_combat_history(
        &self,
        player: PlayerId,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<HistoryRow>, SocialError> {
        Ok(
            sqlx::query_as::<_, HistoryRow>(history_select!("bp.player_id = $1"))
                .bind(player.as_uuid())
                .bind(before)
                .bind(limit.clamp(1, 100))
                .fetch_all(self.pool())
                .await?,
        )
    }

    /// A kingdom's combat history as it was fought, even after members left
    /// or the kingdom collapsed.
    pub async fn kingdom_combat_history(
        &self,
        kingdom: Uuid,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<HistoryRow>, SocialError> {
        Ok(
            sqlx::query_as::<_, HistoryRow>(history_select!("bp.kingdom_id = $1"))
                .bind(kingdom)
                .bind(before)
                .bind(limit.clamp(1, 100))
                .fetch_all(self.pool())
                .await?,
        )
    }

    pub async fn lifetime_stats(&self, player: PlayerId) -> Result<LifetimeStats, SocialError> {
        Ok(sqlx::query_as::<_, LifetimeStats>(concat!(
            "SELECT count(*)::bigint AS battles, ",
            "count(*) FILTER (WHERE won)::bigint AS wins, ",
            "count(*) FILTER (WHERE NOT won)::bigint AS losses, ",
            "COALESCE(sum(",
            units!("troops_in"),
            "), 0)::bigint AS units_deployed, ",
            "COALESCE(sum(",
            units!("troops_lost"),
            "), 0)::bigint AS units_lost, ",
            "count(*) FILTER (WHERE homeland)::bigint AS homeland_battles, ",
            "count(*) FILTER (WHERE siege_id IS NOT NULL)::bigint AS siege_battles ",
            "FROM battle_participants WHERE player_id = $1"
        ))
        .bind(player.as_uuid())
        .fetch_one(self.pool())
        .await?)
    }

    /// Per-participant totals for one war.
    pub async fn war_report(&self, war: Uuid) -> Result<Vec<WarSideRow>, SocialError> {
        Ok(sqlx::query_as::<_, WarSideRow>(concat!(
            "SELECT player_id, kingdom_id, count(*)::bigint AS battles, ",
            "count(*) FILTER (WHERE won)::bigint AS wins, ",
            "COALESCE(sum(",
            units!("troops_in"),
            "), 0)::bigint AS units_deployed, ",
            "COALESCE(sum(",
            units!("troops_lost"),
            "), 0)::bigint AS units_lost ",
            "FROM battle_participants WHERE war_id = $1 AND world_id = $2 ",
            "GROUP BY player_id, kingdom_id ORDER BY wins DESC, player_id"
        ))
        .bind(war)
        .bind(self.record().id)
        .fetch_all(self.pool())
        .await?)
    }
}
