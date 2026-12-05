//! Authoritative world storage and chunk materialization.
//!
//! The service is the only code path allowed to create or mutate persisted
//! world terrain. Terrain is deterministic from the world seed, so chunk
//! materialization is idempotent and safe to retry.

mod error;
mod record;
mod service;

pub use error::{TerritoryError, WorldError};
pub use record::WorldRecord;
pub use service::{ClaimOutcome, FoundSettlementOutcome, WorldService};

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
