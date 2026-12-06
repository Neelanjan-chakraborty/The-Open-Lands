//! On-device probe: connects like the game client would and reports what a
//! phone actually sees (connect/sync time, round-trip latency, update rate,
//! bytes, CPU, memory). Usage:
//!   probe <url> <db> <player_id> <expires_unix> <mac> <watch_seconds> [saved_token]

use std::{
    fs,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

use spacetimedb_sdk::{DbContext, Table, TableWithPrimaryKey};
use tol_stdb_client::{LinkToken, Session, module_bindings::*};

fn rss_kb() -> u64 {
    fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS"))
                .map(str::to_string)
        })
        .and_then(|l| l.split_whitespace().nth(1).and_then(|v| v.parse().ok()))
        .unwrap_or(0)
}

/// utime + stime in clock ticks.
fn cpu_ticks() -> u64 {
    fs::read_to_string("/proc/self/stat")
        .ok()
        .map(|s| {
            let after = s.rsplit(')').next().unwrap_or("").to_string();
            let f: Vec<&str> = after.split_whitespace().collect();
            f.get(11).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0)
                + f.get(12).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0)
        })
        .unwrap_or(0)
}

/// Received/sent bytes on the Wi-Fi interface (whole device; the probe is
/// the only meaningful traffic while it runs).
fn wlan_bytes() -> (u64, u64) {
    let text = fs::read_to_string("/proc/self/net/dev").unwrap_or_default();
    for line in text.lines() {
        if let Some(rest) = line.trim().strip_prefix("wlan0:") {
            let f: Vec<u64> = rest
                .split_whitespace()
                .filter_map(|v| v.parse().ok())
                .collect();
            if f.len() > 8 {
                return (f[0], f[8]);
            }
        }
    }
    (0, 0)
}

fn pct(sorted: &[Duration], p: usize) -> Duration {
    sorted[(sorted.len() * p / 100).min(sorted.len() - 1)]
}

/// Resilience mode: connect, wait for the server to drop us, then reconnect
/// with the saved token and report how long recovery took.
fn resilience(a: &[String]) {
    let link = LinkToken {
        player_id: a[3].clone(),
        expires_unix: a[4].parse().unwrap(),
        mac: a[5].clone(),
    };
    let session = Session::connect(&a[1], &a[2], None).expect("connects");
    session.link(&link).unwrap();
    session.subscribe();
    while !session.synced.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let (identity, token) = (session.identity, session.token.clone());
    println!(
        "RESULT online identity={identity} tiles={}",
        session.tile_count()
    );
    let waited = Instant::now();
    while !session.disconnected.load(Ordering::SeqCst) {
        assert!(
            waited.elapsed() < Duration::from_secs(120),
            "never disconnected"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    println!(
        "RESULT dropped_after_s {:.1}",
        waited.elapsed().as_secs_f64()
    );
    drop(session);
    let down = Instant::now();
    let mut attempts = 0;
    let back = loop {
        attempts += 1;
        match Session::connect(&a[1], &a[2], Some(token.clone())) {
            Ok(s) => break s,
            Err(_) => std::thread::sleep(Duration::from_millis(500)),
        }
        assert!(
            down.elapsed() < Duration::from_secs(120),
            "never reconnected"
        );
    };
    println!(
        "RESULT reconnected_after_s {:.1} attempts={attempts}",
        down.elapsed().as_secs_f64()
    );
    back.link(&link).unwrap();
    back.subscribe();
    let t = Instant::now();
    while !back.synced.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(500));
    println!(
        "RESULT resynced_ms {} same_identity={} tiles={} my_buildings={}",
        t.elapsed().as_millis(),
        back.identity == identity,
        back.tile_count(),
        back.conn.db.my_buildings().count()
    );
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if std::env::var("PROBE_MODE").as_deref() == Ok("resilience") {
        resilience(&a);
        return;
    }
    if a.len() < 7 {
        eprintln!("usage: probe <url> <db> <player> <expires> <mac> <watch_s> [token]");
        std::process::exit(2);
    }
    let watch: u64 = a[6].parse().unwrap();
    let token = a.get(7).cloned();
    let (rx0, tx0) = wlan_bytes();
    let (cpu0, wall0) = (cpu_ticks(), Instant::now());

    let t = Instant::now();
    let session = Session::connect(&a[1], &a[2], token).unwrap_or_else(|e| {
        eprintln!("RESULT connect_failed {e}");
        std::process::exit(1);
    });
    println!("RESULT connect_ms {}", t.elapsed().as_millis());
    println!("RESULT identity {}", session.identity);
    println!("RESULT token {}", session.token);

    let t = Instant::now();
    session
        .link(&LinkToken {
            player_id: a[3].clone(),
            expires_unix: a[4].parse().unwrap(),
            mac: a[5].clone(),
        })
        .unwrap();
    session.subscribe();
    while !session.synced.load(Ordering::SeqCst) {
        assert!(
            t.elapsed() < Duration::from_secs(20),
            "initial sync timed out"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    println!("RESULT initial_sync_ms {}", t.elapsed().as_millis());
    std::thread::sleep(Duration::from_millis(500));
    println!(
        "RESULT rows tiles={} my_buildings={} my_armies={} shared_buildings={} shared_armies={}",
        session.tile_count(),
        session.conn.db.my_buildings().count(),
        session.conn.db.my_armies().count(),
        session.conn.db.shared_buildings().count(),
        session.conn.db.shared_armies().count()
    );

    // Round-trip latency: call a reducer and wait for the echo through the subscription.
    let me = session.identity;
    let (tx, rx) = std::sync::mpsc::channel::<u64>();
    session.conn.db.pong().on_insert({
        let tx = tx.clone();
        move |_, row| {
            if row.identity == me {
                let _ = tx.send(row.nonce);
            }
        }
    });
    session.conn.db.pong().on_update(move |_, _, row| {
        if row.identity == me {
            let _ = tx.send(row.nonce);
        }
    });
    session
        .conn
        .subscription_builder()
        .subscribe(["SELECT * FROM pong"]);
    std::thread::sleep(Duration::from_millis(500));
    let mut rtts = Vec::new();
    for nonce in 1..=50_u64 {
        let sent = Instant::now();
        session.conn.reducers.ping(nonce).unwrap();
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(n) if n == nonce => rtts.push(sent.elapsed()),
            _ => println!("RESULT ping_lost {nonce}"),
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    rtts.sort();
    if !rtts.is_empty() {
        println!(
            "RESULT rtt_ms n={} p50={:.1} p95={:.1} max={:.1}",
            rtts.len(),
            pct(&rtts, 50).as_secs_f64() * 1e3,
            pct(&rtts, 95).as_secs_f64() * 1e3,
            rtts.last().unwrap().as_secs_f64() * 1e3
        );
    }

    // Count live tile updates while the driver streams them.
    let updates = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    {
        let u = updates.clone();
        session.conn.db.tile_owner().on_insert(move |_, _| {
            u.fetch_add(1, Ordering::SeqCst);
        });
    }
    let (rx1, tx1) = wlan_bytes();
    let (cpu1, w1) = (cpu_ticks(), Instant::now());
    println!("RESULT watching {watch}s");
    std::thread::sleep(Duration::from_secs(watch));
    let (rx2, tx2) = wlan_bytes();
    let (cpu2, w2) = (cpu_ticks(), Instant::now());
    let secs = (w2 - w1).as_secs_f64();
    println!(
        "RESULT live_updates {} in {:.1}s",
        updates.load(Ordering::SeqCst),
        secs
    );
    println!(
        "RESULT bytes_during_watch rx={} tx={} ({:.0} B/s rx)",
        rx2 - rx1,
        tx2 - tx1,
        (rx2 - rx1) as f64 / secs
    );
    println!(
        "RESULT cpu_pct_during_watch {:.2}",
        (cpu2 - cpu1) as f64 / 100.0 / secs * 100.0
    );
    println!(
        "RESULT totals rx={} tx={} cpu_pct_overall={:.2} rss_kb={}",
        rx2 - rx0,
        tx2 - tx0,
        (cpu2 - cpu0) as f64 / 100.0 / (w2 - wall0).as_secs_f64() * 100.0,
        rss_kb()
    );
    println!("RESULT done");
}
