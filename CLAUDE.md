# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project

The Open Lands: a self-hosted, persistent, shared-world hex strategy game in Rust. Bevy Android client, Axum + PostgreSQL backend, one Cargo workspace (edition 2024, toolchain pinned to 1.97.1 in `rust-toolchain.toml`). Currently at the "Phase II territory" stage (settlements, claiming, resources); production/buildings/armies are not built yet. `docs/` holds ARCHITECTURE, API, DATABASE, GAME_DESIGN and DECISIONS (ADRs) — update the relevant doc when changing endpoints, schema, or rules.

## Commands

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p tol-core hex::          # one crate / one test path
cargo test -p tol-core <test_name> -- --nocapture

docker compose up -d postgres         # DB only, for running services from the host
export DATABASE_URL=postgres://tol:tol_dev_password@localhost:5432/tol
export JWT_SECRET=dev-only-change-me-0123456789abcdef0123456789abcdef
cargo run -p tol-api                  # :8080; runs embedded migrations + ensure_world on startup
cargo run -p tol-scheduler            # RUN_ONCE=true for a single tick
cargo run -p tol-worldgen -- chunk 0 0   # DB-free terrain inspector (info | chunk | tile, --format json)
cargo run -p tol-client               # desktop Bevy client
docker compose up --build             # full stack (config from .env, copy .env.example)
```

Android: `cargo ndk -t arm64-v8a -P 26 -o client/android-game/android/app/src/main/jniLibs build -p tol-client --release`, then `./gradlew assembleDebug` in `client/android-game/android` (see `docs/ANDROID_BUILD.md`). `client/android-game/android` is excluded from the workspace.

Unit tests are inline `#[cfg(test)]` (`tol-core`, `tol-config`, `tol-protocol`, `tol-api` auth). `server/world-server/tests/{economy_flow,military_flow}.rs` are live-PostgreSQL suites that silently skip unless `DATABASE_URL` is set (run with Postgres up: `cargo test -p tol-world`). They move time with `ManualClock`; use `WorldService::with_clock`, never `now()` in SQL, for game time.

## Architecture

Crate names differ from directory names:

| Dir | Crate | Role |
| --- | --- | --- |
| `shared/game-model` | `tol-model` | Domain types, stable IDs |
| `shared/game-config` | `tol-config` | Validated world/protection/economy config |
| `shared/game-core` | `tol-core` | Pure logic: hex math, worldgen, economy, claim rules (no I/O) |
| `shared/protocol` | `tol-protocol` | JSON DTOs shared by client and server |
| `server/world-server` | `tol-world` | `WorldService`: chunk materialization/persistence |
| `server/api` | `tol-api` | Axum lib + bin; auth, routes, middleware |
| `server/scheduler` | `tol-scheduler` | Periodic tick: protection expiry, settlement counts, event retention |
| `tools/world-generator` | `tol-worldgen` | CLI inspector |
| `client/android-game` | `tol-client` | Bevy client (cdylib for Android + desktop bin), landscape-only; `api.rs` (guest sign-in, economy polling, build orders on a worker thread) and `ui.rs` (top bar, side build panel, tile selection) talk to the API |

Key design points that span files:

- **Server-authoritative, rules in `tol-core`.** Handlers in `server/api/src/routes/` validate input, call pure rules from `tol-core`, and persist via SQLx with explicit SQL (no ORM). Wire types live in `tol-protocol` and are shared with the client.
- **Deterministic, chunk-independent worldgen.** Terrain is a pure function of `(seed, q, r)`, so identical on client/server/CLI. `WorldService` lazily materializes a chunk on first access and persists it with `ON CONFLICT DO NOTHING` (idempotent). Terrain columns are a cache; mutable state (ownership, protection) lives on the persisted `world_tiles` row.
- **Economy = lazy settle.** `server/world-server/src/economy.rs`: every economy command (and `claim_tile`) locks the player's `player_resources` rows, completes due `construction_queue` items in order (accruing to each boundary), then accrues to DB `now()`. Lock order is resources → settlement → queue → tiles; keep it. Balance data lives in `EconomyConfig::default()`; pure math in `tol-core::economy`.
- **Military.** `server/world-server/src/military.rs`: arrivals resolve lazily in `(arrives_at, id)` order under a per-tile advisory lock (older arrival on the same tile goes first); every clash is fought by the deterministic engine `tol-core::realtime` (headless when nobody is connected; `live.rs` holds it open at 20 ticks/s when a player is present and recovers from `live_battles` by replay); results are applied by `conclude_battle`. Chat, alliances and leaderboards live in `social.rs`; the WebSocket is `server/api/src/routes/live.rs`. Land is three layers (see `docs/API.md`): homeland tiles (`world_tiles.tile_class`, DB trigger forbids owner change), frontier provinces (`tol-core::province`, `territory.rs`: scout → war → siege → occupation → capture, completed lazily and by the scheduler), and kingdoms (`kingdom.rs`, politics only). A battle never moves land by itself. Every ownership change writes `chronicle` + `outbox` in the same transaction with a deterministic idempotency key (`chronicle.rs`). Starving armies desert (`player_resources.starving_since`, inside the settle step). Lock order: tile battle lock → both players' `player_resources` → armies → tiles. Stored `production_per_hour` is a *net* rate (can be negative from army upkeep).
- **Completion systems.** Refunds go through `WorldService::refund` (overflow parks in `resource_claims`; never use `credit` for money owed). Tribute is debited in the vassal's settle and delivered in the overlord's (`tribute.rs`); never lock two players' resources for it. Vision and joint defence are in `vision.rs`, policies in `policy.rs` (registry in `tol-core::policy`), outposts are `BuildingKind::Outpost`, history is `battle_participants` (`history.rs`). SpacetimeDB is an optional, disposable mirror of live state (module `spacetime/tol-mirror`, client `spacetime/tol-stdb-client` — both outside the workspace; `spacetime.rs` sink, `mirror.rs` reconciler, triggers in migration 0016; `docs/SPACETIMEDB.md`; off unless `SPACETIMEDB_ENABLED=true`). Never write game state there. Mirror tests need a throwaway DB (`SPACETIMEDB_RESET=1 SPACETIMEDB_DATABASE=tol-mirror-test scripts/spacetime-deploy.sh`). Building state (constructing / built / fire / broken / burnt) is derived in the `mirror_building` view (migration 0017, ADR-027), never stored twice; `ruined` is supported but no rule sets it yet. The mirror suite (`mirror_flow`) plants "newer" rows on purpose, so reset the test mirror before every run. Live-battle wire messages are `tol-protocol::completion::{LiveServerMessage, LiveClientMessage}`; the WebSocket test is `server/api/tests/ws_flow.rs`.
- **Source of truth.** PostgreSQL only (no SpacetimeDB in the repo); external mirrors consume the `outbox` through `OutboxSink`. Live-DB tests share `server/world-server/tests/common/mod.rs`.
- **Ownership ledger.** `territory_ownership` is an append-only ledger; current owner is denormalized onto `world_tiles`. `game_events` is an append-only audit trail. Keep both in sync inside the same transaction.
- **Config precedence.** The world is created on first startup from env (`WORLD_SEED`, `WORLD_WIDTH`, …); afterward the DB `worlds` row wins. Production rejects a `JWT_SECRET` with the `dev-only` prefix.
- **Migrations** in `database/migrations/` are embedded and run by both the API and scheduler on startup. Add new numbered files rather than editing applied ones.
- **Auth:** Argon2id (hashing on blocking threads) + stateless HS256 JWT carrying `sub` (user) and `pid` (player). No refresh/revocation yet.
- **Real-time:** Lightyear 0.31 is pinned in workspace deps but intentionally unused; everything is REST for now. Economy accrual is computed from elapsed time (supports offline progress), not per-tick simulation.
- Run a single scheduler replica (ticks are not leader-elected).

## Client (Phase VI slice)

Landscape only (`sensorLandscape`, desktop window 1280x720); UI is a top resource bar plus a right-hand panel. Guest account and token live in `.the-open-lands-guest.json` (app data dir on Android, `TOL_DATA_DIR` or `HOME` on desktop). Env: `TOL_API_URL` (read at run time, or baked at build time for Android; default `http://127.0.0.1:8080`), `TOL_OFFLINE`, `TOL_SHOWCASE`, `TOL_SELECT=q,r`, `TOL_AUTOBUILD=<kind>`, `TOL_CAMERA`, `TOL_SCREENSHOT[_FRAME]`. A cleartext `TOL_API_URL` is refused in release builds unless `TOL_LIVE_ALLOW_DEV=1`. Rate limiting: `RATE_LIMIT_PER_SECOND` is now requests per second (it was wrongly one per N seconds).

Placement (`tol-core::placement`) is shared: the server enforces footprints, the one-tile gap and terrain obstruction in `queue_build`; the client's halo (`ui.rs::evaluate`) calls the same function. Workers (`workers.rs`) are visual only. `TOL_ARM=<kind>` arms the placement halo in a dev run.

HUD (`client/android-game/src/hud.rs`): top bar of icon chips (resources with capacity bar and rate, population, builders free/total, level), a queue strip of construction cards at the top right, and a bottom action dock (Build, World, Collect). The tile/building panel is a small bottom-right card, not a full-height side panel. Only nodes marked `HudRect` block taps and drags (`ui::over_ui` hit-tests their rectangles). The Town Hall makes builders only; troops are trained in Barracks, Archery Range and Stable.

Crew (`workers.rs`): the town hall's builders live client-side (`Crew`): tap their tiles in the town hall card (or the builders chip) to send one out and pick it; tap a tree, rock, ore or bush (or the card's button) and a free builder walks there, chops/mines/forages with its own clip, carries the load home with the resource icon overhead, and the harvest order goes to the server on delivery (one trip per order); tap the ground to walk, a building site to build. Constructions get a builder automatically. Builders plan a way round water, buildings and props (A* over a 7-unit grid, `workers::Ground`), end a gathering trip on the side of the prop they come from, and sort by depth like everything else; a selected builder also draws a thin gold outline (`worker_*_outline.webp`, made by `tools/art/build_worker_outlines.py`) far above the props so it shows through them. Panels scroll by dragging (`hud::Scrollable`, `scroll_panels`); tapping the map closes an open drawer or the minimap; while placing, tapping the chosen tile again places the building (as does "Place here"); tapping the selected tile again closes its card. The minimap marks every starter camp on land with four dots (gold, stone, food, wood). Starter camps: `tol_core::props::camp_centres` (14 apart); capitals are founded on camps, each ringed at distance 4-5 by trees, berry bushes, rocks and iron ore (prop indices 200+); `harvest` also allows free land within 6 tiles of your capital. Armies can march anywhere (`max_move_distance` 256). Dev: `TOL_CREW_OUT=1`, `TOL_GATHER=1` (`TOL_GATHER_KIND=stone|gold|food`).

Accounts (phase 1 done, server only): names are claimed through `tol_core::names::skeleton` under a UNIQUE `players.name_key`; `world-server/src/profile.rs` holds names, profile, walkthrough step, achievements (catalogue in `tol-config::achievements`, progress derived from events, claims idempotent) and anonymizing account deletion; routes in `server/api/src/routes/profile.rs`; Google link/login in `auth/google.rs` (`GOOGLE_AUTH_MODE=off|dev|live`). See docs/API.md.

Walkthrough (`tutorial.rs`): tapping Play starts it (or resumes at `profile.tutorial_step`; players with 3+ buildings skip it): 1 send a builder out, 2 chop a tree, 3 open Build, 4 start a building, 5 Collect, 6 done, then the name card and the first rewards (`tutorial` and `named` achievements, claimed quietly). Steps end when the game state shows the thing was done; progress is saved with `POST /profile/tutorial`. A card at the top plus a pulsing ring (UI `Target` markers, or gizmos on the town hall / nearest tree); a Next button jumps to the next step, and "Skip tutorial" leaves it. `TOL_TUTORIAL=n` shows step n. Text entry: `textinput.rs` (desktop keys) and, on Android, a native dialog through `native_input.rs` + `MainActivity.showTextPrompt` (the GameActivity soft keyboard is unreliable).

Menu (`menu.rs`, `settings.rs`): the top rail button opens a full-screen card with Profile (avatar from 12 icons, earned title, 80-char bio via a text field, stats, ranks), Achievements, Milestones (claim buttons; `GET /achievements`) and Settings (UI size, minimap default, tap-again placement, replay walkthrough, new guest account, delete account, each dangerous button needs a second tap within 5 s). Tapping another player in the standings opens their public profile. `settings.json` lives in `data_dir()`. `TOL_MENU_TAB=profile|achievements|milestones|settings` opens a tab at start-up.

Share (`share.rs`): Profile > "Share profile" lays out a painted card (avatar, name, title, ranks, stats, known-for, logo) as a full-screen UI overlay, captures the primary window with `Screenshot`, saves `profile-card.png` in `data_dir()` and, on Android, opens the share sheet (`MainActivity.shareImage`, `FileProvider` `${applicationId}.fileprovider`, `res/xml/file_paths.xml`, JNI in `native_input.rs`); on the desktop it shows the saved path. `TOL_SHARE=1` makes the card at start-up. (A second offscreen camera was tried and fails with a missing mesh2d shader.)

Google Play Games (`google.rs`, `MainActivity.googleSignIn`, `native_input::google_sign_in`): Settings > "Link Google Play Games" links the account; the home screen's "Sign in with Google Play Games" switches a new device to the linked account (the server rotates the account's password and returns it to that device; the client saves it and restarts the session, `RESTART`). The web client id comes from `GET /auth/config`; on a `dev` server codes are made locally (`TOL_GOOGLE_SUBJECT` picks the subject on the desktop). Needs, for real: `GOOGLE_AUTH_MODE=live`, `GOOGLE_CLIENT_ID/SECRET` (the web client), a Play Games "Game server" credential using that client, the Android credential with the signing SHA-1, and the Play Games project number `304024244510` (`game_services_project_id` in `strings.xml`).

Multiplayer sync: `netlive.rs` keeps one WebSocket (`GET /api/v1/live/world`, plain `ws://`, own thread) open: up go my builders (`workers::publish_crew` every 0.1 s -> `Api::set_crew`, sent only when changed), down come the others' builders (`Api::crews_since`, drawn red by `workers::show_remote_crews`, which glides them between snapshots) and a *dirty* hint that wakes the API thread (`Command::Pulse`) to run `pulse` (`GET /vision?tiles=false`, `GET /harvested?radius=30`). `api.rs` still reads everything every 4 s and pulses every 3 s as a fallback; the pulse bumps `ApiState.live_seq`, not `revision`, so panels are not rebuilt. Server: `server/api/src/presence.rs` (in-memory hub with a change version and a dirty broadcast), `routes/world_ws.rs`, and the `announce_changes` middleware in `routes/mod.rs`. Frames are binary (`tol-protocol::presence`). Other players' land, town halls, builders and troops are red; vision returns their buildings and building sites inside my sight (capital sight 16 tiles).

Responsive: `hud::fit_ui` scales the whole interface (`UiScale`, 460 px design height, never below 0.62) and sets `hud::Compact` on short windows (a phone held sideways, about 360 dp tall); test with `TOL_WINDOW=800x360`. The Build shop is a centred card on a dimmed backdrop (tap outside closes; `Action::Noop` card, only the smallest button under a tap fires), the minimap folds behind a button (`TOL_MAP=1` opens it). Long-press (0.5 s) one of your buildings to pick it up: a hovering ghost with the green/red halo follows the finger, release to put it down (`POST /buildings/{id}/move`; outposts and the town hall stay); `TOL_MOVE_TO=q,r` previews the carry.

Look (`theme.rs`, `screens.rs`): Magnific art in `assets/ui` (panel and button plates sliced with `TextureSlicer`, title logo, home and loading backdrops; `tools/art/build_ui.py`); the game opens on a loading page and a home screen with Play (`Screen` resource; `TOL_SCREEN=home|loading` holds one, screenshot runs skip). A saved guest whose account owns no land in this world (an older world) is dropped and replaced automatically.

Left rail (`sidebar.rs`): three icon buttons open a drawer — Chat (global and team/kingdom channel, quick lines), Feed (your notices plus the world chronicle, unread badge, alliance offers) and Standings (your rank on the territory/economy/combat boards, global top ten). `minimap.rs` draws the world at one pixel per tile (terrain, your land gold, others red, camera frame; press or drag to move). `shop.rs` is the Build sheet (picture, cost chips, time). Dev env: `TOL_SIDEBAR=chat|feed|stats`, `TOL_TEAM=1`, `TOL_MENU=1`.

Client panels (Phase VI.2-VI.5): tap a free tile next to your land to claim it (`claim_view` mirrors the server's checks; the server decides), the town hall trains squads of 5, tap an idle army then a destination to preview the route (`march_plan` uses the server's pathfinding) and march, other players' land and armies come from `GET /vision` (radius 12 around the capital), and the "World" button opens the ranking, world chat (canned lines; no text entry yet) and alliance offers. Live battle WebSocket is not wired into the client yet. More dev env vars: `TOL_CLAIM=q,r`, `TOL_RECRUIT=spearman|archer|cavalry`, `TOL_MARCH=q,r`, `TOL_SAY=<text>`, `TOL_WORLD=1`.
