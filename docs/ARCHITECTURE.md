# Architecture

## Goals

The Open Lands is a persistent shared world with a server-authoritative simulation. Clients render and request actions; they never decide outcomes. The deployment must be reproducible, self-hosted, and independent of managed game backends.

Primary constraints:

- Rust across client, server, and tooling.
- Deterministic world generation from a seed.
- Chunked persistence; never load the whole world into memory.
- PostgreSQL as the source of truth for mutable state.
- No Unity, Unreal, Firebase, PlayFab, or Photon.
- Android client built from the same workspace as the backend.

## Components

```
Android client (Bevy) ──HTTP/JSON──> API (Axum) ──SQLx──> PostgreSQL
                                          │
                                          └──> World service (chunk generation)
Scheduler ──SQLx──> PostgreSQL
```

| Component | Responsibility |
| --- | --- |
| `tol-client` | Bevy application, desktop and Android rendering, future API client |
| `tol-api` | HTTP surface, authentication, player-facing world reads |
| `tol-world` | World registry, chunk materialization, tile access |
| `tol-scheduler` | Periodic maintenance: protection expiry, event retention, stats |
| `tol-core` | Pure gameplay logic: hex math, generation, economy, claim rules |
| `tol-model` | Shared domain types and stable IDs |
| `tol-config` | Validated world, protection, and economy configuration |
| `tol-protocol` | JSON request/response types shared by client and server |
| `tol-worldgen` | Offline CLI inspector for generated terrain |

The server is split into a library (`tol-api`) and a binary. This keeps handlers testable and allows integration tests to construct the router with a test pool.

## Request flow

1. Axum accepts the request and applies middleware: request ID, tracing, CORS, per-IP rate limiting, body limit.
2. Protected routes require a Bearer JWT. The extractor validates the signature, expiry, user ID, and active player ID.
3. Handlers validate all user-controlled fields before touching the database.
4. World reads call `WorldService`, which materializes a chunk on first access and then reads persisted rows.
5. Errors are serialized as a consistent `ApiErrorBody` with a stable machine-readable code.

## World generation

Terrain is a pure function of `(seed, q, r)`:

- Elevation, moisture, and temperature are independent fractal value-noise fields with fixed salts.
- Terrain classification uses thresholds on those fields plus neighbour checks for coastlines.
- Resources and richness are deterministic hashes of the coordinate and salt.
- Chunk generation only emits coordinates whose odd-r offset falls inside the configured rectangular world.
- The same seed and configuration always produce the same terrain on client, server, and CLI.

Generation is **chunk independent**, so any chunk can be produced in any order without generating neighbours. This makes persistence idempotent and retries safe.

`WorldService` persists the first generated copy of a chunk in `world_chunks` and its tiles in `world_tiles` using `ON CONFLICT DO NOTHING`. Mutable state (ownership, protection, exploration) lives on the persisted tile row. Terrain columns are a cache of the deterministic result, not a second source of truth.

## Persistence model

- `users` stores credentials and normalized lookup keys.
- `players` binds a user to a world and holds display identity.
- `worlds` stores the authoritative world configuration after first creation.
- `world_chunks` and `world_tiles` store materialized terrain and mutable tile state.
- `territory_ownership` is the append-only claim ledger; current ownership is denormalized onto `world_tiles`.
- `game_events` is an append-only audit and gameplay event trail.

On startup the API and scheduler run embedded migrations, then `ensure_world`. If the world row already exists, database values win; environment defaults only seed the first creation.

## Authentication and security

- Passwords are hashed with Argon2id using a random per-password salt.
- Hashing and verification run on a blocking thread so they cannot stall the async runtime.
- Access tokens are HS256 JWTs containing the user ID (`sub`), active player ID (`pid`), issue time, expiry, and a unique token ID.
- JWTs are stateless. Revocation requires either short lifetimes plus refresh rotation or a server-side denylist; this is a Phase II decision.
- The API enforces a per-IP token bucket (default 20 requests/second, burst 40).
- Request bodies are limited to 256 KiB.
- Generic error responses avoid leaking whether a username exists.
- The production configuration rejects the development JWT secret prefix.

## Determinism and offline accrual

The economy crate computes resource accrual from elapsed time rather than tick-by-tick simulation where possible. This supports offline progression without mutating state every second. Any future real-time battle must be server-authoritative and reconciled against the persistent world state.

## Deployment

Docker Compose runs PostgreSQL, the API, and the scheduler. The `edge` profile adds Caddy for TLS termination and compression. The runtime image is Debian slim, runs as a non-root user, and contains only the two server binaries and CA certificates.

Operational expectations:

- Back up PostgreSQL volumes on a schedule.
- Run one scheduler replica unless ticks become idempotent and leader-elected.
- Terminate TLS at Caddy or an upstream load balancer.
- Keep `JWT_SECRET` and database credentials in a secret store, not in images or source control.

## Deliberate Phase I limits

- No gameplay mutation endpoints yet (claims, builds, armies).
- No WebSocket/real-time transport; Lightyear is pinned but disabled.
- No refresh tokens or token revocation.
- No client-server integration in the Bevy client.
- Chunk batch radius is capped at 1 to bound response size.
- Rate limiting uses the peer IP; behind a proxy, configure trusted forwarded headers before relying on it publicly.
