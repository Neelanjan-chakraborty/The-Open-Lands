# SpacetimeDB live-state mirror

**Status:** running against a real SpacetimeDB **2.17.0** server (Docker, `clockworklabs/spacetime:latest`, `docker compose --profile spacetime up -d spacetimedb`). PostgreSQL remains the only authority; SpacetimeDB holds a *projection* that clients subscribe to. Verified on a physical Android device (Samsung SM-M146B, Android 15, arm64) over Wi-Fi; see "Android device results".

## Ownership split

| PostgreSQL (authoritative) | SpacetimeDB mirror (derived, disposable) |
| --- | --- |
| Accounts, passwords, sessions, all rules and history (chronicle, battles, ledgers, policies), outbox, audit | Players, settlements, tile ownership, provinces, kingdoms and members, alliances, world events (public); buildings, armies, resources, vision grants (private, exposed only through views) |
| Every command, validation and economy settle | Nothing: no game intent ever goes to SpacetimeDB. Its only writer is the scheduler's service identity |

If the mirror is lost, it is rebuilt by reconciliation from PostgreSQL. Never write game state to it.

## Data flow

```
command -> PostgreSQL (state + outbox row, ONE transaction; triggers write state.* events)
              |  tol-scheduler: dispatch_outbox (at-least-once, backoff, acked only on a 200)
              v
   POST /v1/database/<db>/call/apply_outbox_event   (service identity token)
              v
   module: validate -> dedupe by key -> version check -> apply -> record
              v
   subscribed clients (WebSocket, tol-stdb-client / SpacetimeDB SDK)
```

The two databases cannot share a transaction, so consistency is by **idempotent redelivery plus reconciliation**, never by atomic commit. The live-battle WebSocket is unchanged.

## Module (`spacetime/tol-mirror`, Rust → wasm32)

**Reducers:** `apply_outbox_event(topic, idempotency_key, payload_json)` (admin identity only), `configure(link_secret)` (first caller becomes admin), `link_identity(player_id, expires_unix, mac)` (any client).

`apply_outbox_event`:
- Rejects (HTTP 530, event stays queued upstream) empty/oversized keys, payloads over 64 KiB, non-JSON, unknown topics (allow-listed chronicle kinds and `state.<entity>`), topic/entity mismatch, bad uuids, unknown enums, negative amounts, non-positive versions.
- **Duplicates:** a seen key is a no-op (`sync_state.duplicates` counts them).
- **Out of order:** each entity stores the last applied `version` (microseconds, commit order); an older event is recorded as `stale` and never overwrites. Deletes leave a tombstone so a late upsert cannot resurrect a row.
- Records every outcome in `applied_event` and a `(version, digest)` per entity in `entity_version` (what reconciliation compares).

**Tables.** Public: `player`, `settlement`, `tile_owner`, `province`, `kingdom`, `kingdom_member`, `alliance`, `world_event`, `sync_state`. Private: `building` (kind, level, `state` = constructing / built / fire / broken / burnt, and `since_us`/`until_us` while constructing; see ADR-027), `army`, `resource_stock`, `vision_grant`, `identity_link`, `config`, `applied_event`, `entity_version`. **Views** (per caller's linked player): `my_buildings`, `my_armies`, `my_resources`, `shared_buildings` (allies sharing `full`), `shared_armies` (allies sharing `map` or `full`). Not duplicated from PostgreSQL: accounts, passwords, history, ledgers, intel snapshots, chat.

**Authentication.** A client connects with its own SpacetimeDB identity (anonymous or a saved token) and can read public tables. To see private views it calls `link_identity` with a short-lived HMAC-SHA256 token from the game API (`POST /api/v1/mirror/link`, signed-in players only); a forged, replayed-with-different-expiry or expired token is refused.

## PostgreSQL side (migration `0016_mirror.sql`)

`mirror_<entity>` views define each canonical row once; `mirror_emit()` triggers write a `state.<entity>` outbox event in the *same transaction* as the change (so nothing is missed and nothing is sent for a rolled-back change). Resources have no trigger (they change on every settle): the reconciler mirrors them as periodic snapshots. `sync_checkpoint` and `sync_audit` hold progress and the audit trail. Rollback: `database/rollbacks/0016_down.sql`.

## Reconciliation (`WorldService::reconcile_mirror`)

Per entity it compares PostgreSQL's canonical rows with the mirror's `(version, digest)` and reports `missing_in_mirror`, `extra_in_mirror`, `digest_mismatch`, `mirror_newer`; for the outbox it reports `undelivered_event` (PostgreSQL says delivered, the mirror never applied it; found via a checkpointed scan) and `stuck_event` (8+ failed attempts). With repair on, it resends state **at the snapshot version**, so the module ignores a repair if it already holds anything newer: `mirror_newer` is reported and never overwritten. Every finding, repair and run summary is written to `sync_audit`; `sync_checkpoint` records the last run and the verified outbox position.

The scheduler runs it when `SPACETIMEDB_RECONCILE=true` (every `SPACETIMEDB_RECONCILE_EVERY_SECONDS`, default 300; repairs only with `SPACETIMEDB_REPAIR=true`). The first run on an existing world is the initial backfill.

## Deployment

```sh
docker compose --profile spacetime up -d spacetimedb         # server on :3000, volume spacetimedb-data
rustup target add wasm32-unknown-unknown
SPACETIMEDB_LINK_SECRET=<32+ chars> scripts/spacetime-deploy.sh   # build, publish "tol-mirror", configure, save .spacetime/owner.token
# scheduler / API environment:
export SPACETIMEDB_ENABLED=true SPACETIMEDB_URL=http://127.0.0.1:3000 SPACETIMEDB_DATABASE=tol-mirror \
       SPACETIMEDB_TOKEN=$(cat .spacetime/owner.token) SPACETIMEDB_LINK_SECRET=<same secret>
export SPACETIMEDB_RECONCILE=true SPACETIMEDB_REPAIR=true     # first run backfills
```

One mirror database per world (entity ids are only unique within a world). `.spacetime/owner.token` is the module admin credential: keep it secret and backed up (losing it loses admin access to the database; a container rebuild keeps the data volume but not the CLI login).

## Tests (all run against the real server)

- `server/world-server/tests/mirror_flow.rs`: delivery of real game activity, idempotency after a lost ack, invalid payloads with partial processing, out-of-order and tombstones, connection refused, a hung server (timeout), server restart, server downtime, and reconciliation (missing/mismatch/extra/lost event/newer-mirror/stuck, repair, convergence, audit, checkpoints). Needs a throwaway DB: `SPACETIMEDB_DATABASE=tol-mirror-test SPACETIMEDB_RESET=1 scripts/spacetime-deploy.sh` before each run.
- `spacetime/tol-stdb-client/tests/live.rs`: SDK client auth, forged link refused, initial sync, private views, live updates, alliance visibility (map/full/revoke), reconnect with a saved token. `tests/perf.rs`: throughput and footprint.
- `server/api/tests/ws_flow.rs::the_link_token_is_accepted_by_the_real_mirror_module`.
- Unit guard: every chronicle kind the game can write must be accepted by the module source.

## Measurements (macOS host, Docker, loopback — not a network or a phone)

- Delivery: 511 events/s sequentially over HTTP; subscriber receives each update in p50 ≈ 4.7 ms, p95 ≈ 8–10 ms (call → client callback).
- Bandwidth: ≈ 1.0 kB per event into the server and ≈ 1.0 kB out (reply + push) for a ~200-byte tile row (HTTP and framing dominate).
- Server: ≈ 235 MiB RSS, < 1% CPU at that rate. Desktop client: +3 MB RSS for 1,000 rows.

## Client / platform compatibility

- Module needs `spacetimedb = 2.17`, target `wasm32-unknown-unknown`. Client bindings are generated (`spacetimedb-cli generate --lang rust --bin-path <wasm>`) into `spacetime/tol-stdb-client`, a workspace member that `tol-client` (Bevy 0.20.1) depends on. The SDK uses tokio-tungstenite 0.27 next to the workspace's 0.28/0.29 (separate copies coexist).
- **Android:** the SDK links `native-tls`, so `openssl-sys` fails for `aarch64-linux-android`; the client crate vendors OpenSSL on `target_os = "android"` only. NDK 28.2.
- **Android manifest:** the app needs `INTERNET` (and `ACCESS_NETWORK_STATE`); without it every connection fails with "Operation not permitted". Added.

## Android device results (Samsung SM-M146B, Android 15, Wi-Fi, server on the dev Mac)

Native probe (same SDK, `tol-stdb-client/src/bin/probe.rs`, run via `adb shell`) and the Bevy app (`client/android-game/src/live.rs`):

| Check | Result |
| --- | --- |
| Connect / initial sync | 17 ms / 15 ms (286 tiles) |
| Round-trip (call → subscription echo), 50 pings | p50 12.3 ms, p95 14.2 ms, max 28 ms (app HUD: 9–16 ms) |
| Auth / identity link | valid signature → private views; forged MAC → none |
| Visibility (Bob viewing Ann) | no grant: 0/0; `map`: armies 1, buildings 0; `full`: armies 1, buildings 1; revoked: 0/0 |
| Server outage (stop 10 s) | probe: dropped, reconnected 0.6 s after the server returned, same identity, resync 520 ms. App: reconnected ~1 s after the server returned |
| Background → foreground | The OS stalls the backgrounded app's network: the connection dropped ~15 s after backgrounding and new connects hung until the app returned; it reconnected ~1–2 s after foregrounding with the same identity. (The first build hung forever because the SDK has no connect timeout; the app now bounds each attempt to 8 s.) |
| Bandwidth | ≈ 1.3 kB/s at 10 updates/s; ≈ 210 B per update (device-wide Wi-Fi counters incl. adb's own traffic, so an upper bound) |
| Probe CPU / RAM | ≈ 0.8–1.2% of one core, ≈ 5 MB RSS |
| App CPU / RAM | ≈ 60% of one core, ≈ 443 MB PSS, identical with and without live updates (Bevy rendering dominates; the SDK is not the cost) |

The client asks for its link with `POST /api/v1/mirror/link` after sign-in (again before it expires, and at most every five minutes when the server has no mirror). Dev builds may still bake one into the APK at compile time (`TOL_LIVE_URL`, `TOL_LIVE_DB`, `TOL_LIVE_PLAYER`, `TOL_LIVE_EXPIRES`, `TOL_LIVE_MAC`); a link from the server wins. `scripts/stdb-device-driver.py` seeds and streams test state into the throwaway test database.

## Not verified / limitations

- Tested on one device on a home Wi-Fi LAN only: no cellular, no captive/guest networks, no battery measurement, no long-duration soak, release (non-debug) APK not measured.
- The app only draws ownership tints and a status line from the mirror; it does not mutate anything. Vision *rules* (sight radius) remain server-side in PostgreSQL, the mirror only shares what allies grant.
- Resources are mirrored by snapshot (seconds to minutes stale), not per change.
- `applied_event` grows without bound (no pruning yet); `identity_link` rows are not revoked when a player is deleted.
- The module admin is "first caller of `configure`": call it immediately after publishing.
- Reconciliation reads whole entity sets; fine for the current world size, needs paging for much larger worlds.
- Tests that restart/stop the SpacetimeDB container (`mirror_flow`) must only be run against the dev container.
