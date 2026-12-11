# The Open Lands

A self-hosted, persistent, shared-world strategy game for Android, written in Rust.

Players found settlements, claim hexagonal territory, gather resources, build armies, and compete or cooperate on one authoritative world. The world is generated from a seed, stored in PostgreSQL, and served by a Rust backend. The Android client is built with Bevy and GameActivity.

This repository is at the **Phase VII** stage: the full server and a playable Bevy client (desktop and Android). Players found a protected settlement, claim hexes, build and upgrade an economy that accrues offline (with a population that grows toward its housing), train troops in batches through a central queue, merge armies, march and fight deterministic battles, and repair or lose damaged buildings. Land is organised in three layers: a **permanent homeland** that can be occupied but never taken, **frontier provinces** that are conquered through scouting, siege, occupation and capture, and **kingdoms** that rise and collapse without ever erasing a player's home, culture or property. The world keeps a narrated chronicle. Chat, escrowed alliances, leaderboards and **real-time battles** (instant matchmaking by war, human takeover over WebSocket, deterministic replay) are in. Held refunds, shared vision, joint defence, vassal tribute, kingdom policies, outposts and permanent combat history complete the social layer. The client plays all of it, including live battles over WebSocket; sessions use short access tokens with rotating refresh tokens.

## Stack

| Layer | Technology |
| --- | --- |
| Client | Rust, Bevy 0.20, GameActivity, Android minSdk 26 |
| Backend | Rust, Axum 0.8, Tokio, SQLx 0.9 |
| Database | PostgreSQL 17 |
| Auth | Argon2id password hashing, HS256 JWT |
| Edge | Caddy (optional production profile) |
| Deployment | Docker Compose, self-hosted |

Pinned toolchain: Rust 1.97.1. See `rust-toolchain.toml`.

## Repository layout

```
client/android-game/     Bevy client, desktop binary, Android Gradle project
server/api/              HTTP API, authentication, player and world routes
server/world-server/     World persistence and chunk materialization
server/scheduler/        Background tick, protection expiry, event retention
shared/game-model/       Stable IDs, terrain, resources, world entities
shared/game-config/      World, protection, and economy configuration
shared/game-core/        Pure hex math, deterministic generation, rules
shared/protocol/         Wire DTOs shared by client and server
tools/world-generator/   CLI world inspector (ASCII and JSON)
database/migrations/     SQL migrations embedded into API and scheduler
docs/                    Architecture, API, database, design, decisions
docker/                  Container and edge configuration
```

## Quick start with Docker

```sh
cp .env.example .env
# Replace JWT_SECRET before any non-local deployment.
docker compose up --build
```

The API listens on `http://localhost:8080`. PostgreSQL is exposed on port 5432.

```sh
curl -i http://localhost:8080/health
curl -i http://localhost:8080/health/ready
```

Register a player:

```sh
curl -s -X POST http://localhost:8080/api/v1/auth/register \
  -H 'content-type: application/json' \
  -d '{"username":"founder_01","password":"correct horse battery staple","civilization":"Highland Vale"}'
```

Use the returned token to request the world:

```sh
TOKEN="<token from the response>"
curl -s http://localhost:8080/api/v1/world -H "authorization: Bearer $TOKEN"
curl -s "http://localhost:8080/api/v1/world/chunks?cx=0&cy=0&radius=0" \
  -H "authorization: Bearer $TOKEN"

# Found a capital, then claim an adjacent tile.
curl -s -X POST http://localhost:8080/api/v1/settlements \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -d '{"name":"Dawn Watch"}'
curl -s http://localhost:8080/api/v1/territory \
  -H "authorization: Bearer $TOKEN"
```

## Local development without rebuilding containers

Start only PostgreSQL:

```sh
docker compose up -d postgres
```

Then run the services from the host:

```sh
export DATABASE_URL=postgres://tol:tol_dev_password@localhost:5432/tol
export JWT_SECRET=dev-only-change-me-0123456789abcdef0123456789abcdef
cargo run -p tol-api
```

The scheduler can run alongside it:

```sh
cargo run -p tol-scheduler
```

Run one scheduler tick and exit:

```sh
RUN_ONCE=true cargo run -p tol-scheduler
```

Inspect generated terrain without a database:

```sh
cargo run -p tol-worldgen -- info
cargo run -p tol-worldgen -- chunk 0 0
cargo run -p tol-worldgen -- chunk 2 1 --format json
cargo run -p tol-worldgen -- tile 10 10
```

## Desktop client

```sh
cargo run -p tol-client
```

The client currently renders a deterministic hex-terrain backdrop and title screen. It does not yet talk to the API.

## Android build

Prerequisites: Android SDK with platform 37, NDK 28.2.13676358, JDK 21, cargo-ndk 4.1.2.

```sh
export ANDROID_HOME="$HOME/Library/Android/sdk"
export ANDROID_NDK_ROOT="$ANDROID_HOME/ndk/28.2.13676358"
export JAVA_HOME="$(/usr/libexec/java_home -v 21)"

cargo ndk -t arm64-v8a -P 26 \
  -o client/android-game/android/app/src/main/jniLibs \
  build -p tol-client --release

cd client/android-game/android
./gradlew assembleDebug
```

The debug APK is written to `client/android-game/android/app/build/outputs/apk/debug/app-debug.apk`.

See `docs/ANDROID_BUILD.md` for details and troubleshooting.

## Quality checks

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Live PostgreSQL economy tests (skipped when DATABASE_URL is unset)
DATABASE_URL=postgres://tol:tol_dev_password@localhost:5432/tol cargo test -p tol-world
```

## Documentation

- `docs/ARCHITECTURE.md` — runtime components, data flow, determinism, security
- `docs/GAME_DESIGN.md` — game loop, rules and current scope
- `docs/API.md` — endpoints, payloads, errors, rate limits
- `docs/DATABASE.md` — schema, constraints, migration policy
- `docs/ANDROID_BUILD.md` — toolchain, native build, Gradle, APK
- `docs/DECISIONS.md` — architecture decision records

## Configuration

All configuration comes from environment variables. See `.env.example`.

Important values:

- `DATABASE_URL` — PostgreSQL connection string.
- `JWT_SECRET` — at least 32 bytes. Production startup rejects the `dev-only` prefix.
- `WORLD_SEED`, `WORLD_WIDTH`, `WORLD_HEIGHT`, `WORLD_CHUNK_SIZE` — world creation defaults. Once the world exists, database values are authoritative.
- `RATE_LIMIT_PER_SECOND`, `RATE_LIMIT_BURST` — per-IP request budget.
- `CORS_ORIGINS` — comma-separated origins, or `*` for development.

Never commit `.env` or production secrets.

## Status

Implemented:

- Rust workspace with shared domain, protocol, and configuration crates.
- Deterministic chunk-independent world generation with tests.
- PostgreSQL schema and migrations.
- Registration, login, JWT auth, player profile.
- Starting resource inventory for every new player.
- Settlement founding with server-selected or explicit locations.
- Protected starting territory, adjacent claiming, gold costs, and ownership ledger transitions.
- Territory and resource read endpoints.
- Lazy offline resource accrual, buildings, construction queue, settlement levels, population, and happiness.
- Economy endpoints: snapshot, collect, build, upgrade, cancel, demolish.
- Armies: recruitment, supply and food upkeep, A* movement orders, deterministic combat with replayable battle reports, and plunder.
- Permanent homelands (database-enforced), provinces, the siege/occupation/capture lifecycle, restitution and refuge, kingdoms, wars, treaties, vassalage, and an append-only chronicle with an outbox for external mirrors.
- Injectable server clock and `ECONOMY_CONFIG_PATH` balance overrides.
- World info, chunk batch, and single tile endpoints.
- Background scheduler with protection expiry, settlement counts, and event retention.
- Multi-stage Docker image and Compose deployment.
- Bevy desktop title scene and arm64 Android Gradle project.

Next:

- Real-time battle transport with Lightyear.
- Client authentication, world streaming, and map interaction.
- Observability, backups, and operational runbooks.
