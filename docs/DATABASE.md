# Database

PostgreSQL 17. Migrations live in `database/migrations` and are embedded into the API and scheduler binaries with `sqlx::migrate!`.

Both services run migrations on startup. This is convenient for self-hosted deployments and safe because migrations are ordered and recorded in `_sqlx_migrations`.

## Conventions

- All primary keys are application-generated UUIDs except append-only ledgers and tiles.
- Identity, world, chunk, and event tables use UUID v7, which is time-sortable.
- Timestamps are `TIMESTAMPTZ`, stored in UTC.
- Terrain and resource codes are small integers with stable mappings in `shared/game-model`.
- Foreign keys use explicit `ON DELETE` behavior.
- Migrations are append-only. Never edit an applied migration; add a new one.

## Tables

### `users`

Credentials and identity.

| Column | Notes |
| --- | --- |
| `id` UUID PK | Application-generated UUID v7 |
| `username` TEXT | Original casing for display |
| `username_lower` TEXT UNIQUE | Normalized lookup key |
| `password_hash` TEXT | Argon2id PHC string, includes salt and parameters |
| `created_at`, `updated_at` | UTC timestamps |

### `worlds`

The authoritative world registry.

| Column | Notes |
| --- | --- |
| `id` UUID PK | World identifier |
| `name` TEXT UNIQUE | Default `The Open Lands` |
| `seed` BIGINT | Deterministic generation seed |
| `width`, `height` INTEGER | Logical world size in odd-r offset cells, 16–4096 |
| `chunk_size` INTEGER | Tiles per chunk side, 4–64 |
| `created_at` | Creation time |

On startup, `ensure_world` inserts the configured world if absent and then reads the row back. Existing database values win over environment defaults, preventing a config change from silently reshaping a live world.

### `players`

One player per user per deployment. The schema currently enforces one player per user (`user_id UNIQUE`); multi-character support would require a migration.

| Column | Notes |
| --- | --- |
| `id` UUID PK | Player identifier used on tiles and events |
| `user_id` UUID UNIQUE FK | Owning user |
| `world_id` UUID FK | Home world |
| `display_name`, `civilization` | Public identity |
| `created_at`, `last_active_at` | Activity tracking |

Indexes: `players_world_idx`, `players_last_active_idx`.

### `game_events`

Append-only event and audit trail.

| Column | Notes |
| --- | --- |
| `id` BIGSERIAL PK | Event sequence |
| `world_id` UUID FK | Nullable if the world is deleted |
| `player_id` UUID FK | Nullable if the player is deleted |
| `event_type` TEXT | Namespaced type, for example `player.registered` |
| `payload` JSONB | Event-specific data |
| `created_at` | Event time |

Indexes: `(world_id, created_at DESC)`, `(player_id, created_at DESC)`, `(event_type)`. The scheduler prunes events older than `EVENT_RETENTION_DAYS` (default 90).

### `world_chunks`

Materialization marker for a chunk.

| Column | Notes |
| --- | --- |
| `id` BIGSERIAL PK | Chunk row |
| `world_id` UUID FK | Cascades on world delete |
| `chunk_x`, `chunk_y` INTEGER | Chunk coordinates |
| `generated_at` TIMESTAMPTZ | First materialization time |
| UNIQUE | `(world_id, chunk_x, chunk_y)` |

### `world_tiles`

Persisted tiles, including mutable state.

| Column | Notes |
| --- | --- |
| `id` BIGSERIAL PK | Tile identifier returned by the API |
| `world_id` UUID FK | Cascades on world delete |
| `q`, `r` INTEGER | Axial coordinates |
| `chunk_x`, `chunk_y` INTEGER | Denormalized chunk for range reads |
| `terrain` SMALLINT | Stable `TerrainType` code |
| `resource` SMALLINT NULL | Stable `ResourceKind` code |
| `richness` SMALLINT | 0–5; 0 for non-resource tiles |
| `owner_player_id` UUID FK NULL | Current owner, `ON DELETE SET NULL` |
| `kingdom_id` UUID NULL | Reserved for kingdoms |
| `explored` BOOLEAN | Visibility flag |
| `protected_until` TIMESTAMPTZ NULL | Protection expiry |
| `created_at` | Materialization time |
| UNIQUE | `(world_id, q, r)` |

Indexes: chunk lookup, owner (partial), kingdom (partial).

Terrain content is deterministic from the seed. These columns act as a durable cache and hold mutable ownership/protection state.

### `territory_ownership`

Append-only claim ledger. The current owner is also denormalized onto `world_tiles` for fast map queries.

| Column | Notes |
| --- | --- |
| `id` BIGSERIAL PK | Ledger row |
| `world_id` UUID FK | World |
| `tile_id` BIGINT FK | Cascades with the tile |
| `player_id` UUID FK NULL | Claimant, `ON DELETE SET NULL` |
| `kingdom_id` UUID NULL | Optional kingdom claim |
| `acquired_at` TIMESTAMPTZ | Claim time |
| `released_at` TIMESTAMPTZ NULL | Release time |
| `claim_reason` TEXT | Default `claim` |
| UNIQUE `tile_id` | Initially immediate, deferrable |

Future claim transactions must update `world_tiles` and append a ledger row in the same transaction.

## Read patterns

- One chunk: lookup `world_chunks` existence, then select tiles by `(world_id, chunk_x, chunk_y)` ordered by `q, r`.
- One tile: select by `(world_id, q, r)`.
- Batch: the API loops chunk coordinates and skips out-of-bounds chunks.
- Materialization: insert the chunk marker, bulk insert tiles with `ON CONFLICT DO NOTHING`, read back, verify the expected tile count, commit.

## Backup and retention

- Back up the PostgreSQL volume or use `pg_dump` on a schedule.
- Game events are pruned by age; adjust `EVENT_RETENTION_DAYS` as needed.
- Do not run destructive migrations without a backup. The schema is designed for forward-only migrations.
