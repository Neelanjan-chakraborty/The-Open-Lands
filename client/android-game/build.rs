//! Guard: the live-state link (`TOL_LIVE_*`) is a development credential baked
//! into the binary. Refuse to build it into a release artifact unless the
//! developer says so explicitly (`TOL_LIVE_ALLOW_DEV=1`), so it cannot ship by
//! accident. Production clients must fetch a link from `POST /api/v1/mirror/link`.

fn main() {
    for var in [
        "TOL_LIVE_URL",
        "TOL_LIVE_DB",
        "TOL_LIVE_PLAYER",
        "TOL_LIVE_EXPIRES",
        "TOL_LIVE_MAC",
        "TOL_LIVE_ALLOW_DEV",
    ] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    let baked = std::env::var_os("TOL_LIVE_MAC").is_some();
    let release = std::env::var("PROFILE").as_deref() == Ok("release");
    let allowed = std::env::var("TOL_LIVE_ALLOW_DEV").as_deref() == Ok("1");
    if baked && release && !allowed {
        panic!(
            "TOL_LIVE_* would bake a development credential into a release build. \
             Unset them, or set TOL_LIVE_ALLOW_DEV=1 for a local device test build \
             (never for a build you distribute)."
        );
    }
}
