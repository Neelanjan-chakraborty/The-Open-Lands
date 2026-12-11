//! Authoritative world storage and chunk materialization.
//!
//! The service is the only code path allowed to create or mutate persisted
//! world terrain. Terrain is deterministic from the world seed, so chunk
//! materialization is idempotent and safe to retry.

mod chronicle;
mod clock;
mod economy;
mod error;
mod harvest;
mod history;
mod kingdom;
mod live;
mod military;
mod mirror;
mod outbox;
mod policy;
mod profile;
mod record;
mod service;
mod social;
mod spacetime;
mod territory;
mod traffic;
mod training;
mod tribute;
mod vision;

pub use chronicle::ChronicleRow;
pub use clock::{Clock, ManualClock, SystemClock};
pub use economy::{CancelOutcome, CollectOutcome, CommandOutcome, EconomySnapshot, StockView};
pub use error::{
    AllyError, ConquestError, EconomyError, KingdomError, MilitaryError, SocialError,
    TerritoryError, WorldError,
};
pub use harvest::DepletedProp;
pub use history::{HistoryRow, LifetimeStats, Period, RankRow, Scope, WarSideRow};
pub use kingdom::{KingdomView, MemberView, TreatyRow, WarRow};
pub use live::{LiveRegistry, LiveView, PresenceGuard};
pub use military::RecruitOutcome;
pub use mirror::{Discrepancy, ENTITIES, Mirror, MirrorReport, ReconcileError, canonical, digest};
pub use outbox::{DispatchReport, LogSink, OutboxSink};
pub use policy::{PolicyLogRow, PolicyView};
pub use profile::{
    AchievementClaim, AchievementView, NameCheck, ProfileError, ProfileView, PublicView, Stats,
    TierView,
};
pub use record::WorldRecord;
pub use service::{ClaimOutcome, FoundSettlementOutcome, HiveOutcome, WorldService};
pub use social::DmThreadRow;
pub use social::{AllianceProposalRow, AllianceRow, Board, ChatRow, ChatTarget, LeaderboardEntry};
pub use spacetime::{HttpTransport, SpacetimeConfig, SpacetimeSink, Transport, event_args};
pub use territory::{HomelandView, ProvinceView, ReconcileReport, SiegeRow};
pub use training::{TrainingBatch, TrainingOutcome};
pub use tribute::TributeRow;
pub use vision::{
    IntelEntry, PlayerTag, VisibleArmy, VisibleBuilding, VisibleSettlement, VisibleTile,
    VisionLevel, VisionView,
};

use sqlx::PgPool;
use tol_config::WorldConfig;

/// Ensure the configured default world exists, returning the authoritative
/// row. On first startup the row is created from `config`; afterwards the
/// database values win so changing environment defaults cannot silently reshape
/// an existing persistent world.
pub async fn ensure_world(
    pool: &PgPool,
    name: &str,
    config: &WorldConfig,
) -> Result<WorldRecord, WorldError> {
    record::ensure_world(pool, name, config).await
}
