use std::{env, net::SocketAddr, time::Duration};

use anyhow::{Context, bail};
use tol_config::{EconomyConfig, ProtectionConfig, WorldConfig};

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub app_env: String,
    pub bind_addr: SocketAddr,
    pub database_url: String,
    pub jwt_secret: String,
    pub jwt_ttl: Duration,
    /// Lifetime of a refresh token (each refresh issues a new one).
    pub refresh_ttl: Duration,
    pub world_name: String,
    pub world: WorldConfig,
    pub economy: EconomyConfig,
    pub protection: ProtectionConfig,
    pub cors_origins: Vec<String>,
    pub rate_limit_per_second: u64,
    pub rate_limit_burst: u32,
    pub log_json: bool,
    /// Google Play Games sign-in (off unless configured).
    pub google: crate::auth::google::GoogleMode,
    /// Present only when the SpacetimeDB mirror is enabled for clients.
    pub mirror: Option<MirrorLink>,
}

/// What the API needs to let a signed-in player link a SpacetimeDB identity.
#[derive(Debug, Clone)]
pub struct MirrorLink {
    pub secret: String,
    /// The URL clients connect to (may differ from the server-side URL).
    pub public_url: String,
    pub database: String,
    pub ttl: Duration,
}

impl MirrorLink {
    fn from_env() -> anyhow::Result<Option<Self>> {
        if env::var("SPACETIMEDB_ENABLED").as_deref() != Ok("true") {
            return Ok(None);
        }
        let secret = required("SPACETIMEDB_LINK_SECRET")?;
        if secret.len() < 32 {
            bail!("SPACETIMEDB_LINK_SECRET must be at least 32 bytes");
        }
        let url = required("SPACETIMEDB_URL")?;
        Ok(Some(Self {
            secret,
            public_url: env::var("SPACETIMEDB_PUBLIC_URL").unwrap_or(url),
            database: required("SPACETIMEDB_DATABASE")?,
            ttl: Duration::from_secs(parse_env("SPACETIMEDB_LINK_TTL_SECONDS", 300_i64)? as u64),
        }))
    }
}

impl AppConfig {
    pub fn from_env() -> anyhow::Result<Self> {
        dotenvy::dotenv().ok();

        let app_env = env::var("APP_ENV").unwrap_or_else(|_| "development".to_string());
        let database_url = required("DATABASE_URL")?;
        let jwt_secret = required("JWT_SECRET")?;
        if jwt_secret.len() < 32 {
            bail!("JWT_SECRET must be at least 32 bytes");
        }
        if app_env == "production" && jwt_secret.starts_with("dev-only") {
            bail!("refusing to start in production with the development JWT secret");
        }

        let bind_addr = env::var("API_BIND")
            .unwrap_or_else(|_| "0.0.0.0:8080".to_string())
            .parse()
            .context("API_BIND must be a valid socket address")?;

        let world = WorldConfig {
            seed: parse_env("WORLD_SEED", 42_i64)?,
            width: parse_env("WORLD_WIDTH", 256_i32)?,
            height: parse_env("WORLD_HEIGHT", 256_i32)?,
            chunk_size: parse_env("WORLD_CHUNK_SIZE", 16_i32)?,
        };
        world
            .validate()
            .context("invalid world configuration from environment")?;
        let economy = EconomyConfig::from_env().context("invalid economy configuration")?;
        let protection = ProtectionConfig::default();
        economy
            .validate()
            .context("invalid economy configuration")?;
        protection
            .validate()
            .context("invalid protection configuration")?;

        let cors_origins = env::var("CORS_ORIGINS")
            .unwrap_or_else(|_| "*".to_string())
            .split(',')
            .map(str::trim)
            .filter(|origin| !origin.is_empty())
            .map(ToString::to_string)
            .collect::<Vec<_>>();

        Ok(Self {
            app_env,
            bind_addr,
            database_url,
            jwt_secret,
            jwt_ttl: Duration::from_secs(parse_env("JWT_TTL_SECONDS", 60 * 60_i64)? as u64),
            refresh_ttl: Duration::from_secs(parse_env(
                "REFRESH_TTL_SECONDS",
                30 * 24 * 60 * 60_i64,
            )? as u64),
            world_name: env::var("WORLD_NAME").unwrap_or_else(|_| "The Open Lands".to_string()),
            world,
            economy,
            protection,
            cors_origins,
            rate_limit_per_second: parse_env("RATE_LIMIT_PER_SECOND", 20_u64)?,
            rate_limit_burst: parse_env("RATE_LIMIT_BURST", 40_u32)?,
            log_json: parse_env("LOG_JSON", false)?,
            google: crate::auth::google::GoogleMode::from_env()?,
            mirror: MirrorLink::from_env()?,
        })
    }

    #[must_use]
    pub fn cors_allows_any_origin(&self) -> bool {
        self.cors_origins.iter().any(|origin| origin == "*")
    }
}

fn required(name: &str) -> anyhow::Result<String> {
    env::var(name).with_context(|| format!("{name} must be set"))
}

fn parse_env<T>(name: &str, default: T) -> anyhow::Result<T>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    match env::var(name) {
        Ok(value) => value
            .parse()
            .map_err(|error| anyhow::anyhow!("{name} is invalid: {error}")),
        Err(env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(anyhow::anyhow!("{name} is invalid: {error}")),
    }
}
