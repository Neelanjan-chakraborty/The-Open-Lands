//! The profile endpoints over real HTTP: names, profile, Google link and login, account deletion.
//! Skipped unless `DATABASE_URL` is set.

use std::{net::SocketAddr, sync::Arc, time::Duration};

use chrono::{TimeDelta, Utc};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use tol_api::{AppConfig, AppState, auth::google::GoogleMode};
use tol_config::{EconomyConfig, ProtectionConfig, WorldConfig};
use tol_world::{ManualClock, WorldService, ensure_world};
use uuid::Uuid;

async fn boot() -> Option<String> {
    let url = std::env::var("DATABASE_URL").ok()?;
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(&url)
        .await
        .unwrap();
    sqlx::migrate!("../../database/migrations")
        .run(&pool)
        .await
        .unwrap();
    let world = ensure_world(
        &pool,
        &format!("pf-{}", Uuid::new_v4()),
        &WorldConfig::default(),
    )
    .await
    .unwrap();
    let clock = Arc::new(ManualClock::new(Utc::now() + TimeDelta::hours(25)));
    let service =
        WorldService::new(pool.clone(), world, EconomyConfig::default()).with_clock(clock);
    let config = AppConfig {
        app_env: "test".into(),
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        database_url: url,
        jwt_secret: "pf-test-secret-0123456789abcdef0123456789abcdef".into(),
        jwt_ttl: Duration::from_secs(3_600),
        refresh_ttl: Duration::from_secs(86_400),
        world_name: "pf".into(),
        world: WorldConfig::default(),
        economy: EconomyConfig::default(),
        protection: ProtectionConfig::default(),
        cors_origins: vec!["*".into()],
        rate_limit_per_second: 1_000,
        rate_limit_burst: 1_000,
        log_json: false,
        google: GoogleMode::Dev,
        mirror: None,
    };
    let app = tol_api::app(AppState::new(pool, Arc::new(config), service));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    Some(format!("http://{addr}/api/v1"))
}

/// One blocking HTTP call: (status, JSON body).
async fn call(method: &str, url: String, token: Option<&str>, body: Option<Value>) -> (u16, Value) {
    let (method, token) = (method.to_owned(), token.map(ToOwned::to_owned));
    tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let mut request = ureq::http::Request::builder()
            .method(method.as_str())
            .uri(&url);
        if let Some(token) = token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let mut response = match body {
            Some(json) => agent.run(
                request
                    .header("Content-Type", "application/json")
                    .body(json.to_string())
                    .unwrap(),
            ),
            None => agent.run(request.body(String::new()).unwrap()),
        }
        .unwrap();
        let status = response.status().as_u16();
        let text = response.body_mut().read_to_string().unwrap_or_default();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    })
    .await
    .unwrap()
}

async fn register(base: &str) -> (String, String, String) {
    let id = Uuid::new_v4().simple().to_string();
    let (username, password) = (format!("u{}", &id[..12]), format!("pw-{id}"));
    let (status, body) = call(
        "POST",
        format!("{base}/auth/register"),
        None,
        Some(json!({ "username": username, "password": password })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    (
        username,
        password,
        body["token"].as_str().unwrap().to_owned(),
    )
}

#[tokio::test]
async fn names_profile_google_and_deletion_work_over_http() {
    let Some(base) = boot().await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let (_, _, a) = register(&base).await;
    let (b_user, b_pass, b) = register(&base).await;
    let tag = &Uuid::new_v4().simple().to_string()[..6];
    let name = format!("Hero{tag}");

    // a new player is unnamed, the walkthrough has not started
    let (status, profile) = call("GET", format!("{base}/profile"), Some(&a), None).await;
    assert_eq!(status, 200, "{profile}");
    assert_eq!(profile["name_set"], false);
    assert_eq!(profile["tutorial_step"], 0);

    // checking and choosing a name
    let (_, check) = call("GET", format!("{base}/names/check?name=x!"), Some(&a), None).await;
    assert_eq!(check["valid"], false);
    let (_, check) = call(
        "GET",
        format!("{base}/names/check?name={name}"),
        Some(&a),
        None,
    )
    .await;
    assert_eq!(
        (check["valid"].as_bool(), check["available"].as_bool()),
        (Some(true), Some(true))
    );
    let (status, _) = call(
        "POST",
        format!("{base}/player/name"),
        Some(&a),
        Some(json!({ "name": name })),
    )
    .await;
    assert_eq!(status, 200);
    let (status, taken) = call(
        "POST",
        format!("{base}/player/name"),
        Some(&b),
        Some(json!({ "name": name.to_uppercase() })),
    )
    .await;
    assert_eq!(
        (status, taken["error"]["code"].as_str()),
        (409, Some("NAME_TAKEN"))
    );
    let (status, bad) = call(
        "POST",
        format!("{base}/player/name"),
        Some(&b),
        Some(json!({ "name": "ab" })),
    )
    .await;
    assert_eq!(
        (status, bad["error"]["code"].as_str()),
        (422, Some("INVALID_NAME"))
    );

    // the walkthrough step and the public profile
    let (status, profile) = call(
        "POST",
        format!("{base}/profile/tutorial"),
        Some(&a),
        Some(json!({ "step": 100 })),
    )
    .await;
    assert_eq!(
        (status, profile["tutorial_step"].as_i64()),
        (200, Some(100))
    );
    let id = profile["player_id"].as_str().unwrap().to_owned();
    let (status, public) = call(
        "GET",
        format!("{base}/players/{id}/profile"),
        Some(&b),
        None,
    )
    .await;
    assert_eq!(
        (status, public["display_name"].as_str()),
        (200, Some(name.as_str()))
    );
    let (_, list) = call("GET", format!("{base}/achievements"), Some(&a), None).await;
    assert!(list["achievements"].as_array().unwrap().len() >= 6);
    let (status, claim) = call(
        "POST",
        format!("{base}/achievements/tutorial/claim"),
        Some(&a),
        None,
    )
    .await;
    assert_eq!((status, claim["title"].as_str()), (200, Some("Settler")));
    let (status, again) = call(
        "POST",
        format!("{base}/achievements/tutorial/claim"),
        Some(&a),
        None,
    )
    .await;
    assert_eq!(
        (status, again["error"]["code"].as_str()),
        (409, Some("NOTHING_TO_CLAIM"))
    );

    // Google (dev codes): link A, sign in as A from "another device", B cannot take the same Google account
    let (_, config) = call("GET", format!("{base}/auth/config"), None, None).await;
    assert_eq!(config["google"], true);
    let code = format!("dev:g{tag}");
    let (status, linked) = call(
        "POST",
        format!("{base}/profile/google"),
        Some(&a),
        Some(json!({ "code": code })),
    )
    .await;
    assert_eq!(
        (status, linked["google_linked"].as_bool()),
        (200, Some(true))
    );
    let (status, session) = call(
        "POST",
        format!("{base}/auth/google/login"),
        None,
        Some(json!({ "code": code })),
    )
    .await;
    assert_eq!(status, 200, "{session}");
    assert_eq!(
        session["auth"]["player"]["display_name"].as_str(),
        Some(name.as_str())
    );
    // the device gets a working login for the account
    let (status, again) = call(
        "POST",
        format!("{base}/auth/login"),
        None,
        Some(json!({ "username": session["username"], "password": session["password"] })),
    )
    .await;
    assert_eq!(status, 200, "{again}");
    let (status, conflict) = call(
        "POST",
        format!("{base}/profile/google"),
        Some(&b),
        Some(json!({ "code": code })),
    )
    .await;
    assert_eq!(
        (status, conflict["error"]["code"].as_str()),
        (409, Some("CONFLICT"))
    );
    let (status, none) = call(
        "POST",
        format!("{base}/auth/google/login"),
        None,
        Some(json!({ "code": "dev:nobody" })),
    )
    .await;
    assert_eq!(status, 404, "{none}");
    let (status, _) = call(
        "POST",
        format!("{base}/auth/google/login"),
        None,
        Some(json!({ "code": "garbage" })),
    )
    .await;
    assert_eq!(status, 409);

    // deleting B: the login stops working
    let (status, _) = call("DELETE", format!("{base}/player"), Some(&b), None).await;
    assert_eq!(status, 204);
    let (status, _) = call(
        "POST",
        format!("{base}/auth/login"),
        None,
        Some(json!({ "username": b_user, "password": b_pass })),
    )
    .await;
    assert_eq!(status, 401);
}

#[tokio::test]
async fn refresh_tokens_rotate_and_a_reused_token_revokes_the_session() {
    let Some(base) = boot().await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let id = Uuid::new_v4().simple().to_string();
    let (status, body) = call(
        "POST",
        format!("{base}/auth/register"),
        None,
        Some(json!({ "username": format!("r{}", &id[..12]), "password": format!("pw-{id}") })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let first = body["refresh_token"]
        .as_str()
        .expect("refresh token")
        .to_owned();

    // Rotation: a new pair, and the new access token works.
    let (status, body) = call(
        "POST",
        format!("{base}/auth/refresh"),
        None,
        Some(json!({ "refresh_token": first })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let second = body["refresh_token"].as_str().unwrap().to_owned();
    assert_ne!(first, second);
    let access = body["token"].as_str().unwrap().to_owned();
    let (status, _) = call("GET", format!("{base}/profile"), Some(&access), None).await;
    assert_eq!(status, 200);

    // Replaying the rotated token is theft: the whole family dies, including `second`.
    let (status, _) = call(
        "POST",
        format!("{base}/auth/refresh"),
        None,
        Some(json!({ "refresh_token": first })),
    )
    .await;
    assert_eq!(status, 401);
    let (status, _) = call(
        "POST",
        format!("{base}/auth/refresh"),
        None,
        Some(json!({ "refresh_token": second })),
    )
    .await;
    assert_eq!(status, 401, "reuse revoked the family");

    // Logout revokes a fresh family.
    let (_, body) = call(
        "POST",
        format!("{base}/auth/login"),
        None,
        Some(json!({ "username": format!("r{}", &id[..12]), "password": format!("pw-{id}") })),
    )
    .await;
    let third = body["refresh_token"].as_str().unwrap().to_owned();
    let (status, _) = call(
        "POST",
        format!("{base}/auth/logout"),
        None,
        Some(json!({ "refresh_token": third })),
    )
    .await;
    assert_eq!(status, 204);
    let (status, _) = call(
        "POST",
        format!("{base}/auth/refresh"),
        None,
        Some(json!({ "refresh_token": third })),
    )
    .await;
    assert_eq!(status, 401);
}
