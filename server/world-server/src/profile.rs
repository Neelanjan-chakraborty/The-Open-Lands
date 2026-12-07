//! Names, profiles, the walkthrough step and achievements.
//!
//! A name is claimed through its skeleton (`tol_core::names::skeleton`) under a UNIQUE index, so two players racing
//! for the same name (or look-alikes of it) cannot both win. Achievement progress is derived from what the game
//! already records; only claimed tiers are stored, and the primary key makes a claim idempotent.

use chrono::{DateTime, TimeDelta, Utc};
use serde_json::json;
use thiserror::Error;
use tol_config::{
    ResourceCost,
    achievements::{self, AchievementDef, Category, Metric},
};
use tol_core::names::{self, NameError};
use tol_model::PlayerId;
use uuid::Uuid;

use crate::service::WorldService;

/// A name can be changed again after this long.
const NAME_COOLDOWN_DAYS: i64 = 7;
const BIO_MAX: usize = 80;
const AVATARS: i16 = 12;

#[derive(Debug, Error)]
pub enum ProfileError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("{}", .0.message())]
    InvalidName(NameError),
    #[error("that name is taken")]
    NameTaken,
    #[error("you can change your name again on {0}")]
    NameCooldown(DateTime<Utc>),
    #[error("player not found")]
    NotFound,
    #[error("unknown achievement")]
    UnknownAchievement,
    #[error("nothing to claim yet")]
    NothingToClaim,
    #[error("{0}")]
    InvalidProfile(&'static str),
}

#[derive(Debug, Clone, Default)]
pub struct NameCheck {
    pub valid: bool,
    pub available: bool,
    pub reason: Option<String>,
    pub suggestions: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Stats {
    pub tiles: i64,
    pub buildings_built: i64,
    pub harvests: i64,
    pub troops_trained: i64,
    pub battles_won: i64,
    pub settlement_level: i64,
}

#[derive(Debug, Clone)]
pub struct ProfileView {
    pub player_id: Uuid,
    pub display_name: String,
    pub name_set: bool,
    pub title: Option<String>,
    pub avatar: i16,
    pub bio: String,
    pub tutorial_step: i16,
    pub joined: DateTime<Utc>,
    pub stats: Stats,
    pub titles: Vec<String>,
    pub google_linked: bool,
    pub claimable: i64,
}

#[derive(Debug, Clone)]
pub struct PublicView {
    pub player_id: Uuid,
    pub display_name: String,
    pub title: Option<String>,
    pub avatar: i16,
    pub bio: String,
    pub joined: DateTime<Utc>,
    pub stats: Stats,
    pub featured: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct TierView {
    pub threshold: i64,
    pub reward: ResourceCost,
    pub title: Option<String>,
    pub claimed: bool,
}

#[derive(Debug, Clone)]
pub struct AchievementView {
    pub def: AchievementDef,
    pub progress: i64,
    pub tiers: Vec<TierView>,
}

#[derive(Debug, Clone)]
pub struct AchievementClaim {
    pub reward: ResourceCost,
    pub tier: i16,
    pub title: Option<String>,
}

fn is_unique_violation(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .and_then(|e| e.code())
        .is_some_and(|code| code == "23505")
}

impl WorldService {
    /// Is this name acceptable and free? Free means nobody else holds it or a look-alike.
    pub async fn check_name(&self, player: PlayerId, raw: &str) -> Result<NameCheck, ProfileError> {
        let name = match names::validate(raw) {
            Ok(name) => name,
            Err(error) => {
                return Ok(NameCheck {
                    valid: false,
                    available: false,
                    reason: Some(error.message()),
                    suggestions: Vec::new(),
                });
            }
        };
        let key = names::skeleton(&name);
        let holder: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM players WHERE name_key = $1")
            .bind(&key)
            .fetch_optional(self.pool())
            .await?;
        let available = holder.is_none_or(|(id,)| id == player.as_uuid());
        let mut suggestions = Vec::new();
        if !available {
            let seed = u64::try_from(self.now().timestamp_millis()).unwrap_or(0);
            let candidates: Vec<String> = names::suggestions(&name, seed)
                .into_iter()
                .filter(|s| names::validate(s).is_ok())
                .collect();
            let keys: Vec<String> = candidates.iter().map(|c| names::skeleton(c)).collect();
            let taken: Vec<(String,)> =
                sqlx::query_as("SELECT name_key FROM players WHERE name_key = ANY($1)")
                    .bind(&keys)
                    .fetch_all(self.pool())
                    .await?;
            suggestions = candidates
                .into_iter()
                .filter(|c| !taken.iter().any(|(k,)| *k == names::skeleton(c)))
                .collect();
        }
        Ok(NameCheck {
            valid: true,
            available,
            reason: (!available).then(|| "That name is taken.".to_owned()),
            suggestions,
        })
    }

    /// Choose (or change) the player's name. The first choice is free; after that, once a week.
    pub async fn set_name(&self, player: PlayerId, raw: &str) -> Result<String, ProfileError> {
        let name = names::validate(raw).map_err(ProfileError::InvalidName)?;
        let key = names::skeleton(&name);
        let now = self.now();
        let current: Option<(bool, Option<DateTime<Utc>>)> =
            sqlx::query_as("SELECT name_set, name_changed_at FROM players WHERE id = $1")
                .bind(player.as_uuid())
                .fetch_optional(self.pool())
                .await?;
        let (named, changed_at) = current.ok_or(ProfileError::NotFound)?;
        if named
            && let Some(at) = changed_at
            && at + TimeDelta::days(NAME_COOLDOWN_DAYS) > now
        {
            return Err(ProfileError::NameCooldown(
                at + TimeDelta::days(NAME_COOLDOWN_DAYS),
            ));
        }
        let updated = sqlx::query(
            "UPDATE players SET display_name = $2, name_key = $3, name_set = TRUE, name_changed_at = $4 \
             WHERE id = $1",
        )
        .bind(player.as_uuid())
        .bind(&name)
        .bind(&key)
        .bind(now)
        .execute(self.pool())
        .await;
        match updated {
            Ok(_) => {}
            Err(error) if is_unique_violation(&error) => return Err(ProfileError::NameTaken),
            Err(error) => return Err(error.into()),
        }
        self.profile_event(player, "player.named", json!({ "name": name }))
            .await?;
        Ok(name)
    }

    async fn profile_event(
        &self,
        player: PlayerId,
        kind: &str,
        payload: serde_json::Value,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO game_events (world_id, player_id, event_type, payload, created_at) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(self.record().id)
        .bind(player.as_uuid())
        .bind(kind)
        .bind(payload)
        .bind(self.now())
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// The numbers behind the achievements and the profile.
    pub async fn stats(&self, player: PlayerId) -> Result<Stats, ProfileError> {
        let row: (i64, i64, i64, i64, i64, i64) = sqlx::query_as(
            r#"
            SELECT
              (SELECT count(*) FROM game_events WHERE player_id = $1 AND event_type = 'prop.harvested'),
              (SELECT count(*) FROM game_events WHERE player_id = $1 AND event_type = 'building.completed'),
              (SELECT count(*) FROM world_tiles WHERE owner_player_id = $1),
              (SELECT COALESCE(SUM(
                   COALESCE((payload->'troops'->>'spearmen')::bigint, 0)
                 + COALESCE((payload->'troops'->>'archers')::bigint, 0)
                 + COALESCE((payload->'troops'->>'cavalry')::bigint, 0)), 0)::bigint
                 FROM game_events WHERE player_id = $1 AND event_type = 'army.recruited'),
              (SELECT count(*) FROM battle_participants WHERE player_id = $1 AND won),
              (SELECT COALESCE(MAX(level), 1)::bigint FROM settlements WHERE player_id = $1)
            "#,
        )
        .bind(player.as_uuid())
        .fetch_one(self.pool())
        .await?;
        Ok(Stats {
            harvests: row.0,
            buildings_built: row.1,
            tiles: row.2,
            troops_trained: row.3,
            battles_won: row.4,
            settlement_level: row.5,
        })
    }

    async fn claimed(&self, player: PlayerId) -> Result<Vec<(String, i16)>, ProfileError> {
        Ok(sqlx::query_as(
            "SELECT achievement_id, tier FROM player_achievements WHERE player_id = $1",
        )
        .bind(player.as_uuid())
        .fetch_all(self.pool())
        .await?)
    }

    fn metric_value(metric: Metric, stats: &Stats, named: bool, tutorial: i16) -> i64 {
        match metric {
            Metric::Harvests => stats.harvests,
            Metric::BuildingsBuilt => stats.buildings_built,
            Metric::TilesOwned => stats.tiles,
            Metric::TroopsTrained => stats.troops_trained,
            Metric::BattlesWon => stats.battles_won,
            Metric::SettlementLevel => stats.settlement_level,
            Metric::NameChosen => i64::from(named),
            Metric::TutorialDone => i64::from(tutorial >= 100),
        }
    }

    /// Every achievement with the player's progress and which tiers are claimed.
    pub async fn achievements(
        &self,
        player: PlayerId,
    ) -> Result<Vec<AchievementView>, ProfileError> {
        let stats = self.stats(player).await?;
        let (named, tutorial): (bool, i16) =
            sqlx::query_as("SELECT name_set, tutorial_step FROM players WHERE id = $1")
                .bind(player.as_uuid())
                .fetch_optional(self.pool())
                .await?
                .ok_or(ProfileError::NotFound)?;
        let claimed = self.claimed(player).await?;
        Ok(achievements::catalogue()
            .into_iter()
            .map(|def| {
                let progress = Self::metric_value(def.metric, &stats, named, tutorial);
                let tiers = def
                    .tiers
                    .iter()
                    .enumerate()
                    .map(|(i, t)| TierView {
                        threshold: t.threshold,
                        reward: t.reward,
                        title: t.title.clone(),
                        claimed: claimed.iter().any(|(id, tier)| {
                            *id == def.id && usize::try_from(*tier).is_ok_and(|n| n == i + 1)
                        }),
                    })
                    .collect();
                AchievementView {
                    def,
                    progress,
                    tiers,
                }
            })
            .collect())
    }

    /// Claim every tier of an achievement that is reached and not yet claimed. Rewards go through `refund`, so
    /// whatever does not fit in storage waits in the player's claims instead of being lost.
    pub async fn claim_achievement(
        &self,
        player: PlayerId,
        id: &str,
    ) -> Result<AchievementClaim, ProfileError> {
        let view = self
            .achievements(player)
            .await?
            .into_iter()
            .find(|a| a.def.id == id)
            .ok_or(ProfileError::UnknownAchievement)?;
        let mut tx = self.pool().begin().await?;
        let mut total = ResourceCost::default();
        let mut last = (0_i16, None);
        for (i, tier) in view.tiers.iter().enumerate() {
            if tier.claimed || view.progress < tier.threshold {
                continue;
            }
            let number = i16::try_from(i + 1).unwrap_or(i16::MAX);
            // the primary key decides a race between two claims: the loser inserts nothing
            let inserted = sqlx::query(
                "INSERT INTO player_achievements (player_id, achievement_id, tier, claimed_at) \
                 VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
            )
            .bind(player.as_uuid())
            .bind(id)
            .bind(number)
            .bind(self.now())
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if inserted == 0 {
                continue;
            }
            total.food += tier.reward.food;
            total.wood += tier.reward.wood;
            total.stone += tier.reward.stone;
            total.gold += tier.reward.gold;
            last = (number, tier.title.clone());
        }
        if last.0 == 0 {
            return Err(ProfileError::NothingToClaim);
        }
        self.refund(&mut tx, player.as_uuid(), &total, "achievement")
            .await?;
        tx.commit().await?;
        Ok(AchievementClaim {
            reward: total,
            tier: last.0,
            title: last.1,
        })
    }

    async fn earned_titles(&self, player: PlayerId) -> Result<Vec<String>, ProfileError> {
        let claimed = self.claimed(player).await?;
        let mut titles = Vec::new();
        for def in achievements::catalogue() {
            for (i, tier) in def.tiers.iter().enumerate() {
                if let Some(title) = &tier.title
                    && claimed.iter().any(|(id, t)| {
                        *id == def.id && usize::try_from(*t).is_ok_and(|n| n == i + 1)
                    })
                {
                    titles.push(title.clone());
                }
            }
        }
        Ok(titles)
    }

    /// The player's own profile.
    pub async fn profile(&self, player: PlayerId) -> Result<ProfileView, ProfileError> {
        #[allow(clippy::type_complexity)]
        let row: Option<(
            String,
            bool,
            Option<String>,
            i16,
            String,
            i16,
            DateTime<Utc>,
        )> = sqlx::query_as(
            "SELECT display_name, name_set, title, avatar, bio, tutorial_step, created_at \
                 FROM players WHERE id = $1",
        )
        .bind(player.as_uuid())
        .fetch_optional(self.pool())
        .await?;
        let (display_name, name_set, title, avatar, bio, tutorial_step, joined) =
            row.ok_or(ProfileError::NotFound)?;
        let (google,): (bool,) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM account_links l JOIN players p ON p.user_id = l.user_id \
             WHERE p.id = $1 AND l.provider = 'google')",
        )
        .bind(player.as_uuid())
        .fetch_one(self.pool())
        .await?;
        let all = self.achievements(player).await?;
        let claimable = all
            .iter()
            .map(|a| {
                a.tiers
                    .iter()
                    .filter(|t| !t.claimed && a.progress >= t.threshold)
                    .count() as i64
            })
            .sum();
        let stats = self.stats(player).await?;
        Ok(ProfileView {
            player_id: player.as_uuid(),
            display_name,
            name_set,
            title,
            avatar,
            bio,
            tutorial_step,
            joined,
            stats,
            titles: self.earned_titles(player).await?,
            google_linked: google,
            claimable,
        })
    }

    /// What anyone may see of a player.
    pub async fn public_profile(&self, target: PlayerId) -> Result<PublicView, ProfileError> {
        #[allow(clippy::type_complexity)]
        let row: Option<(String, Option<String>, i16, String, DateTime<Utc>)> = sqlx::query_as(
            "SELECT display_name, title, avatar, bio, created_at FROM players WHERE id = $1",
        )
        .bind(target.as_uuid())
        .fetch_optional(self.pool())
        .await?;
        let (display_name, title, avatar, bio, joined) = row.ok_or(ProfileError::NotFound)?;
        let mut tiers: Vec<(usize, String)> = self
            .achievements(target)
            .await?
            .into_iter()
            .filter(|a| a.def.category == Category::Achievement)
            .map(|a| (a.tiers.iter().filter(|t| t.claimed).count(), a.def.name))
            .filter(|(n, _)| *n > 0)
            .collect();
        tiers.sort_by_key(|t| std::cmp::Reverse(t.0));
        Ok(PublicView {
            player_id: target.as_uuid(),
            display_name,
            title,
            avatar,
            bio,
            joined,
            stats: self.stats(target).await?,
            featured: tiers.into_iter().take(3).map(|(_, name)| name).collect(),
        })
    }

    /// Change the avatar, bio or title. A title has to be one the player has earned.
    pub async fn update_profile(
        &self,
        player: PlayerId,
        avatar: Option<i16>,
        bio: Option<&str>,
        title: Option<&str>,
    ) -> Result<(), ProfileError> {
        if let Some(a) = avatar {
            if !(0..AVATARS).contains(&a) {
                return Err(ProfileError::InvalidProfile("unknown avatar"));
            }
            sqlx::query("UPDATE players SET avatar = $2 WHERE id = $1")
                .bind(player.as_uuid())
                .bind(a)
                .execute(self.pool())
                .await?;
        }
        if let Some(bio) = bio {
            let bio = bio.trim();
            if bio.chars().count() > BIO_MAX || bio.chars().any(char::is_control) {
                return Err(ProfileError::InvalidProfile("the bio is too long"));
            }
            // a bio is held to the same blocklist as names
            if names::is_text_blocked(bio) {
                return Err(ProfileError::InvalidProfile("that bio is not allowed"));
            }
            sqlx::query("UPDATE players SET bio = $2 WHERE id = $1")
                .bind(player.as_uuid())
                .bind(bio)
                .execute(self.pool())
                .await?;
        }
        if let Some(title) = title {
            let title = title.trim();
            if title.is_empty() {
                sqlx::query("UPDATE players SET title = NULL WHERE id = $1")
                    .bind(player.as_uuid())
                    .execute(self.pool())
                    .await?;
            } else {
                if !self.earned_titles(player).await?.iter().any(|t| t == title) {
                    return Err(ProfileError::InvalidProfile(
                        "you have not earned that title",
                    ));
                }
                sqlx::query("UPDATE players SET title = $2 WHERE id = $1")
                    .bind(player.as_uuid())
                    .bind(title)
                    .execute(self.pool())
                    .await?;
            }
        }
        Ok(())
    }

    /// Remember how far the walkthrough got (it only moves forward).
    pub async fn set_tutorial_step(&self, player: PlayerId, step: i16) -> Result<(), ProfileError> {
        if !(0..=100).contains(&step) {
            return Err(ProfileError::InvalidProfile("unknown walkthrough step"));
        }
        sqlx::query("UPDATE players SET tutorial_step = GREATEST(tutorial_step, $2) WHERE id = $1")
            .bind(player.as_uuid())
            .bind(step)
            .execute(self.pool())
            .await?;
        if step >= 100 {
            self.profile_event(player, "tutorial.completed", json!({}))
                .await?;
        }
        Ok(())
    }

    /// Delete an account: the login stops working, the name is freed and the profile is wiped. Rows the world
    /// still refers to (land, buildings, history) stay, under "Former player".
    pub async fn delete_account(&self, user: Uuid, player: PlayerId) -> Result<(), ProfileError> {
        let mut tx = self.pool().begin().await?;
        sqlx::query(
            "UPDATE users SET username = 'deleted_' || replace(id::text, '-', ''), \
             username_lower = 'deleted_' || replace(id::text, '-', ''), password_hash = '!', \
             deleted_at = $2 WHERE id = $1",
        )
        .bind(user)
        .bind(self.now())
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE players SET display_name = 'Former player', name_key = NULL, name_set = FALSE, \
             title = NULL, bio = '' WHERE id = $1",
        )
        .bind(player.as_uuid())
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM account_links WHERE user_id = $1")
            .bind(user)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}
