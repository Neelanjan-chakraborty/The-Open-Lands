//! HTTP API for The Open Lands.
//!
//! The API owns authentication, player-facing reads, and eventually the
//! command endpoints that mutate the authoritative world. Terrain data comes
//! from [`tol_world`], which is the only path allowed to materialize chunks.

pub mod auth;
pub mod config;
pub mod error;
pub mod mirror;
pub mod presence;
pub mod resources;
mod routes;
pub mod state;
pub mod telemetry;

use std::{net::SocketAddr, sync::Arc};

use anyhow::Context;
use sqlx::postgres::PgPoolOptions;
use tol_world::{WorldService, ensure_world};

pub use crate::{config::AppConfig, state::AppState};

/// Build the HTTP/WebSocket application (also used by integration tests).
pub fn app(state: AppState) -> axum::Router {
    routes::router(state)
}

pub async fn run() -> anyhow::Result<()> {
    let config = Arc::new(AppConfig::from_env().context("invalid API configuration")?);
    telemetry::init(config.log_json);

    tracing::info!(env = %config.app_env, "starting The Open Lands API");

    let pool = PgPoolOptions::new()
        .max_connections(16)
        .min_connections(1)
        .acquire_timeout(std::time::Duration::from_secs(5))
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

    tracing::info!(
        world = %world.name,
        seed = world.seed,
        width = world.width,
        height = world.height,
        chunk_size = world.chunk_size,
        "world ready"
    );

    let service = WorldService::new(pool.clone(), world, config.economy.clone());
    match service.recover_live_battles().await {
        Ok(0) => {}
        Ok(count) => tracing::info!(count, "recovered unfinished live battles"),
        Err(error) => tracing::error!(error = ?error, "live battle recovery failed"),
    }
    let state = AppState::new(pool.clone(), Arc::clone(&config), service);
    let app = routes::router(state);

    let listener = tokio::net::TcpListener::bind(config.bind_addr)
        .await
        .with_context(|| format!("failed to bind {}", config.bind_addr))?;

    tracing::info!(addr = %config.bind_addr, "API listening");

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    .context("HTTP server failed")?;

    Ok(())
}
