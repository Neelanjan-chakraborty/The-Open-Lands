use std::time::Duration;

use anyhow::{Context, bail};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tol_config::{EconomyConfig, WorldConfig};
use tol_world::{
    HttpTransport, LogSink, Mirror, OutboxSink, SpacetimeConfig, SpacetimeSink, WorldService,
    ensure_world,
};
use tracing_subscriber::EnvFilter;
use uuid::Uuid;

#[derive(Debug, Clone)]
struct SchedulerConfig {
    database_url: String,
    world_name: String,
    world: WorldConfig,
    tick_interval: Duration,
    event_retention_days: i32,
    run_once: bool,
}

impl SchedulerConfig {
    fn from_env() -> anyhow::Result<Self> {
        dotenvy::dotenv().ok();

        let database_url =
            std::env::var("DATABASE_URL").context("DATABASE_URL must be set for the scheduler")?;
        let world = WorldConfig {
            seed: parse_env("WORLD_SEED", 42_i64)?,
            width: parse_env("WORLD_WIDTH", 256_i32)?,
            height: parse_env("WORLD_HEIGHT", 256_i32)?,
            chunk_size: parse_env("WORLD_CHUNK_SIZE", 16_i32)?,
        };
        world.validate().context("invalid world configuration")?;

        let tick_seconds = parse_env("TICK_INTERVAL_SECONDS", 30_u64)?;
        if tick_seconds == 0 {
            bail!("TICK_INTERVAL_SECONDS must be greater than zero");
        }
        let event_retention_days = parse_env("EVENT_RETENTION_DAYS", 90_i32)?;
        if event_retention_days < 1 {
            bail!("EVENT_RETENTION_DAYS must be at least 1");
        }

        Ok(Self {
            database_url,
            world_name: std::env::var("WORLD_NAME")
                .unwrap_or_else(|_| "The Open Lands".to_string()),
            world,
            tick_interval: Duration::from_secs(tick_seconds),
            event_retention_days,
            run_once: parse_env("RUN_ONCE", false)?,
        })
    }
}

#[derive(Debug, Default)]
struct TickStats {
    expired_protections: u64,
    materialized_chunks: i64,
    materialized_tiles: i64,
    players: i64,
    settlements: i64,
    pruned_events: u64,
    completed_players: usize,
    trained_players: usize,
    ruined_players: usize,
    resolved_arrivals: usize,
    sieges_completed: usize,
    kingdoms_collapsed: usize,
    repairs: usize,
    outbox_delivered: usize,
    outbox_failed: usize,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("tol_scheduler=info")),
        )
        .init();

    let config = SchedulerConfig::from_env().context("invalid scheduler configuration")?;

    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect(&config.database_url)
        .await
        .context("failed to connect to PostgreSQL")?;

    sqlx::migrate!("../../database/migrations")
        .run(&pool)
        .await
        .context("failed to run database migrations")?;

    let world = ensure_world(&pool, &config.world_name, &config.world)
        .await
        .context("failed to ensure the default world")?;

    let service = WorldService::new(
        pool.clone(),
        world.clone(),
        EconomyConfig::from_env().context("invalid economy configuration")?,
    );

    tracing::info!(
        world = %world.name,
        world_id = %world.id,
        tick_seconds = config.tick_interval.as_secs(),
        "scheduler started"
    );

    if config.run_once {
        let stats = tick(&pool, &service, world.id, config.event_retention_days).await?;
        tracing::info!(
            expired_protections = stats.expired_protections,
            materialized_chunks = stats.materialized_chunks,
            materialized_tiles = stats.materialized_tiles,
            players = stats.players,
            settlements = stats.settlements,
            pruned_events = stats.pruned_events,
            completed_players = stats.completed_players,
            trained_players = stats.trained_players,
            ruined_players = stats.ruined_players,
            resolved_arrivals = stats.resolved_arrivals,
            sieges_completed = stats.sieges_completed,
            kingdoms_collapsed = stats.kingdoms_collapsed,
            repairs = stats.repairs,
            outbox_delivered = stats.outbox_delivered,
            outbox_failed = stats.outbox_failed,
            "single scheduler tick complete"
        );
        return Ok(());
    }

    let mut interval = tokio::time::interval(config.tick_interval);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                tracing::info!("shutdown requested");
                break;
            }
            _ = interval.tick() => {
                match tick(&pool, &service, world.id, config.event_retention_days).await {
                    Ok(stats) => tracing::info!(
                        expired_protections = stats.expired_protections,
                        materialized_chunks = stats.materialized_chunks,
                        materialized_tiles = stats.materialized_tiles,
                        players = stats.players,
                        settlements = stats.settlements,
                        pruned_events = stats.pruned_events,
                        completed_players = stats.completed_players,
                        trained_players = stats.trained_players,
                        ruined_players = stats.ruined_players,
            trained_players = stats.trained_players,
            ruined_players = stats.ruined_players,
                        resolved_arrivals = stats.resolved_arrivals,
                        sieges_completed = stats.sieges_completed,
                        kingdoms_collapsed = stats.kingdoms_collapsed,
                        repairs = stats.repairs,
                        outbox_delivered = stats.outbox_delivered,
                        outbox_failed = stats.outbox_failed,
            sieges_completed = stats.sieges_completed,
            kingdoms_collapsed = stats.kingdoms_collapsed,
            repairs = stats.repairs,
            outbox_delivered = stats.outbox_delivered,
            outbox_failed = stats.outbox_failed,
            resolved_arrivals = stats.resolved_arrivals,
            sieges_completed = stats.sieges_completed,
            kingdoms_collapsed = stats.kingdoms_collapsed,
            repairs = stats.repairs,
            outbox_delivered = stats.outbox_delivered,
            outbox_failed = stats.outbox_failed,
            completed_players = stats.completed_players,
            trained_players = stats.trained_players,
            ruined_players = stats.ruined_players,
            resolved_arrivals = stats.resolved_arrivals,
            sieges_completed = stats.sieges_completed,
            kingdoms_collapsed = stats.kingdoms_collapsed,
            repairs = stats.repairs,
            outbox_delivered = stats.outbox_delivered,
            outbox_failed = stats.outbox_failed,
                        "scheduler tick complete"
                    ),
                    Err(error) => tracing::error!(error = ?error, "scheduler tick failed"),
                }
            }
        }
    }

    Ok(())
}

async fn tick(
    pool: &PgPool,
    service: &WorldService,
    world_id: Uuid,
    event_retention_days: i32,
) -> anyhow::Result<TickStats> {
    let expired_protections = sqlx::query(
        r#"
        UPDATE world_tiles
        SET protected_until = NULL
        WHERE protected_until IS NOT NULL AND protected_until <= now()
        "#,
    )
    .execute(pool)
    .await
    .context("failed to expire tile protections")?
    .rows_affected();

    let materialized_chunks = count(
        pool,
        "SELECT count(*) FROM world_chunks WHERE world_id = $1",
        world_id,
    )
    .await?;
    let materialized_tiles = count(
        pool,
        "SELECT count(*) FROM world_tiles WHERE world_id = $1",
        world_id,
    )
    .await?;
    let players = count(
        pool,
        "SELECT count(*) FROM players WHERE world_id = $1",
        world_id,
    )
    .await?;
    let settlements = count(
        pool,
        "SELECT count(*) FROM settlements WHERE world_id = $1",
        world_id,
    )
    .await?;

    let pruned_events =
        sqlx::query("DELETE FROM game_events WHERE created_at < now() - make_interval(days => $1)")
            .bind(event_retention_days)
            .execute(pool)
            .await
            .context("failed to prune old game events")?
            .rows_affected();

    let completed_players = service
        .complete_due_for_all(500)
        .await
        .context("failed to complete due construction")?;

    let trained_players = service
        .complete_training_for_all(500)
        .await
        .context("failed to complete due training")?;

    let ruined_players = service
        .ruin_neglected_for_all(500)
        .await
        .context("failed to ruin neglected buildings")?;

    let resolved_arrivals = service
        .resolve_due_arrivals()
        .await
        .context("failed to resolve army arrivals")?;

    service
        .recover_live_battles()
        .await
        .context("failed to recover live battles")?;
    let sieges_completed = service
        .complete_due_sieges()
        .await
        .context("failed to complete sieges")?;
    let kingdoms_collapsed = service
        .maintain_kingdoms()
        .await
        .context("failed to maintain kingdoms")?;
    let repairs = service
        .reconcile()
        .await
        .context("failed to reconcile ownership")?
        .repairs
        .len();
    let dispatched = service
        .dispatch_outbox(sink().as_ref(), 200)
        .await
        .context("failed to dispatch the outbox")?;

    // Optional: compare PostgreSQL with the mirror (and repair, if enabled).
    // Runs at most once per `SPACETIMEDB_RECONCILE_EVERY_SECONDS`.
    if let Some(config) = SpacetimeConfig::from_env()
        && std::env::var("SPACETIMEDB_RECONCILE").as_deref() == Ok("true")
        && reconcile_due()
    {
        let repair = std::env::var("SPACETIMEDB_REPAIR").as_deref() == Ok("true");
        let mirror = Mirror::new(
            config,
            HttpTransport::new(std::time::Duration::from_secs(10)),
        );
        match service.reconcile_mirror(&mirror, repair).await {
            Ok(report) => tracing::info!(
                run = %report.run_id,
                discrepancies = report.discrepancies.len(),
                repaired = report.repaired,
                repair_failed = report.repair_failed,
                repair,
                "mirror reconciliation finished"
            ),
            // A mirror outage must not stop the game's own maintenance.
            Err(error) => tracing::warn!(%error, "mirror reconciliation failed"),
        }
    }

    Ok(TickStats {
        expired_protections,
        materialized_chunks,
        materialized_tiles,
        players,
        settlements,
        pruned_events,
        completed_players,
        trained_players,
        ruined_players,
        resolved_arrivals,
        sieges_completed,
        kingdoms_collapsed,
        repairs,
        outbox_delivered: dispatched.delivered,
        outbox_failed: dispatched.failed,
    })
}

async fn count(pool: &PgPool, query: &'static str, world_id: Uuid) -> anyhow::Result<i64> {
    let (count,): (i64,) = sqlx::query_as(query)
        .bind(world_id)
        .fetch_one(pool)
        .await
        .with_context(|| format!("failed to run count query: {query}"))?;
    Ok(count)
}

fn parse_env<T>(name: &str, default: T) -> anyhow::Result<T>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    match std::env::var(name) {
        Ok(value) => value
            .parse()
            .map_err(|error| anyhow::anyhow!("{name} is invalid: {error}")),
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(anyhow::anyhow!("{name} is invalid: {error}")),
    }
}

/// Rate limit for reconciliation (a full comparison reads every mirrored row).
fn reconcile_due() -> bool {
    use std::sync::atomic::{AtomicI64, Ordering};
    static LAST: AtomicI64 = AtomicI64::new(0);
    let every: i64 = std::env::var("SPACETIMEDB_RECONCILE_EVERY_SECONDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
    let last = LAST.load(Ordering::Relaxed);
    if now - last >= every {
        LAST.store(now, Ordering::Relaxed);
        true
    } else {
        false
    }
}

/// The SpacetimeDB mirror when `SPACETIMEDB_ENABLED=true`, otherwise a log sink.
fn sink() -> Box<dyn OutboxSink> {
    match SpacetimeConfig::from_env() {
        Some(config) => Box::new(SpacetimeSink::new(
            config,
            HttpTransport::new(std::time::Duration::from_secs(5)),
        )),
        None => Box::new(LogSink),
    }
}
