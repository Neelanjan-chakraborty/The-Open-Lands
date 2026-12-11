# Architecture Decisions

## ADR-001: Rust across client, server, and tools

**Decision:** Use Rust for the Bevy client, Axum backend, shared gameplay logic, and offline tools.

**Context:** The project explicitly rejects Unity, Unreal, Firebase, PlayFab, and Photon, and requires a self-hosted stack.

**Consequences:** One language and workspace, shared DTOs and rules, strong correctness guarantees, and a single toolchain. The trade-off is a smaller mobile-game ecosystem and a steeper learning curve for contributors unfamiliar with Rust.

## ADR-002: Bevy 0.20 with GameActivity

**Decision:** Build the Android client with Bevy 0.20.1 and the `android-game-activity` feature, hosted by a Java `GameActivity`.

**Context:** Bevy is the mature Rust game engine, and GameActivity is the current supported Android entry model for Bevy.

**Consequences:** The client is a `cdylib` loaded by the activity. The Gradle project must keep the library name, manifest metadata, and `System.loadLibrary` call in sync. NativeActivity is not used.

## ADR-003: Axum and SQLx

**Decision:** Use Axum 0.8 for HTTP and SQLx 0.9 with PostgreSQL.

**Context:** Both are async-first, integrate cleanly with Tokio, and support compile-time-checked or runtime queries without an ORM.

**Consequences:** Handlers compose as tower services, enabling rate limiting, tracing, CORS, and request IDs. Migrations are embedded. Database access is explicit SQL, which keeps performance predictable and avoids ORM surprises.

## ADR-004: PostgreSQL as the source of truth

**Decision:** Persist all mutable state in PostgreSQL. Use an append-only event and ownership ledger.

**Context:** The world is persistent and shared, and self-hosting must not depend on managed services.

**Consequences:** Strong constraints and transactions, straightforward backups, and one operational dependency. Terrain remains reproducible from the seed; the database stores materialized tiles and mutable state.

## ADR-005: Deterministic, chunk-independent generation

**Decision:** Terrain is a pure function of `(seed, q, r)`, and chunks can be generated independently in any order.

**Context:** The world is large, and clients, servers, and tools must agree without transmitting whole-world data.

**Consequences:** Idempotent materialization, safe retries, cheap untouched frontier, and offline inspection. Any change to noise salts or thresholds changes the world and must be versioned if a live world must be preserved.

## ADR-006: Chunked persistence, not whole-world loads

**Decision:** Generate and persist only requested chunks. Never load the full world into memory.

**Context:** Worlds can be up to 4096 × 4096 cells.

**Consequences:** Memory stays bounded and startup is fast. Batch APIs must be capped, and features that need global scans require SQL aggregates or background jobs rather than in-memory iteration.

## ADR-007: UUID v7 identifiers

**Decision:** Use application-generated UUID v7 for users, players, worlds, kingdoms, and events. Use BIGSERIAL for tiles and ledgers.

**Context:** Time-sortable IDs improve index locality and traceability; PostgreSQL extensions such as `uuid-ossp` are unnecessary.

**Consequences:** IDs are generated in Rust and are sortable by creation time. Tiles use sequence IDs because they are high-volume internal rows and are returned as stable identifiers.

## ADR-008: Argon2id and stateless JWT

**Decision:** Hash passwords with Argon2id. Issue HS256 JWTs containing user and player IDs.

**Context:** Phase I needs a simple, secure authentication surface without a session store.

**Consequences:** Password hashing is CPU-bound and runs on blocking threads. JWTs expire after seven days by default. Stateless tokens cannot be revoked without extra infrastructure; Phase II should add refresh rotation or a denylist before public launch.

## ADR-009: REST for Phase I, Lightyear later

**Decision:** Use HTTP/JSON for world reads and player actions in Phase I. Keep Lightyear pinned for real-time battles.

**Context:** Authentication, profiles, and chunk reads are request/response workloads. Real-time transport adds complexity that is not justified before gameplay exists.

**Consequences:** Simple debugging and caching semantics. Real-time battle transport will be introduced with its own protocol and reconciliation rules; REST remains the authoritative command surface.

## ADR-010: Database values win over environment defaults

**Decision:** `ensure_world` creates the world from configuration only when absent. Existing rows are authoritative.

**Context:** Changing an environment variable must not silently reshape a live persistent world.

**Consequences:** World configuration changes require an explicit migration or administrative operation. Startup logs a warning when environment defaults differ from the stored world.

## ADR-011: Per-IP token bucket at the edge of the API

**Decision:** Rate limit requests with `tower_governor` using a per-second token bucket and burst capacity.

**Context:** Registration and login are expensive and public endpoints are exposed to abuse.

**Consequences:** Cheap protection against bursts. Behind a reverse proxy, peer-IP extraction must be configured correctly or replaced with trusted forwarded-header handling before public deployment.

## ADR-012: Scheduler as a separate process

**Decision:** Run periodic maintenance in a dedicated `tol-scheduler` binary, not inside the API.

**Context:** Ticks should continue independently of request traffic and be restartable.

**Consequences:** One more process to deploy and monitor. Run a single scheduler replica unless ticks are made idempotent and leader-elected. The scheduler shares migrations and world initialization with the API.

## ADR-013: Lazy settle with completion-boundary accrual

**Decision:** Resource accrual and construction completion happen lazily inside each command's transaction, not on a per-tick job. A command locks the player's resource rows, completes due queue items in `completes_at` order (accruing to each boundary first), then accrues to the database clock. A persisted sub-unit remainder keeps accrual exact under any poll frequency.

**Context:** The game must progress while players are offline, survive restarts, and never trust a client clock. Rates change when buildings finish, so naive "elapsed × current rate" would misattribute production.

**Consequences:** No in-memory timers; all state is in PostgreSQL. Commands from one player serialize on the resource-row lock, so overspending and double-completion are impossible. The scheduler's sweep only calls the same settle path for players with due items. Lock order is resources → settlement → queue → tiles.

## ADR-014: Injected clock and lazy, ordered battle resolution

**Decision:** Server time comes from a `Clock` trait (`SystemClock` in production, `ManualClock` in tests). Army arrivals are resolved lazily and in `(arrives_at, id)` order under a per-tile advisory lock (an arrival also defers to any older arrival on the same tile); each player involved is first settled to the arrival instant. Combat is a pure function of inputs stored with the report, seeded from world seed, army, tile, and arrival time.

**Context:** Outcomes must be reproducible, never client-supplied, and safe under concurrent requests and restarts. Tests need to move time without editing rows.

**Consequences:** Any request or scheduler tick can advance the world, with no background timers in memory. Battles on different tiles run in parallel; only fights over the same tile queue up. Upkeep and rate changes are exact to the arrival instant because both players are settled there.

## ADR-015: A fallen capital is a setback, not elimination (superseded by ADR-017)

**Decision:** When a capital falls the settlement moves to a surviving tile instead of being deleted, and the player gets time-limited comeback help (protection, supplies, volunteers, production bonus, discounts, one free relocation). Only a player with no land at all loses the settlement row, and they can found a new one.

**Context:** Eliminating a player on the third lost fight punishes the player the game most needs to keep, and cascading deletes would have destroyed their buildings and queue.

**Consequences:** Conquest still costs the defender land, plunder, and a level, but never their whole economy. The bonuses are stored on the player, last a fixed window, and are not renewed by a second fall inside it, so a fallen player cannot farm them. Allies can later offer refuge once alliances exist.

## ADR-016: PostgreSQL stays authoritative; SpacetimeDB sits behind an outbox

**Decision:** All ownership, political, and historical state lives in PostgreSQL. Each change writes a chronicle row and an outbox row in the same transaction; a dispatcher delivers outbox events at least once with backoff to a pluggable sink. SpacetimeDB is not added now.

**Context:** The request assumed an existing SpacetimeDB integration. None exists; Lightyear is only pinned. Adding a second authoritative store would create two sources of truth with no cross-database transactions.

**Consequences:** One source of truth, atomic territorial changes, and a clean seam: a SpacetimeDB mirror implements `OutboxSink` and treats the idempotency key as event identity. Live state fan-out to clients is future work.

## ADR-017: The homeland can never change hands

**Decision:** A homeland (capital plus starting ring) is permanent. It is occupied, never conquered; a database trigger enforces this alongside the service rules. Capital capture, relocation, and the "siege breaches" mechanic are removed. Refuge bonuses are kept and now follow province loss or the end of a homeland occupation.

**Context:** Progress in a persistent world must survive defeat, while the homeland must still take part in conflict.

**Consequences:** Occupation has real costs (disrupted production, one plunder, claims suspended) but is temporary and followed by a shield and a per-attacker cooldown, so it can neither erase nor farm a player. `POST /settlements/me/relocate` now answers `HOMELAND_FIXED`.

## ADR-018: Provinces are lattice clusters; ownership stays per tile

**Decision:** The conquerable unit is a 37-tile hex cluster whose centre lies on a fixed lattice, computed from coordinates. Tiles keep their own owner, buildings and ledger rows; political control (`kingdom_id`) is separate from personal ownership.

**Consequences:** Province lookup needs no stored data and no world-wide load; capture and cession are bulk updates in one transaction; a cession changes the banner without touching a single player's property. Edge provinces may be partial.

## ADR-019: One engine for every battle; humans take over instead of queueing

**Decision:** The deterministic real-time engine in `tol-core::realtime` resolves *all* clashes. With nobody connected it runs headless to completion in the same transaction; with a participant connected the fight is held open (`live_battles`), run at 20 ticks per second, and finished by replaying stored inputs and commands. Persistent consequences (plunder, sieges, history) are applied by one function for both paths.

**Context:** Matchmaking had to be instant and local, and offline players must be fightable. Separate math for live and offline fights would be unfair and drift apart.

**Consequences:** No queue and no lobby; fairness is a property of one rule set. Crashes are recoverable by replay. The transport is a WebSocket for now; Lightyear is deferred to the client phase because it replicates ECS state between Bevy apps. The legacy `combat::resolve` remains only for old `auto` reports.

## ADR-020: Escrowed alliances that cannot be farmed

**Decision:** Alliances are between sides (kingdoms or lone players), agreed through chat, backed by an equal capped escrow that is refunded on every clean ending; breaking a pact destroys half the breaker's pledge and bars them from new pacts and from attacking the betrayed side for a while.

**Consequences:** Escrow is neither a bank nor a wealth channel: it is refunded, capped, and strictly lossy to abuse. Benefits are non-aggression and welcome on allied land; shared vision and joint defence are future work.

## ADR-021: Keep WebSocket for live battles; Lightyear is a documented migration path

**Evaluation (Lightyear 0.31.0).** Version: it depends on `bevy_app`/`bevy_ecs` 0.20, so it is compatible with this repository's Bevy 0.20.1. But it also depends on `aeronet_io 0.22.0-rc.1` (a release candidate), and it is an ECS-to-ECS replication, prediction and interpolation layer: both ends must be Bevy `App`s. The server here is Axum/Tokio, not a Bevy app, and the client does not talk to the API yet (Phase 6). The data to move is a snapshot of at most ~10 squads at 10 Hz plus a handful of orders, with no client-side prediction (orders apply on the next server tick and positions are interpolated visually), so replication, prediction and bandwidth tuning would add machinery without adding capability. Android needs no special support for WebSocket; UDP/WebTransport stacks add NAT and platform work.

**Decision:** keep the WebSocket transport, make the messages transport-neutral and typed (`LiveServerMessage`, `LiveClientMessage` in `tol-protocol`), keep game logic in `tol-core::realtime` and `WorldService` with no networking types, and keep a single networking implementation.

**Migration path:** when the Bevy client exists, add a `battle-gateway` crate that runs a headless Bevy app with Lightyear, subscribes to `WorldService::subscribe_live`, forwards `Snapshot` as a Lightyear message and feeds orders into `submit_live_command`; reconnect recovery already works by resending the battle and snapshot. The WebSocket route can stay for tooling and tests. No game logic changes.

## ADR-022: Refunds are held, never destroyed

**Decision:** Money owed to a player (escrow, returned offers, forfeited shares, cancelled construction, tribute) is credited up to storage and the remainder is parked in `resource_claims`, collected on demand under the resource lock. Gifts are not owed and still clamp.

**Consequences:** Escrow cannot lose value to a full store, claims are idempotent and race-free, and total value is conserved (tested).

## ADR-023: Tribute from production, settled without cross-player locks

**Decision:** Tribute is a percentage of net production measured inside the vassal's own settle, recorded in a ledger, and delivered in the overlord's settle.

**Consequences:** Deterministic, impossible to take from wealth that was not produced, auditable on both sides, and free of two-player lock cycles.

## ADR-024: Policies are data, outposts are buildings

**Decision:** Kingdom governance is a typed registry plus generic storage, history and delayed activation; outposts reuse the building system with config-driven limits instead of a parallel structure.

**Consequences:** New policies and building variants are small additions; ownership, conquest and attribution rules apply to outposts for free.

## ADR-025: SpacetimeDB is a verified, disposable mirror fed by the outbox

**Decision:** PostgreSQL stays authoritative. State changes write outbox events in the same transaction (triggers); the scheduler delivers them to one admin-only, idempotent, version-checked reducer on a real SpacetimeDB 2.17 module; reconciliation compares and repairs without ever overwriting newer mirror state. Clients subscribe read-only; private data is exposed through per-player views after an HMAC-signed identity link issued by the API. See `docs/SPACETIMEDB.md`.

**Consequences:** No distributed transaction is needed and no second authority exists. The mirror can be rebuilt at any time. Real-server tests found and fixed: reducer calls need an explicit JSON content type, SpacetimeDB SQL has no `IN`, a missing chronicle kind would have been rejected forever (now guarded by a test), and trigger lookups must be scoped by world. Android on-device validation is outstanding.

## ADR-026: Combat records are summary-public, detail-private

**Decision:** Kingdom totals are public; battle-level records are visible to members and allies of members.

**Consequences:** Rankings stay open, while war details (who fought whom, troops, plunder) are not leaked to rivals.


## ADR-027: Building state is derived, mirrored, and drawn by the client

**Context:** The client has art for six building states (foundation, under construction, built, burning, broken, burnt to the ground) but the server only knew kind and level.

**Decision:** State is never stored twice. The `mirror_building` view (migration 0017) derives it: a pending `build` item in `construction_queue` is a `constructing` entity (its own mirror row, id = the queue item, with `since_us`/`until_us`; the client shows a foundation for the first 40% and the rising frame after that), an open `live_battles` row whose `ctx.dest` is the building's tile makes it `fire`, `condition = 'ruined'` is `burnt`, `'damaged'` is `broken`, else `built`. Triggers re-emit the building when the queue item changes and when a battle opens or finishes on its tile. `ruined` is set by the neglect rule of ADR-030.

**Consequences:** The client needs no extra API; the mirror stays disposable and reconcilable (the digest covers the new fields). Old events without a state are read as `built`. Rolling back is `database/rollbacks/0017_down.sql`.

## ADR-028: Lightyear removed; real-time stays on plain WebSockets

**Context:** Lightyear 0.31 was pinned in the workspace for a future netcode layer and never used. Live battles run on the server (`tol-core::realtime`, 20 ticks/s) and stream snapshots over `/battles/live/ws`; the world presence channel is `/live/world`.

**Decision:** Remove the dependency. Clients send intents and draw server snapshots; nothing is predicted client-side.

**Consequences:** Smaller dependency surface and build. If client-side prediction is ever needed it is a new decision.

## ADR-029: Short access tokens with rotating refresh tokens

**Context:** Access JWTs lived 7 days and could not be revoked.

**Decision:** Access tokens default to 1 hour. Sign-in also returns an opaque 256-bit refresh token, stored only as a SHA-256 hash in `refresh_tokens`. `POST /auth/refresh` rotates it (single use); presenting a rotated token revokes its whole family (theft detection, also used when two refreshes race). `POST /auth/logout` revokes the family. JWTs stay stateless, so revocation takes effect within one access lifetime.

**Consequences:** The client keeps the refresh token in its guest file and refreshes before falling back to the password. No per-request database lookup for auth.

## ADR-030: Training batches, ruin by neglect, and stored population

**Context:** Training was instant, damaged buildings never changed, and population was only a derived cap.

**Decision:**
- Training is a central per-player queue of batches (`training_queue`): one slot per batch, back to back, cost paid up front, supply counted while queued; a due batch becomes an army beside its own building in the settle step (and from the scheduler). Instant `recruit`/`reinforce` remain only as service methods for tests and tools; their routes are gone. Idle armies on one tile can merge.
- A building damaged for `ruin_after_hours` becomes `ruined` (no output, no training). Repair is a `repair` construction item, so it needs a builder.
- `settlements.population` grows toward housing with an exact exponential (independent of how often a player is settled) while food production is positive and shrinks while starving; workers come from it.

**Consequences:** Lazy settle stays the single place time-based state changes, keeping results independent of polling. Existing settlements start with full population, so no one loses workers on upgrade.

