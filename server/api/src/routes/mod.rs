use axum::{
    Router,
    extract::DefaultBodyLimit,
    http::{HeaderName, HeaderValue, Method, header},
    routing::{delete, get, post},
};
use tower::ServiceBuilder;
use tower_governor::{
    GovernorLayer, governor::GovernorConfigBuilder, key_extractor::SmartIpKeyExtractor,
};
use tower_http::{
    cors::CorsLayer,
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
    trace::TraceLayer,
};

use crate::{config::AppConfig, state::AppState};

pub mod auth;
pub mod economy;
pub mod health;
pub mod military;
pub mod player;
pub mod territory;
pub mod world;

pub fn router(state: AppState) -> Router {
    let governor_config = GovernorConfigBuilder::default()
        .per_second(state.config.rate_limit_per_second)
        .burst_size(state.config.rate_limit_burst)
        .key_extractor(SmartIpKeyExtractor)
        .finish()
        .expect("rate limit configuration is static and valid");

    let request_id_header = HeaderName::from_static("x-request-id");

    let middleware = ServiceBuilder::new()
        .layer(SetRequestIdLayer::new(
            request_id_header.clone(),
            MakeRequestUuid,
        ))
        .layer(PropagateRequestIdLayer::new(request_id_header))
        .layer(TraceLayer::new_for_http())
        .layer(cors_layer(&state.config))
        .layer(GovernorLayer::new(governor_config));

    Router::new()
        .route("/health", get(health::health))
        .route("/health/ready", get(health::ready))
        .nest("/api/v1", api_routes())
        .layer(middleware)
        .layer(DefaultBodyLimit::max(256 * 1024))
        .with_state(state)
}

fn api_routes() -> Router<AppState> {
    Router::new()
        .route("/auth/register", post(auth::register))
        .route("/auth/login", post(auth::login))
        .route("/player/profile", get(player::profile))
        .route("/player/resources", get(economy::resources))
        .route("/economy", get(economy::snapshot))
        .route("/economy/collect", post(economy::collect))
        .route("/buildings", get(economy::buildings).post(economy::build))
        .route("/buildings/{id}", delete(economy::demolish))
        .route("/buildings/{id}/upgrade", post(economy::upgrade_building))
        .route("/settlements/me/upgrade", post(economy::upgrade_settlement))
        .route("/settlements/me/relocate", post(economy::relocate))
        .route("/construction", get(economy::construction))
        .route("/construction/{id}", delete(economy::cancel))
        .route("/settlements", post(territory::found_settlement))
        .route("/settlements/me", get(territory::my_settlement))
        .route("/armies", get(military::list).post(military::recruit))
        .route("/armies/{id}", delete(military::disband))
        .route("/armies/{id}/reinforce", post(military::reinforce))
        .route("/armies/{id}/move", post(military::move_army))
        .route("/battles", get(military::battles))
        .route("/battles/{id}", get(military::battle))
        .route("/territory", get(territory::territory))
        .route("/territory/claims", post(territory::claim_tile))
        .route("/world", get(world::world_info))
        .route("/world/chunks", get(world::chunks))
        .route("/world/tiles", get(world::tile))
}

fn cors_layer(config: &AppConfig) -> CorsLayer {
    if config.cors_allows_any_origin() {
        return CorsLayer::permissive();
    }

    let origins = config
        .cors_origins
        .iter()
        .filter_map(|origin| origin.parse::<HeaderValue>().ok())
        .collect::<Vec<_>>();

    CorsLayer::new()
        .allow_origin(origins)
        .allow_methods([Method::GET, Method::POST, Method::DELETE, Method::OPTIONS])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE])
}
