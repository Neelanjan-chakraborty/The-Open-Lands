//! Kingdoms, wars, and treaties: the political layer.
//!
//! Politics never touches personal property. Joining, leaving, collapsing, or
//! being ceded to another kingdom changes `kingdom_id` markers only; a
//! player's homeland, tiles, buildings, and culture stay exactly as they were.

use chrono::{DateTime, TimeDelta, Utc};
use serde_json::json;
use sqlx::{FromRow, Postgres, Transaction};
use tol_core::{hex, province, territory as rules};
use tol_model::{
    AxialCoord, KingdomRole, PlayerId, TreatyKind, TreatySide as Side, TreatyTerms, Troops,
};
use uuid::Uuid;

use crate::{KingdomError, WorldService, chronicle::Entry};

#[derive(Debug, Clone, FromRow)]
pub struct WarRow {
    pub id: Uuid,
    pub declarer_player_id: Uuid,
    pub target_player_id: Uuid,
    pub declarer_kingdom_id: Option<Uuid>,
    pub target_kingdom_id: Option<Uuid>,
    pub declared_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub extended: bool,
    pub truce_until: DateTime<Utc>,
    pub ended_early_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, FromRow)]
pub struct TreatyRow {
    pub id: Uuid,
    pub war_id: Option<Uuid>,
    pub kind: String,
    pub proposer_player_id: Uuid,
    pub target_player_id: Uuid,
    pub proposer_kingdom_id: Option<Uuid>,
    pub target_kingdom_id: Option<Uuid>,
    pub terms: serde_json::Value,
    pub status: String,
    pub proposed_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub struct MemberView {
    pub player_id: Uuid,
    pub role: KingdomRole,
    pub joined_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct KingdomView {
    pub id: Uuid,
    pub name: String,
    pub ruler: Uuid,
    pub status: String,
    pub founded_at: DateTime<Utc>,
    pub war_exhaustion: i32,
    pub members: Vec<MemberView>,
    pub overlord: Option<(Uuid, i32)>,
    pub vassals: Vec<Uuid>,
}

macro_rules! war_select {
    ($tail:literal) => {
        concat!(
            "SELECT id, declarer_player_id, target_player_id, declarer_kingdom_id, ",
            "target_kingdom_id, declared_at, ends_at, extended, truce_until, ended_early_at ",
            "FROM wars ",
            $tail
        )
    };
}

fn name_ok(name: &str) -> bool {
    let name = name.trim();
    (3..=32).contains(&name.chars().count())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || " -'".contains(c))
}

impl WorldService {
    /// The id of an active war between the two players' sides, if any.
    pub(crate) async fn war_between(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        a: Uuid,
        b: Uuid,
        at: DateTime<Utc>,
    ) -> Result<Option<Uuid>, sqlx::Error> {
        let row: Option<(Uuid,)> = sqlx::query_as(
            "SELECT id FROM wars WHERE world_id = $1 AND declared_at <= $4 AND $4 < ends_at \
               AND ended_early_at IS NULL AND ( \
                 (war_side_has(declarer_player_id, declarer_kingdom_id, $2) \
                  AND war_side_has(target_player_id, target_kingdom_id, $3)) \
              OR (war_side_has(declarer_player_id, declarer_kingdom_id, $3) \
                  AND war_side_has(target_player_id, target_kingdom_id, $2))) LIMIT 1",
        )
        .bind(self.record().id)
        .bind(a)
        .bind(b)
        .bind(at)
        .fetch_optional(&mut **tx)
        .await?;
        Ok(row.map(|(id,)| id))
    }

    /// Players on a war side described by (player, kingdom).
    async fn side_members(
        tx: &mut Transaction<'static, Postgres>,
        player: Uuid,
        kingdom: Option<Uuid>,
    ) -> Result<Vec<Uuid>, sqlx::Error> {
        match kingdom {
            Some(kingdom) => {
                let rows: Vec<(Uuid,)> =
                    sqlx::query_as("SELECT player_id FROM kingdom_members WHERE kingdom_id = $1")
                        .bind(kingdom)
                        .fetch_all(&mut **tx)
                        .await?;
                Ok(rows.into_iter().map(|(id,)| id).collect())
            }
            None => Ok(vec![player]),
        }
    }

    async fn side_power(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        members: &[Uuid],
    ) -> Result<i64, sqlx::Error> {
        let (spearmen, archers, cavalry): (i64, i64, i64) = sqlx::query_as(
            "SELECT COALESCE(SUM(spearmen), 0)::BIGINT, COALESCE(SUM(archers), 0)::BIGINT, \
             COALESCE(SUM(cavalry), 0)::BIGINT FROM armies WHERE player_id = ANY($1)",
        )
        .bind(members)
        .fetch_one(&mut **tx)
        .await?;
        let clamp = |value: i64| i32::try_from(value).unwrap_or(i32::MAX);
        Ok(rules::army_power(
            &self.economy().military,
            &Troops::new(clamp(spearmen), clamp(archers), clamp(cavalry)),
        ))
    }

    async fn account_age_ok(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        player: Uuid,
    ) -> Result<bool, sqlx::Error> {
        let (created,): (DateTime<Utc>,) =
            sqlx::query_as("SELECT created_at FROM players WHERE id = $1")
                .bind(player)
                .fetch_one(&mut **tx)
                .await?;
        Ok(
            self.now() - created
                >= TimeDelta::hours(self.economy().territory.min_account_age_hours),
        )
    }

    pub(crate) async fn leader_of(
        tx: &mut Transaction<'static, Postgres>,
        player: Uuid,
    ) -> Result<(Option<Uuid>, bool), sqlx::Error> {
        let row: Option<(Uuid, String)> =
            sqlx::query_as("SELECT kingdom_id, role FROM kingdom_members WHERE player_id = $1")
                .bind(player)
                .fetch_optional(&mut **tx)
                .await?;
        Ok(match row {
            Some((kingdom, role)) => (Some(kingdom), role == "ruler"),
            None => (None, true),
        })
    }

    // ---------------------------------------------------------------- wars

    pub async fn declare_war(
        &self,
        declarer: PlayerId,
        target: PlayerId,
    ) -> Result<WarRow, KingdomError> {
        let config = &self.economy().territory;
        let now = self.now();
        let (declarer, target) = (declarer.as_uuid(), target.as_uuid());
        if declarer == target {
            return Err(KingdomError::SelfTarget);
        }
        let mut tx = self.pool().begin().await?;
        for player in [declarer, target] {
            let home: Option<(Uuid,)> =
                sqlx::query_as("SELECT id FROM settlements WHERE player_id = $1")
                    .bind(player)
                    .fetch_optional(&mut *tx)
                    .await?;
            if home.is_none() {
                return Err(if player == declarer {
                    KingdomError::NoSettlement
                } else {
                    KingdomError::PlayerNotFound
                });
            }
        }
        let (declarer_kingdom, is_leader) = Self::leader_of(&mut tx, declarer).await?;
        if !is_leader
            && !self
                .delegated(
                    &mut tx,
                    declarer,
                    tol_core::policy::WAR_DECLARATION,
                    "ruler_and_governors",
                )
                .await?
        {
            return Err(KingdomError::PolicyForbids);
        }
        let target_kingdom = Self::kingdom_of(&mut tx, target).await?;
        if declarer_kingdom.is_some() && declarer_kingdom == target_kingdom {
            return Err(KingdomError::SelfTarget);
        }
        if !self.account_age_ok(&mut tx, declarer).await? {
            return Err(KingdomError::AccountTooNew);
        }
        if let (Some(a), Some(b)) = (declarer_kingdom, target_kingdom) {
            let (bound,): (bool,) = sqlx::query_as(
                "SELECT EXISTS (SELECT 1 FROM vassalages WHERE \
                 (vassal_kingdom_id = $1 AND overlord_kingdom_id = $2) \
                 OR (vassal_kingdom_id = $2 AND overlord_kingdom_id = $1))",
            )
            .bind(a)
            .bind(b)
            .fetch_one(&mut *tx)
            .await?;
            if bound {
                return Err(KingdomError::Vassalage);
            }
        }

        let (blocked,): (bool,) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM wars WHERE world_id = $1 AND truce_until > $4 AND ( \
               (war_side_has(declarer_player_id, declarer_kingdom_id, $2) \
                AND war_side_has(target_player_id, target_kingdom_id, $3)) \
            OR (war_side_has(declarer_player_id, declarer_kingdom_id, $3) \
                AND war_side_has(target_player_id, target_kingdom_id, $2))))",
        )
        .bind(self.record().id)
        .bind(declarer)
        .bind(target)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;
        if blocked {
            return Err(KingdomError::TruceActive);
        }
        if self.allied(&mut tx, declarer, target, now).await? {
            return Err(KingdomError::Allied);
        }
        let (betrayed,): (bool,) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM alliances WHERE status = 'broken' AND broken_by = $1 \
             AND ended_at > $3 AND ((war_side_has(a_player_id, a_kingdom_id, $1) \
               AND war_side_has(b_player_id, b_kingdom_id, $2)) \
             OR (war_side_has(a_player_id, a_kingdom_id, $2) \
               AND war_side_has(b_player_id, b_kingdom_id, $1))))",
        )
        .bind(declarer)
        .bind(target)
        .bind(now - TimeDelta::hours(self.economy().social.backstab_cooldown_hours))
        .fetch_one(&mut *tx)
        .await?;
        if betrayed {
            return Err(KingdomError::Backstab);
        }
        for player in [declarer, target] {
            let (count,): (i64,) = sqlx::query_as(
                "SELECT count(*) FROM wars WHERE world_id = $1 AND declared_at <= $3 \
                 AND $3 < ends_at AND ended_early_at IS NULL \
                 AND (war_side_has(declarer_player_id, declarer_kingdom_id, $2) \
                   OR war_side_has(target_player_id, target_kingdom_id, $2))",
            )
            .bind(self.record().id)
            .bind(player)
            .bind(now)
            .fetch_one(&mut *tx)
            .await?;
            if count >= config.max_concurrent_wars {
                return Err(KingdomError::TooManyWars);
            }
        }

        let side_a = Self::side_members(&mut tx, declarer, declarer_kingdom).await?;
        let side_b = Self::side_members(&mut tx, target, target_kingdom).await?;
        let homes: Vec<(Uuid, i32, i32)> = sqlx::query_as(
            "SELECT s.player_id, t.q, t.r FROM settlements s JOIN world_tiles t ON t.id = s.tile_id \
             WHERE s.player_id = ANY($1)",
        )
        .bind([side_a.clone(), side_b.clone()].concat())
        .fetch_all(&mut *tx)
        .await?;
        let spot = |members: &[Uuid]| -> Vec<AxialCoord> {
            homes
                .iter()
                .filter(|(player, ..)| members.contains(player))
                .map(|(_, q, r)| AxialCoord::new(*q, *r))
                .collect()
        };
        let (near_a, near_b) = (spot(&side_a), spot(&side_b));
        let closest = near_a
            .iter()
            .flat_map(|a| near_b.iter().map(|b| hex::distance(*a, *b)))
            .min()
            .unwrap_or(i32::MAX);
        if closest > config.war_range {
            return Err(KingdomError::TooFar);
        }
        let (protected,): (bool,) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM settlements s JOIN world_tiles t ON t.id = s.tile_id \
             WHERE s.player_id = $1 AND t.protected_until > $2)",
        )
        .bind(target)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;
        if protected {
            return Err(KingdomError::TargetProtected);
        }
        let (power_a, power_b) = (
            self.side_power(&mut tx, &side_a).await?,
            self.side_power(&mut tx, &side_b).await?,
        );
        if !rules::war_is_fair(config, power_a, power_b) {
            return Err(KingdomError::Unfair);
        }

        let id = Uuid::now_v7();
        let ends_at = now + TimeDelta::hours(config.war_hours);
        sqlx::query(
            "INSERT INTO wars (id, world_id, declarer_player_id, target_player_id, \
             declarer_kingdom_id, target_kingdom_id, declared_at, ends_at, truce_until) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(id)
        .bind(self.record().id)
        .bind(declarer)
        .bind(target)
        .bind(declarer_kingdom)
        .bind(target_kingdom)
        .bind(now)
        .bind(ends_at)
        .bind(ends_at + TimeDelta::hours(config.war_truce_hours))
        .execute(&mut *tx)
        .await?;
        self.chronicle(
            &mut tx,
            Entry {
                kind: "war_declared",
                key: format!("war:{id}:declared"),
                actor: Some(declarer),
                actor_kingdom: declarer_kingdom,
                to: Some(target),
                to_kingdom: target_kingdom,
                payload: json!({ "war_id": id, "ends_at": ends_at }),
                ..Entry::default()
            },
        )
        .await?;
        let row = sqlx::query_as::<_, WarRow>(war_select!("WHERE id = $1"))
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(row)
    }

    /// Fighting in the last hours of a war extends it once, to 48 hours.
    pub(crate) async fn extend_war_if_needed(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        war: Uuid,
        at: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        let config = &self.economy().territory;
        sqlx::query(
            "UPDATE wars SET extended = TRUE, ends_at = declared_at + make_interval(hours => $3), \
             truce_until = declared_at + make_interval(hours => $3 + $4) \
             WHERE id = $1 AND NOT extended AND ended_early_at IS NULL \
               AND ends_at - make_interval(hours => $5) <= $2 AND $2 < ends_at",
        )
        .bind(war)
        .bind(at)
        .bind(i32::try_from(config.war_extended_hours).unwrap_or(48))
        .bind(i32::try_from(config.war_truce_hours).unwrap_or(24))
        .bind(i32::try_from(config.war_extension_window_hours).unwrap_or(6))
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    pub async fn wars_of(&self, player: PlayerId) -> Result<Vec<WarRow>, KingdomError> {
        Ok(sqlx::query_as::<_, WarRow>(war_select!(
            "WHERE world_id = $1 \
             AND (war_side_has(declarer_player_id, declarer_kingdom_id, $2) \
               OR war_side_has(target_player_id, target_kingdom_id, $2) \
               OR declarer_player_id = $2 OR target_player_id = $2) \
             ORDER BY declared_at DESC LIMIT 20"
        ))
        .bind(self.record().id)
        .bind(player.as_uuid())
        .fetch_all(self.pool())
        .await?)
    }

    // ------------------------------------------------------------ kingdoms

    async fn sync_player_tiles(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        player: Uuid,
        kingdom: Option<Uuid>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE world_tiles SET kingdom_id = $3 WHERE world_id = $1 AND owner_player_id = $2",
        )
        .bind(self.record().id)
        .bind(player)
        .bind(kingdom)
        .execute(&mut **tx)
        .await?;
        sqlx::query("UPDATE province_state SET kingdom_id = $2 WHERE controller_player_id = $1")
            .bind(player)
            .bind(kingdom)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    pub async fn create_kingdom(
        &self,
        founder: PlayerId,
        name: &str,
    ) -> Result<KingdomView, KingdomError> {
        let now = self.now();
        let founder = founder.as_uuid();
        if !name_ok(name) {
            return Err(KingdomError::NameInvalid);
        }
        let name = name.trim().to_string();
        let mut tx = self.pool().begin().await?;
        if Self::kingdom_of(&mut tx, founder).await?.is_some() {
            return Err(KingdomError::AlreadyInKingdom);
        }
        let home: Option<(Uuid,)> =
            sqlx::query_as("SELECT id FROM settlements WHERE player_id = $1")
                .bind(founder)
                .fetch_optional(&mut *tx)
                .await?;
        if home.is_none() {
            return Err(KingdomError::NoSettlement);
        }
        if !self.account_age_ok(&mut tx, founder).await? {
            return Err(KingdomError::AccountTooNew);
        }
        let id = Uuid::now_v7();
        let inserted = sqlx::query(
            "INSERT INTO kingdoms (id, world_id, name, name_lower, ruler_player_id, founded_at, \
             below_minimum_since) VALUES ($1, $2, $3, $4, $5, $6, $6)",
        )
        .bind(id)
        .bind(self.record().id)
        .bind(&name)
        .bind(name.to_lowercase())
        .bind(founder)
        .bind(now)
        .execute(&mut *tx)
        .await;
        if let Err(error) = inserted {
            return Err(
                if error
                    .as_database_error()
                    .and_then(|database| database.code())
                    .is_some_and(|code| code == "23505")
                {
                    KingdomError::NameTaken
                } else {
                    error.into()
                },
            );
        }
        sqlx::query(
            "INSERT INTO kingdom_members (player_id, kingdom_id, role, joined_at) \
             VALUES ($1, $2, 'ruler', $3)",
        )
        .bind(founder)
        .bind(id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        self.sync_player_tiles(&mut tx, founder, Some(id)).await?;
        self.chronicle(
            &mut tx,
            Entry {
                kind: "kingdom_founded",
                key: format!("kingdom:{id}:founded"),
                actor: Some(founder),
                actor_kingdom: Some(id),
                to_kingdom: Some(id),
                ..Entry::default()
            },
        )
        .await?;
        tx.commit().await?;
        self.kingdom_view(id).await
    }

    pub async fn kingdom_view(&self, id: Uuid) -> Result<KingdomView, KingdomError> {
        let row: Option<(String, Uuid, String, DateTime<Utc>, i32)> = sqlx::query_as(
            "SELECT name, ruler_player_id, status, founded_at, war_exhaustion FROM kingdoms \
             WHERE id = $1 AND world_id = $2",
        )
        .bind(id)
        .bind(self.record().id)
        .fetch_optional(self.pool())
        .await?;
        let (name, ruler, status, founded_at, war_exhaustion) =
            row.ok_or(KingdomError::KingdomNotFound)?;
        let members: Vec<(Uuid, String, DateTime<Utc>)> = sqlx::query_as(
            "SELECT player_id, role, joined_at FROM kingdom_members WHERE kingdom_id = $1 \
             ORDER BY joined_at, player_id",
        )
        .bind(id)
        .fetch_all(self.pool())
        .await?;
        let overlord: Option<(Uuid, i32)> = sqlx::query_as(
            "SELECT overlord_kingdom_id, tribute_percent FROM vassalages WHERE vassal_kingdom_id = $1",
        )
        .bind(id)
        .fetch_optional(self.pool())
        .await?;
        let vassals: Vec<(Uuid,)> = sqlx::query_as(
            "SELECT vassal_kingdom_id FROM vassalages WHERE overlord_kingdom_id = $1",
        )
        .bind(id)
        .fetch_all(self.pool())
        .await?;
        Ok(KingdomView {
            id,
            name,
            ruler,
            status,
            founded_at,
            war_exhaustion,
            members: members
                .into_iter()
                .map(|(player_id, role, joined_at)| MemberView {
                    player_id,
                    role: KingdomRole::parse(&role).unwrap_or(KingdomRole::Member),
                    joined_at,
                })
                .collect(),
            overlord,
            vassals: vassals.into_iter().map(|(id,)| id).collect(),
        })
    }

    pub async fn kingdom_of_player(
        &self,
        player: PlayerId,
    ) -> Result<Option<KingdomView>, KingdomError> {
        self.maintain_kingdoms().await.ok();
        let row: Option<(Uuid,)> =
            sqlx::query_as("SELECT kingdom_id FROM kingdom_members WHERE player_id = $1")
                .bind(player.as_uuid())
                .fetch_optional(self.pool())
                .await?;
        match row {
            Some((id,)) => Ok(Some(self.kingdom_view(id).await?)),
            None => Ok(None),
        }
    }

    pub async fn invite_to_kingdom(
        &self,
        ruler: PlayerId,
        target: PlayerId,
    ) -> Result<(), KingdomError> {
        let config = &self.economy().territory;
        let now = self.now();
        let mut tx = self.pool().begin().await?;
        let (kingdom, is_ruler) = Self::leader_of(&mut tx, ruler.as_uuid()).await?;
        let kingdom = kingdom.ok_or(KingdomError::NotInKingdom)?;
        if !is_ruler
            && !self
                .delegated(
                    &mut tx,
                    ruler.as_uuid(),
                    tol_core::policy::INVITATIONS,
                    "ruler_and_governors",
                )
                .await?
        {
            return Err(KingdomError::NotRuler);
        }
        let exists: Option<(Uuid,)> =
            sqlx::query_as("SELECT id FROM players WHERE id = $1 AND world_id = $2")
                .bind(target.as_uuid())
                .bind(self.record().id)
                .fetch_optional(&mut *tx)
                .await?;
        if exists.is_none() {
            return Err(KingdomError::PlayerNotFound);
        }
        if Self::kingdom_of(&mut tx, target.as_uuid()).await?.is_some() {
            return Err(KingdomError::PlayerUnavailable);
        }
        let (members,): (i64,) =
            sqlx::query_as("SELECT count(*) FROM kingdom_members WHERE kingdom_id = $1")
                .bind(kingdom)
                .fetch_one(&mut *tx)
                .await?;
        if members >= config.kingdom_max_members {
            return Err(KingdomError::KingdomFull);
        }
        sqlx::query(
            "INSERT INTO kingdom_invites (kingdom_id, player_id, invited_by, created_at, expires_at) \
             VALUES ($1, $2, $3, $4, $5) \
             ON CONFLICT (kingdom_id, player_id) DO UPDATE \
             SET created_at = EXCLUDED.created_at, expires_at = EXCLUDED.expires_at",
        )
        .bind(kingdom)
        .bind(target.as_uuid())
        .bind(ruler.as_uuid())
        .bind(now)
        .bind(now + TimeDelta::hours(config.invite_hours))
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn accept_kingdom_invite(
        &self,
        player: PlayerId,
        kingdom: Uuid,
    ) -> Result<KingdomView, KingdomError> {
        let config = &self.economy().territory;
        let now = self.now();
        let player = player.as_uuid();
        let mut tx = self.pool().begin().await?;
        if Self::kingdom_of(&mut tx, player).await?.is_some() {
            return Err(KingdomError::AlreadyInKingdom);
        }
        let invite: Option<(DateTime<Utc>,)> = sqlx::query_as(
            "DELETE FROM kingdom_invites WHERE kingdom_id = $1 AND player_id = $2 RETURNING expires_at",
        )
        .bind(kingdom)
        .bind(player)
        .fetch_optional(&mut *tx)
        .await?;
        if !invite.is_some_and(|(expires,)| expires > now) {
            return Err(KingdomError::NoInvite);
        }
        let active: Option<(String,)> =
            sqlx::query_as("SELECT status FROM kingdoms WHERE id = $1 FOR UPDATE")
                .bind(kingdom)
                .fetch_optional(&mut *tx)
                .await?;
        match active {
            Some((status,)) if status == "active" => {}
            Some(_) => return Err(KingdomError::Collapsed),
            None => return Err(KingdomError::KingdomNotFound),
        }
        let (members,): (i64,) =
            sqlx::query_as("SELECT count(*) FROM kingdom_members WHERE kingdom_id = $1")
                .bind(kingdom)
                .fetch_one(&mut *tx)
                .await?;
        if members >= config.kingdom_max_members {
            return Err(KingdomError::KingdomFull);
        }
        let home: Option<(Uuid,)> =
            sqlx::query_as("SELECT id FROM settlements WHERE player_id = $1")
                .bind(player)
                .fetch_optional(&mut *tx)
                .await?;
        if home.is_none() {
            return Err(KingdomError::NoSettlement);
        }
        sqlx::query(
            "INSERT INTO kingdom_members (player_id, kingdom_id, role, joined_at) \
             VALUES ($1, $2, 'member', $3)",
        )
        .bind(player)
        .bind(kingdom)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        self.sync_player_tiles(&mut tx, player, Some(kingdom))
            .await?;
        if members + 1 >= config.kingdom_min_members {
            sqlx::query("UPDATE kingdoms SET below_minimum_since = NULL WHERE id = $1")
                .bind(kingdom)
                .execute(&mut *tx)
                .await?;
        }
        self.chronicle(
            &mut tx,
            Entry {
                kind: "kingdom_joined",
                key: format!(
                    "kingdom:{kingdom}:joined:{player}:{}",
                    now.timestamp_micros()
                ),
                actor: Some(player),
                actor_kingdom: Some(kingdom),
                to_kingdom: Some(kingdom),
                ..Entry::default()
            },
        )
        .await?;
        tx.commit().await?;
        self.kingdom_view(kingdom).await
    }

    /// Leave a kingdom. A ruler hands the crown to a governor, then the
    /// longest-standing member; with nobody left the kingdom collapses.
    /// Homeland, tiles, buildings and culture are untouched.
    pub async fn leave_kingdom(
        &self,
        player: PlayerId,
        independence: bool,
    ) -> Result<(), KingdomError> {
        let now = self.now();
        let player = player.as_uuid();
        let mut tx = self.pool().begin().await?;
        let (kingdom, is_ruler) = Self::leader_of(&mut tx, player).await?;
        let kingdom = kingdom.ok_or(KingdomError::NotInKingdom)?;
        sqlx::query("SELECT 1 FROM kingdoms WHERE id = $1 FOR UPDATE")
            .bind(kingdom)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM kingdom_members WHERE player_id = $1")
            .bind(player)
            .execute(&mut *tx)
            .await?;
        self.sync_player_tiles(&mut tx, player, None).await?;
        self.chronicle(
            &mut tx,
            Entry {
                kind: if independence {
                    "independence_declared"
                } else {
                    "kingdom_left"
                },
                key: format!("kingdom:{kingdom}:left:{player}:{}", now.timestamp_micros()),
                actor: Some(player),
                from_kingdom: Some(kingdom),
                ..Entry::default()
            },
        )
        .await?;

        if is_ruler {
            let heir: Option<(Uuid,)> = sqlx::query_as(
                "SELECT player_id FROM kingdom_members WHERE kingdom_id = $1 \
                 ORDER BY (role = 'governor') DESC, joined_at, player_id LIMIT 1",
            )
            .bind(kingdom)
            .fetch_optional(&mut *tx)
            .await?;
            match heir {
                Some((heir,)) => {
                    sqlx::query("UPDATE kingdom_members SET role = 'ruler' WHERE player_id = $1")
                        .bind(heir)
                        .execute(&mut *tx)
                        .await?;
                    sqlx::query("UPDATE kingdoms SET ruler_player_id = $2 WHERE id = $1")
                        .bind(kingdom)
                        .bind(heir)
                        .execute(&mut *tx)
                        .await?;
                    self.chronicle(
                        &mut tx,
                        Entry {
                            kind: "kingdom_succession",
                            key: format!(
                                "kingdom:{kingdom}:succession:{heir}:{}",
                                now.timestamp_micros()
                            ),
                            to: Some(heir),
                            to_kingdom: Some(kingdom),
                            ..Entry::default()
                        },
                    )
                    .await?;
                }
                None => self.collapse_kingdom(&mut tx, kingdom, now).await?,
            }
        }
        self.refresh_minimum(&mut tx, kingdom, now).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn refresh_minimum(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        kingdom: Uuid,
        now: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        let (members,): (i64,) =
            sqlx::query_as("SELECT count(*) FROM kingdom_members WHERE kingdom_id = $1")
                .bind(kingdom)
                .fetch_one(&mut **tx)
                .await?;
        let below = members < self.economy().territory.kingdom_min_members;
        sqlx::query(
            "UPDATE kingdoms SET below_minimum_since = CASE WHEN $2 THEN COALESCE(below_minimum_since, $3) \
             ELSE NULL END WHERE id = $1 AND status = 'active'",
        )
        .bind(kingdom)
        .bind(below)
        .bind(now)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    /// Collapse a kingdom: political ties vanish, nothing personal does.
    async fn collapse_kingdom(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        kingdom: Uuid,
        now: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        let (name,): (String,) = sqlx::query_as("SELECT name FROM kingdoms WHERE id = $1")
            .bind(kingdom)
            .fetch_one(&mut **tx)
            .await?;
        let _ = name;
        sqlx::query("UPDATE kingdoms SET status = 'collapsed', collapsed_at = $2 WHERE id = $1 AND status = 'active'")
            .bind(kingdom)
            .bind(now)
            .execute(&mut **tx)
            .await?;
        sqlx::query("DELETE FROM kingdom_members WHERE kingdom_id = $1")
            .bind(kingdom)
            .execute(&mut **tx)
            .await?;
        sqlx::query("UPDATE world_tiles SET kingdom_id = NULL WHERE kingdom_id = $1")
            .bind(kingdom)
            .execute(&mut **tx)
            .await?;
        sqlx::query("UPDATE province_state SET kingdom_id = NULL WHERE kingdom_id = $1")
            .bind(kingdom)
            .execute(&mut **tx)
            .await?;
        sqlx::query(
            "DELETE FROM vassalages WHERE vassal_kingdom_id = $1 OR overlord_kingdom_id = $1",
        )
        .bind(kingdom)
        .execute(&mut **tx)
        .await?;
        sqlx::query("DELETE FROM kingdom_invites WHERE kingdom_id = $1")
            .bind(kingdom)
            .execute(&mut **tx)
            .await?;
        sqlx::query(
            "UPDATE wars SET ended_early_at = $2 WHERE ended_early_at IS NULL AND ends_at > $2 \
             AND (declarer_kingdom_id = $1 OR target_kingdom_id = $1)",
        )
        .bind(kingdom)
        .bind(now)
        .execute(&mut **tx)
        .await?;
        sqlx::query(
            "UPDATE treaties SET status = 'void', resolved_at = $2 WHERE status = 'pending' \
             AND (proposer_kingdom_id = $1 OR target_kingdom_id = $1)",
        )
        .bind(kingdom)
        .bind(now)
        .execute(&mut **tx)
        .await?;
        self.chronicle(
            tx,
            Entry {
                kind: "kingdom_collapsed",
                key: format!("kingdom:{kingdom}:collapsed"),
                from_kingdom: Some(kingdom),
                at: Some(now),
                ..Entry::default()
            },
        )
        .await?;
        Ok(())
    }

    /// Collapse kingdoms that stayed below the minimum for the grace period.
    pub async fn maintain_kingdoms(&self) -> Result<usize, KingdomError> {
        let now = self.now();
        let grace = TimeDelta::hours(self.economy().territory.kingdom_collapse_grace_hours);
        let due: Vec<(Uuid,)> = sqlx::query_as(
            "SELECT id FROM kingdoms WHERE world_id = $1 AND status = 'active' \
             AND below_minimum_since IS NOT NULL AND below_minimum_since <= $2",
        )
        .bind(self.record().id)
        .bind(now - grace)
        .fetch_all(self.pool())
        .await?;
        let mut collapsed = 0;
        for (id,) in due {
            let mut tx = self.pool().begin().await?;
            sqlx::query("SELECT 1 FROM kingdoms WHERE id = $1 FOR UPDATE")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            let (members,): (i64,) =
                sqlx::query_as("SELECT count(*) FROM kingdom_members WHERE kingdom_id = $1")
                    .bind(id)
                    .fetch_one(&mut *tx)
                    .await?;
            if members < self.economy().territory.kingdom_min_members {
                self.collapse_kingdom(&mut tx, id, now).await?;
                collapsed += 1;
            }
            tx.commit().await?;
        }
        Ok(collapsed)
    }

    pub async fn appoint_governor(
        &self,
        ruler: PlayerId,
        target: PlayerId,
        province_center: Option<AxialCoord>,
    ) -> Result<(), KingdomError> {
        let mut tx = self.pool().begin().await?;
        let (kingdom, is_ruler) = Self::leader_of(&mut tx, ruler.as_uuid()).await?;
        let kingdom = kingdom.ok_or(KingdomError::NotInKingdom)?;
        if !is_ruler {
            return Err(KingdomError::NotRuler);
        }
        let member: Option<(String,)> = sqlx::query_as(
            "SELECT role FROM kingdom_members WHERE player_id = $1 AND kingdom_id = $2",
        )
        .bind(target.as_uuid())
        .bind(kingdom)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((role,)) = member else {
            return Err(KingdomError::NotInKingdom);
        };
        if role == "member" {
            sqlx::query("UPDATE kingdom_members SET role = 'governor' WHERE player_id = $1")
                .bind(target.as_uuid())
                .execute(&mut *tx)
                .await?;
        }
        if let Some(center) = province_center {
            let center = province::province_of(center);
            let updated = sqlx::query(
                "UPDATE province_state ps SET governor_player_id = $4, version = version + 1 \
                 FROM provinces p WHERE ps.province_id = p.id AND p.world_id = $1 \
                   AND p.center_q = $2 AND p.center_r = $3 AND ps.kingdom_id = $5",
            )
            .bind(self.record().id)
            .bind(center.q)
            .bind(center.r)
            .bind(target.as_uuid())
            .bind(kingdom)
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if updated == 0 {
                return Err(KingdomError::ProvinceNotFound);
            }
            let province_id = self.ensure_province(&mut tx, center).await?;
            self.chronicle(
                &mut tx,
                Entry {
                    kind: "governor_appointed",
                    key: format!(
                        "governor:{province_id}:{}:{}",
                        target,
                        self.now().timestamp_micros()
                    ),
                    province: Some(province_id),
                    tile: Some(center),
                    actor: Some(ruler.as_uuid()),
                    actor_kingdom: Some(kingdom),
                    to: Some(target.as_uuid()),
                    to_kingdom: Some(kingdom),
                    ..Entry::default()
                },
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// A vassal kingdom throws off its overlord.
    pub async fn break_vassalage(&self, ruler: PlayerId) -> Result<(), KingdomError> {
        let mut tx = self.pool().begin().await?;
        let (kingdom, is_ruler) = Self::leader_of(&mut tx, ruler.as_uuid()).await?;
        let kingdom = kingdom.ok_or(KingdomError::NotInKingdom)?;
        if !is_ruler {
            return Err(KingdomError::NotRuler);
        }
        let removed = sqlx::query("DELETE FROM vassalages WHERE vassal_kingdom_id = $1")
            .bind(kingdom)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if removed == 1 {
            self.chronicle(
                &mut tx,
                Entry {
                    kind: "independence_declared",
                    key: format!("kingdom:{kingdom}:free:{}", self.now().timestamp_micros()),
                    actor: Some(ruler.as_uuid()),
                    from_kingdom: Some(kingdom),
                    ..Entry::default()
                },
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    // ------------------------------------------------------------ treaties

    pub async fn propose_treaty(
        &self,
        proposer: PlayerId,
        war_id: Uuid,
        terms: TreatyTerms,
    ) -> Result<TreatyRow, KingdomError> {
        let config = &self.economy().territory;
        let now = self.now();
        let proposer = proposer.as_uuid();
        let mut tx = self.pool().begin().await?;
        let war = sqlx::query_as::<_, WarRow>(war_select!("WHERE id = $1 AND world_id = $2"))
            .bind(war_id)
            .bind(self.record().id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(KingdomError::WarNotFound)?;
        if war.ended_early_at.is_some() || war.ends_at <= now {
            return Err(KingdomError::WarNotActive);
        }
        let (kingdom, is_leader) = Self::leader_of(&mut tx, proposer).await?;
        if !is_leader {
            return Err(KingdomError::NotRuler);
        }
        if !self.account_age_ok(&mut tx, proposer).await? {
            return Err(KingdomError::AccountTooNew);
        }
        let on_declarer = kingdom == war.declarer_kingdom_id
            && (kingdom.is_some() || proposer == war.declarer_player_id);
        let on_target = kingdom == war.target_kingdom_id
            && (kingdom.is_some() || proposer == war.target_player_id);
        let (other_player, other_kingdom) = if on_declarer {
            (war.target_player_id, war.target_kingdom_id)
        } else if on_target {
            (war.declarer_player_id, war.declarer_kingdom_id)
        } else {
            return Err(KingdomError::WarNotFound);
        };
        // The answering leader: the other kingdom's ruler, or the lone player.
        let answerer = match other_kingdom {
            Some(other) => {
                let (ruler,): (Uuid,) =
                    sqlx::query_as("SELECT ruler_player_id FROM kingdoms WHERE id = $1")
                        .bind(other)
                        .fetch_one(&mut *tx)
                        .await?;
                ruler
            }
            None => other_player,
        };

        match &terms {
            TreatyTerms::WhitePeace => {}
            TreatyTerms::Cession { provinces, .. }
                if provinces.is_empty() || provinces.len() > 8 =>
            {
                let _ = provinces;
                return Err(KingdomError::InvalidTreaty(
                    "cede between 1 and 8 provinces",
                ));
            }
            TreatyTerms::Cession { .. } => {}
            TreatyTerms::Vassalage {
                tribute_percent, ..
            } => {
                if kingdom.is_none() || other_kingdom.is_none() {
                    return Err(KingdomError::InvalidTreaty("vassalage needs two kingdoms"));
                }
                if !(0..=i32::try_from(config.max_tribute_percent).unwrap_or(30))
                    .contains(tribute_percent)
                {
                    return Err(KingdomError::InvalidTreaty("tribute is above the cap"));
                }
            }
        }
        let kind = match terms {
            TreatyTerms::WhitePeace => TreatyKind::WhitePeace,
            TreatyTerms::Cession { .. } => TreatyKind::Cession,
            TreatyTerms::Vassalage { .. } => TreatyKind::Vassalage,
        };
        let id = Uuid::now_v7();
        let inserted = sqlx::query(
            "INSERT INTO treaties (id, world_id, war_id, kind, proposer_player_id, target_player_id, \
             proposer_kingdom_id, target_kingdom_id, terms, proposed_at, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(id)
        .bind(self.record().id)
        .bind(war_id)
        .bind(kind.as_str())
        .bind(proposer)
        .bind(answerer)
        .bind(kingdom)
        .bind(other_kingdom)
        .bind(serde_json::to_value(&terms).unwrap_or_default())
        .bind(now)
        .bind(now + TimeDelta::hours(config.treaty_hours))
        .execute(&mut *tx)
        .await;
        if let Err(error) = inserted {
            return Err(
                if error
                    .as_database_error()
                    .and_then(|database| database.code())
                    .is_some_and(|code| code == "23505")
                {
                    KingdomError::InvalidTreaty("a treaty of that kind is already pending")
                } else {
                    error.into()
                },
            );
        }
        let row = self.treaty_in(&mut tx, id).await?;
        tx.commit().await?;
        Ok(row)
    }

    async fn treaty_in(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        id: Uuid,
    ) -> Result<TreatyRow, KingdomError> {
        sqlx::query_as::<_, TreatyRow>(
            "SELECT id, war_id, kind, proposer_player_id, target_player_id, proposer_kingdom_id, \
             target_kingdom_id, terms, status, proposed_at, expires_at, resolved_at \
             FROM treaties WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(KingdomError::TreatyNotFound)
    }

    pub async fn treaties_of(&self, player: PlayerId) -> Result<Vec<TreatyRow>, KingdomError> {
        Ok(sqlx::query_as::<_, TreatyRow>(
            "SELECT id, war_id, kind, proposer_player_id, target_player_id, proposer_kingdom_id, \
             target_kingdom_id, terms, status, proposed_at, expires_at, resolved_at FROM treaties \
             WHERE world_id = $1 AND (proposer_player_id = $2 OR target_player_id = $2) \
             ORDER BY proposed_at DESC LIMIT 20",
        )
        .bind(self.record().id)
        .bind(player.as_uuid())
        .fetch_all(self.pool())
        .await?)
    }

    pub async fn decline_treaty(&self, player: PlayerId, id: Uuid) -> Result<(), KingdomError> {
        let mut tx = self.pool().begin().await?;
        let treaty = self.treaty_in(&mut tx, id).await?;
        if treaty.target_player_id != player.as_uuid()
            && treaty.proposer_player_id != player.as_uuid()
        {
            return Err(KingdomError::TreatyNotFound);
        }
        let changed = sqlx::query(
            "UPDATE treaties SET status = 'declined', resolved_at = $2 WHERE id = $1 AND status = 'pending'",
        )
        .bind(id)
        .bind(self.now())
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if changed == 0 {
            return Err(KingdomError::TreatyNotPending);
        }
        tx.commit().await?;
        Ok(())
    }

    /// Accept a treaty. Everything is re-validated at this moment, so a stale
    /// or fabricated offer can never apply.
    pub async fn accept_treaty(
        &self,
        player: PlayerId,
        id: Uuid,
    ) -> Result<TreatyRow, KingdomError> {
        let config = &self.economy().territory;
        let now = self.now();
        let player = player.as_uuid();
        let mut tx = self.pool().begin().await?;
        let treaty = sqlx::query_as::<_, TreatyRow>(
            "SELECT id, war_id, kind, proposer_player_id, target_player_id, proposer_kingdom_id, \
             target_kingdom_id, terms, status, proposed_at, expires_at, resolved_at \
             FROM treaties WHERE id = $1 FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(KingdomError::TreatyNotFound)?;
        if treaty.status != "pending" {
            return Err(KingdomError::TreatyNotPending);
        }
        if treaty.target_player_id != player {
            return Err(KingdomError::NotTreatyTarget);
        }
        if treaty.expires_at <= now {
            sqlx::query("UPDATE treaties SET status = 'expired', resolved_at = $2 WHERE id = $1")
                .bind(id)
                .bind(now)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return Err(KingdomError::TreatyNotPending);
        }
        let war_id = treaty.war_id.ok_or(KingdomError::WarNotFound)?;
        let war = sqlx::query_as::<_, WarRow>(war_select!("WHERE id = $1 FOR UPDATE"))
            .bind(war_id)
            .fetch_one(&mut *tx)
            .await?;
        if war.ended_early_at.is_some() || war.ends_at <= now {
            sqlx::query("UPDATE treaties SET status = 'void', resolved_at = $2 WHERE id = $1")
                .bind(id)
                .bind(now)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return Err(KingdomError::WarNotActive);
        }
        let (_, is_leader) = Self::leader_of(&mut tx, player).await?;
        if !is_leader || !self.account_age_ok(&mut tx, player).await? {
            return Err(KingdomError::NotRuler);
        }

        let terms: TreatyTerms = serde_json::from_value(treaty.terms.clone())
            .map_err(|_| KingdomError::Corrupt("unreadable treaty terms"))?;
        match terms {
            TreatyTerms::WhitePeace => {}
            TreatyTerms::Cession { from, provinces } => {
                let (ceder_player, ceder_kingdom, taker_kingdom, taker_player) = match from {
                    Side::Proposer => (
                        treaty.proposer_player_id,
                        treaty.proposer_kingdom_id,
                        treaty.target_kingdom_id,
                        treaty.target_player_id,
                    ),
                    Side::Target => (
                        treaty.target_player_id,
                        treaty.target_kingdom_id,
                        treaty.proposer_kingdom_id,
                        treaty.proposer_player_id,
                    ),
                };
                let _ = taker_player;
                let (recent,): (i64,) = sqlx::query_as(
                    "SELECT count(*) FROM treaties WHERE world_id = $1 AND kind = 'cession' \
                     AND status = 'accepted' AND resolved_at > $2 \
                     AND (terms->>'from' = 'proposer' AND proposer_player_id = $3 \
                       OR terms->>'from' = 'target' AND target_player_id = $3)",
                )
                .bind(self.record().id)
                .bind(now - TimeDelta::hours(config.cession_cooldown_hours))
                .bind(ceder_player)
                .fetch_one(&mut *tx)
                .await?;
                if recent > 0 {
                    return Err(KingdomError::CessionCooldown);
                }
                let (held,): (i64,) = sqlx::query_as(
                    "SELECT count(*) FROM province_state ps JOIN provinces p ON p.id = ps.province_id \
                     WHERE p.world_id = $1 AND ((ps.kingdom_id IS NOT NULL AND ps.kingdom_id = $2) \
                       OR ($2 IS NULL AND ps.controller_player_id = $3))",
                )
                .bind(self.record().id)
                .bind(ceder_kingdom)
                .bind(ceder_player)
                .fetch_one(&mut *tx)
                .await?;
                let cap = (held * config.cession_max_percent / 100).max(1);
                if i64::try_from(provinces.len()).unwrap_or(i64::MAX) > cap {
                    return Err(KingdomError::InvalidTreaty(
                        "that is more land than a treaty may cede",
                    ));
                }
                for (q, r) in provinces {
                    let center = province::province_of(AxialCoord::new(q, r));
                    let state: Option<(i64, Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
                        "SELECT p.id, ps.kingdom_id, ps.controller_player_id FROM provinces p \
                         JOIN province_state ps ON ps.province_id = p.id \
                         WHERE p.world_id = $1 AND p.center_q = $2 AND p.center_r = $3 FOR UPDATE OF ps",
                    )
                    .bind(self.record().id)
                    .bind(center.q)
                    .bind(center.r)
                    .fetch_optional(&mut *tx)
                    .await?;
                    let Some((province_id, kingdom, controller)) = state else {
                        return Err(KingdomError::ProvinceNotFound);
                    };
                    let owned = match ceder_kingdom {
                        Some(k) => kingdom == Some(k),
                        None => controller == Some(ceder_player),
                    };
                    if !owned {
                        return Err(KingdomError::InvalidTreaty(
                            "you can only cede land you control",
                        ));
                    }
                    let (homes,): (i64,) = sqlx::query_as(
                        "SELECT count(*) FROM world_tiles WHERE world_id = $1 AND tile_class = 'homeland' \
                           AND q BETWEEN $2 - 3 AND $2 + 3 AND r BETWEEN $3 - 3 AND $3 + 3 \
                           AND ABS((q - $2) + (r - $3)) <= 3",
                    )
                    .bind(self.record().id)
                    .bind(center.q)
                    .bind(center.r)
                    .fetch_one(&mut *tx)
                    .await?;
                    if homes > 0 {
                        return Err(KingdomError::InvalidTreaty(
                            "a province holding a homeland cannot be ceded",
                        ));
                    }
                    sqlx::query("UPDATE province_state SET kingdom_id = $2, version = version + 1 WHERE province_id = $1")
                        .bind(province_id)
                        .bind(taker_kingdom)
                        .execute(&mut *tx)
                        .await?;
                    sqlx::query(
                        "UPDATE world_tiles SET kingdom_id = $4 WHERE world_id = $1 \
                           AND tile_class = 'frontier' AND owner_player_id IS NOT NULL \
                           AND q BETWEEN $2 - 3 AND $2 + 3 AND r BETWEEN $3 - 3 AND $3 + 3 \
                           AND ABS((q - $2) + (r - $3)) <= 3",
                    )
                    .bind(self.record().id)
                    .bind(center.q)
                    .bind(center.r)
                    .bind(taker_kingdom)
                    .execute(&mut *tx)
                    .await?;
                    self.chronicle(
                        &mut tx,
                        Entry {
                            kind: "province_ceded",
                            key: format!("treaty:{id}:ceded:{province_id}"),
                            province: Some(province_id),
                            tile: Some(center),
                            actor: Some(treaty.proposer_player_id),
                            from: Some(ceder_player),
                            from_kingdom: ceder_kingdom,
                            to_kingdom: taker_kingdom,
                            payload: json!({ "treaty_id": id }),
                            ..Entry::default()
                        },
                    )
                    .await?;
                }
            }
            TreatyTerms::Vassalage {
                vassal,
                tribute_percent,
            } => {
                let (vassal_kingdom, overlord_kingdom) = match vassal {
                    Side::Proposer => (treaty.proposer_kingdom_id, treaty.target_kingdom_id),
                    Side::Target => (treaty.target_kingdom_id, treaty.proposer_kingdom_id),
                };
                let (Some(vassal_kingdom), Some(overlord_kingdom)) =
                    (vassal_kingdom, overlord_kingdom)
                else {
                    return Err(KingdomError::InvalidTreaty("vassalage needs two kingdoms"));
                };
                if !(0..=i32::try_from(config.max_tribute_percent).unwrap_or(30))
                    .contains(&tribute_percent)
                {
                    return Err(KingdomError::InvalidTreaty("tribute is above the cap"));
                }
                let (cycle,): (bool,) = sqlx::query_as(
                    "SELECT EXISTS (SELECT 1 FROM vassalages WHERE vassal_kingdom_id = $1)",
                )
                .bind(overlord_kingdom)
                .fetch_one(&mut *tx)
                .await?;
                if cycle {
                    return Err(KingdomError::InvalidTreaty(
                        "an overlord cannot itself be a vassal",
                    ));
                }
                sqlx::query(
                    "INSERT INTO vassalages (vassal_kingdom_id, overlord_kingdom_id, tribute_percent, since) \
                     VALUES ($1, $2, $3, $4) ON CONFLICT (vassal_kingdom_id) DO UPDATE \
                     SET overlord_kingdom_id = EXCLUDED.overlord_kingdom_id, \
                         tribute_percent = EXCLUDED.tribute_percent, since = EXCLUDED.since",
                )
                .bind(vassal_kingdom)
                .bind(overlord_kingdom)
                .bind(tribute_percent)
                .bind(now)
                .execute(&mut *tx)
                .await?;
                self.chronicle(
                    &mut tx,
                    Entry {
                        kind: "vassalage_sworn",
                        key: format!("treaty:{id}:vassalage"),
                        from_kingdom: Some(vassal_kingdom),
                        to_kingdom: Some(overlord_kingdom),
                        ..Entry::default()
                    },
                )
                .await?;
            }
        }

        if matches!(treaty.kind.as_str(), "white_peace" | "vassalage") {
            sqlx::query("UPDATE wars SET ended_early_at = $2, truce_until = $3 WHERE id = $1")
                .bind(war_id)
                .bind(now)
                .bind(now + TimeDelta::hours(config.war_truce_hours))
                .execute(&mut *tx)
                .await?;
            self.chronicle(
                &mut tx,
                Entry {
                    kind: "peace_signed",
                    key: format!("treaty:{id}:peace"),
                    actor: Some(treaty.proposer_player_id),
                    to: Some(treaty.target_player_id),
                    ..Entry::default()
                },
            )
            .await?;
        }
        sqlx::query("UPDATE treaties SET status = 'accepted', resolved_at = $2 WHERE id = $1")
            .bind(id)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        let row = self.treaty_in(&mut tx, id).await?;
        tx.commit().await?;
        Ok(row)
    }
}
