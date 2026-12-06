//! Throughput / bandwidth / resource measurements against the real server
//! (loopback). Skipped unless STDB_* and STDB_CONTAINER are set.

use std::{
    process::Command,
    time::{Duration, Instant},
};

use serde_json::json;
use spacetimedb_sdk::Table;
use tol_stdb_client::{Session, module_bindings::*};

fn net_bytes(container: &str) -> (f64, f64) {
    let out = Command::new("docker")
        .args(["stats", "--no-stream", "--format", "{{.NetIO}}", container])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let parse = |s: &str| {
        let s = s.trim();
        let (num, unit) = s.split_at(s.find(|c: char| c.is_alphabetic()).unwrap());
        let n: f64 = num.trim().parse().unwrap();
        n * match unit {
            "B" => 1.0,
            "kB" => 1e3,
            "MB" => 1e6,
            "GB" => 1e9,
            _ => 1.0,
        }
    };
    let (rx, tx) = text.trim().split_once('/').unwrap();
    (parse(rx), parse(tx))
}

fn rss_kb() -> u64 {
    let pid = std::process::id().to_string();
    let out = Command::new("ps")
        .args(["-o", "rss=", "-p", &pid])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .unwrap_or(0)
}

#[test]
fn throughput_bandwidth_and_client_footprint() {
    let (Ok(url), Ok(db), Ok(owner), Ok(container)) = (
        std::env::var("STDB_URL"),
        std::env::var("STDB_DB"),
        std::env::var("STDB_OWNER_TOKEN"),
        std::env::var("STDB_CONTAINER"),
    ) else {
        eprintln!("STDB_* not set; skipping");
        return;
    };
    assert!(db.contains("test"));
    let session = Session::connect(&url, &db, None).unwrap();
    session.subscribe();
    let start = Instant::now();
    while !session.synced.load(std::sync::atomic::Ordering::SeqCst) {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
    let base = session.tile_count();
    let rss_before = rss_kb();
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .new_agent();
    let endpoint = format!("{url}/v1/database/{db}/call/apply_outbox_event");
    let n = 1_000;
    let (rx0, tx0) = net_bytes(&container);
    let t0 = Instant::now();
    for i in 0..n {
        let version = 1_000_000 + i64::from(i);
        let payload = json!({"entity": "tile", "op": "upsert", "id": format!("{i},77"), "version": version,
            "data": {"q": i, "r": 77, "owner": "00000000-0000-4000-8000-0000000000aa", "kingdom": null, "tile_class": "frontier"}});
        let body = json!([
            "state.tile",
            format!("perf-{}-{i}", t0.elapsed().as_nanos()),
            payload.to_string()
        ])
        .to_string();
        let mut r = agent
            .post(&endpoint)
            .header("Authorization", &format!("Bearer {owner}"))
            .header("Content-Type", "application/json")
            .send(body)
            .unwrap();
        assert_eq!(r.status(), 200);
        let _ = r.body_mut().read_to_string();
    }
    let sent = t0.elapsed();
    while session.tile_count() < base + n as usize {
        assert!(t0.elapsed() < Duration::from_secs(30), "subscriber lagging");
        std::thread::sleep(Duration::from_millis(5));
    }
    let delivered = t0.elapsed();
    std::thread::sleep(Duration::from_millis(500));
    let (rx1, tx1) = net_bytes(&container);
    eprintln!(
        "perf: {n} events in {sent:?} ({:.0} ev/s), subscriber caught up after {delivered:?}",
        f64::from(n) / sent.as_secs_f64()
    );
    eprintln!(
        "perf: server rx {:.0} B/event (reducer call), server tx {:.0} B/event (HTTP reply + subscription push)",
        (rx1 - rx0) / f64::from(n),
        (tx1 - tx0) / f64::from(n)
    );
    eprintln!(
        "perf: client RSS {} kB -> {} kB ({} rows held)",
        rss_before,
        rss_kb(),
        session.tile_count()
    );
    let _ = session.conn.db.tile_owner().count();
}
