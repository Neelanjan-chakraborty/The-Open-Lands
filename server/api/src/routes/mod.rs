use axum::{
    Router,
    extract::{DefaultBodyLimit, State},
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
pub mod completion;
pub mod economy;
pub mod health;
pub mod live;
pub mod military;
pub mod player;
pub mod profile;
pub mod social;
pub mod territory;
pub mod world;
pub mod world_state;
pub mod world_ws;

/// Writes that change what other players can see: after one succeeds, every connected client is told to look again.
async fn announce_changes(
    State(state): State<AppState>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let visible_write = request.method() != axum::http::Method::GET
        && [
            "/harvest",
            "/buildings",
            "/construction",
            "/settlements",
            "/armies",
            "/territory",
            "/economy",
        ]
        .iter()
        .any(|p| request.uri().path().starts_with(&format!("/api/v1{p}")));
    let response = next.run(request).await;
    if visible_write && response.status().is_success() {
        state.presence.mark_dirty();
    }
    response
}

pub fn router(state: AppState) -> Router {
    // `per_second(n)` in tower_governor means one request every n *seconds*; the setting is requests per second,
    // so replenish one every 1000/n milliseconds.
    let replenish_ms = (1000 / state.config.rate_limit_per_second.max(1)).max(1);
    let governor_config = GovernorConfigBuilder::default()
        .per_millisecond(replenish_ms)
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
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            announce_changes,
        ))
        .layer(middleware)
        .layer(DefaultBodyLimit::max(256 * 1024))
        .with_state(state)
}

fn api_routes() -> Router<AppState> {
    Router::new()
        .route("/auth/register", post(auth::register))
        .route("/auth/login", post(auth::login))
        .route("/auth/refresh", post(auth::refresh_session))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/config", get(profile::auth_config))
        .route("/auth/google/login", post(profile::google_login))
        .route("/player/profile", get(player::profile))
        .route(
            "/profile",
            get(profile::my_profile).put(profile::update_profile),
        )
        .route("/profile/tutorial", post(profile::set_tutorial))
        .route("/profile/google", post(profile::google_link))
        .route("/players/{id}/profile", get(profile::public_profile))
        .route("/names/check", get(profile::check_name))
        .route("/player/name", post(profile::set_name))
        .route("/player", delete(profile::delete_account))
        .route("/achievements", get(profile::achievements))
        .route("/achievements/{id}/claim", post(profile::claim))
        .route("/player/resources", get(economy::resources))
        .route("/economy", get(economy::snapshot))
        .route("/economy/collect", post(economy::collect))
        .route("/economy/claims/collect", post(economy::collect_claims))
        .route("/harvest", post(economy::harvest))
        .route("/harvested", get(economy::depleted_props))
        .route("/live/world", get(world_ws::world_socket))
        .route("/traffic", get(economy::traffic))
        .route("/buildings", get(economy::buildings).post(economy::build))
        .route("/buildings/{id}", delete(economy::demolish))
        .route("/buildings/{id}/upgrade", post(economy::upgrade_building))
        .route("/buildings/{id}/repair", post(economy::repair_building))
        .route("/buildings/{id}/move", post(economy::move_building))
        .route("/settlements/me/upgrade", post(economy::upgrade_settlement))
        .route("/settlements/me/relocate", post(economy::relocate))
        .route("/construction", get(economy::construction))
        .route("/construction/{id}", delete(economy::cancel))
        .route("/settlements", post(territory::found_settlement))
        .route("/settlements/me", get(territory::my_settlement))
        .route("/armies", get(military::list))
        .route("/armies/{id}", delete(military::disband))
        .route("/armies/{id}/merge", post(military::merge))
        .route("/training", get(military::training).post(military::train))
        .route("/training/{id}", delete(military::cancel_training))
        .route("/armies/{id}/move", post(military::move_army))
        .route("/battles/live/ws", get(live::battle_socket))
        .route("/battles", get(military::battles))
        .route("/battles/{id}", get(military::battle))
        .route(
            "/chat/messages",
            get(social::messages).post(social::post_message),
        )
        .route("/chat/messages/{id}/report", post(social::report))
        .route("/dm", get(social::dm_threads))
        .route("/dm/{player}/accept", post(social::dm_accept))
        .route("/dm/{player}/block", post(social::dm_block))
        .route("/dm/{player}/unblock", post(social::dm_unblock))
        .route("/alliances", get(social::alliances))
        .route("/alliances/proposals", post(social::propose_alliance))
        .route(
            "/alliances/proposals/{id}/accept",
            post(social::accept_alliance),
        )
        .route(
            "/alliances/proposals/{id}/answer",
            post(social::answer_proposal),
        )
        .route("/alliances/{id}/dissolve", post(social::dissolve))
        .route("/alliances/{id}/break", post(social::break_alliance))
        .route("/leaderboards/{board}", get(social::leaderboard))
        .route(
            "/leaderboards/combat/history",
            get(completion::combat_ranking),
        )
        .route("/combat/history", get(completion::my_history))
        .route("/combat/stats", get(completion::my_stats))
        .route("/kingdoms/{id}/combat", get(completion::kingdom_history))
        .route("/wars/{id}/report", get(completion::war_report))
        .route("/vision", get(completion::vision))
        .route("/mirror/link", post(completion::mirror_link))
        .route("/alliances/{id}/vision", post(completion::set_vision))
        .route("/alliances/{id}/defence", post(completion::set_defence))
        .route(
            "/alliances/{id}/defence/request",
            post(completion::request_defence),
        )
        .route("/vassalage/tribute", get(completion::tribute))
        .route(
            "/kingdoms/me/vassals/{id}/tribute",
            post(completion::adjust_tribute),
        )
        .route(
            "/kingdoms/me/vassals/{id}/release",
            post(completion::release_vassal),
        )
        .route(
            "/kingdoms/me/policies",
            get(completion::policies).post(completion::set_policy),
        )
        .route("/kingdoms/me/policies/log", get(completion::policy_log))
        .route("/homeland", get(world_state::homeland))
        .route("/provinces", get(world_state::provinces))
        .route("/provinces/{q}/{r}", get(world_state::province))
        .route("/provinces/{q}/{r}/scout", post(world_state::scout))
        .route("/territory/abandon", post(world_state::abandon))
        .route(
            "/sieges",
            get(world_state::sieges).post(world_state::start_siege),
        )
        .route("/chronicle", get(world_state::chronicle))
        .route("/kingdoms", post(world_state::create_kingdom))
        .route("/kingdoms/me", get(world_state::my_kingdom))
        .route("/kingdoms/me/invite", post(world_state::invite))
        .route("/kingdoms/me/leave", post(world_state::leave))
        .route("/kingdoms/me/independence", post(world_state::independence))
        .route(
            "/kingdoms/me/governors",
            post(world_state::appoint_governor),
        )
        .route(
            "/kingdoms/me/vassalage/break",
            post(world_state::break_vassalage),
        )
        .route(
            "/kingdoms/invites/{id}/accept",
            post(world_state::accept_invite),
        )
        .route("/kingdoms/{id}", get(world_state::kingdom))
        .route(
            "/wars",
            get(world_state::wars).post(world_state::declare_war),
        )
        .route(
            "/treaties",
            get(world_state::treaties).post(world_state::propose_treaty),
        )
        .route("/treaties/{id}/accept", post(world_state::accept_treaty))
        .route("/treaties/{id}/decline", post(world_state::decline_treaty))
        .route("/territory", get(territory::territory))
        .route("/territory/claims", post(territory::claim_tile))
        .route("/territory/hives", post(territory::claim_hive))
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
