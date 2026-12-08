//! Names, profiles, the walkthrough, achievements and linked sign-in.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::economy::ResourceAmountsDto;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NameCheckResponse {
    /// The name follows the rules.
    pub valid: bool,
    /// Nobody else has it (or a look-alike). Only meaningful when `valid`.
    pub available: bool,
    /// What is wrong, as a sentence to show.
    pub reason: Option<String>,
    /// Free names close to the one asked for, when it is taken.
    pub suggestions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetNameRequest {
    pub name: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default)]
pub struct ProfileStats {
    pub tiles: i64,
    pub buildings_built: i64,
    pub harvests: i64,
    pub troops_trained: i64,
    pub battles_won: i64,
    pub settlement_level: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileResponse {
    pub player_id: Uuid,
    pub display_name: String,
    pub name_set: bool,
    pub title: Option<String>,
    pub avatar: i16,
    pub bio: String,
    /// 0 = not started, 100 = finished.
    pub tutorial_step: i16,
    pub joined: DateTime<Utc>,
    pub stats: ProfileStats,
    /// Titles earned (claimed tiers that carry one).
    pub titles: Vec<String>,
    pub google_linked: bool,
    /// Tiers that can be claimed right now.
    pub claimable: i64,
}

/// What anyone may see of a player.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublicProfile {
    pub player_id: Uuid,
    pub display_name: String,
    pub title: Option<String>,
    pub avatar: i16,
    pub bio: String,
    pub joined: DateTime<Utc>,
    pub stats: ProfileStats,
    /// Names of the achievements with the most tiers claimed.
    pub featured: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UpdateProfileRequest {
    pub avatar: Option<i16>,
    pub bio: Option<String>,
    /// A title to wear; an empty string takes it off.
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TutorialRequest {
    pub step: i16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TierDto {
    pub threshold: i64,
    pub reward: ResourceAmountsDto,
    pub title: Option<String>,
    pub claimed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AchievementDto {
    pub id: String,
    pub name: String,
    pub description: String,
    /// "milestone" or "achievement".
    pub category: String,
    pub progress: i64,
    pub tiers: Vec<TierDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AchievementsResponse {
    pub achievements: Vec<AchievementDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimResponse {
    pub reward: ResourceAmountsDto,
    pub tier: i16,
    pub title: Option<String>,
}

/// The proof of a Google Play Games sign-in: the server auth code the device obtained.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoogleCodeRequest {
    pub code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthConfigResponse {
    /// Google sign-in is set up on this server.
    pub google: bool,
    /// The web client id the device asks Google for a server auth code with (`dev` in dev mode).
    #[serde(default)]
    pub google_client_id: Option<String>,
}

/// A Google sign-in: the usual session, plus the account's login for this device. The password is new on every
/// Google sign-in (the device keeps it, so the session can be renewed without Google).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoogleLoginResponse {
    pub auth: crate::auth::AuthResponse,
    pub username: String,
    pub password: String,
}
