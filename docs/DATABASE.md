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

Append-only claim ledger. The current owner is also denormalized onto `world_tiles` for fast map queries. Settlement grants and claims append a row in the same transaction that updates `world_tiles`.

A partial unique index (`tile_id WHERE released_at IS NULL`) enforces one current owner per tile while allowing historical rows.

| Column | Notes |
| --- | --- |
| `id` BIGSERIAL PK | Ledger row |
| `world_id` UUID FK | World |
| `tile_id` BIGINT FK | Cascades with the tile |
| `player_id` UUID FK NULL | Claimant, `ON DELETE SET NULL` |
| `kingdom_id` UUID NULL | Optional kingdom claim |
| `acquired_at` TIMESTAMPTZ | Claim time |
| `released_at` TIMESTAMPTZ NULL | Release time |
| `claim_reason` TEXT | `settlement` or `claim` |
| Current owner | Partial unique `(tile_id) WHERE released_at IS NULL` |

Claim transactions lock the target tile row, validate terrain/ownership/protection/adjacency/supply distance, deduct gold, update `world_tiles`, append the ledger row, and record a `territory.claimed` event in one transaction.

### `settlements`

The player's capital. Phase 2 allows one settlement per player.

| Column | Notes |
| --- | --- |
| `id` UUID PK | Settlement identifier |
| `world_id` UUID FK | Cascades on world delete |
| `player_id` UUID FK UNIQUE | Cascades with the player |
| `tile_id` BIGINT FK UNIQUE | The settlement tile |
| `name` TEXT | 1–32 characters after protocol validation |
| `level` INTEGER | Starts at 1; `CHECK (level <= 10)`; raised by settlement upgrades |
| `siege_breaches`, `last_breach_at` | **Deprecated** since Phase -5 (capitals are no longer conquered); kept for history, never written |
| `founded_at` TIMESTAMPTZ | Founding time |
| `population` BIGINT, `population_remainder` BIGINT | People living there (migration 0024) and the fraction of a person in millionths; NULL until the first settle, which sets it to the housing cap |

Founding also grants and protects the surrounding claimable tiles and inserts their ledger rows.

### `player_resources`

One row per player and resource kind.

| Column | Notes |
| --- | --- |
| `player_id`, `resource` | Composite primary key |
| `world_id` UUID FK | World scope |
| `amount` BIGINT | Non-negative stock |
| `capacity` BIGINT | Positive storage cap |
| `production_per_hour` BIGINT | Effective **net** hourly rate (buildings × happiness − army food upkeep); may be negative (migration 0006) |
| `accrual_remainder` BIGINT | Sub-unit remainder in unit-seconds (`0..3600`) so settling never loses production |
| `updated_at` TIMESTAMPTZ | Accrual cursor; advances in whole seconds |
| `starving_since` TIMESTAMPTZ | Food row only: when the food store ran dry under a negative net rate (drives desertion); NULL otherwise |

Registration inserts the configured starting inventory. Reads heal missing rows from configuration. Claims deduct gold with a conditional `UPDATE ... WHERE amount >= cost`, so concurrent claims cannot overspend.

### `buildings`

Completed buildings. `tile_id` is unique, so a tile holds at most one building.

| Column | Notes |
| --- | --- |
| `id` UUID PK | UUID v7 |
| `world_id`, `player_id`, `settlement_id` | Scope FKs |
| `tile_id` BIGINT FK UNIQUE | Occupied tile |
| `kind` SMALLINT | `BuildingKind` code (0 farm … 6 outpost, 7 barracks, 8 archery range, 9 stable) |
| `level` INTEGER | `>= 1` |
| `condition` TEXT | `intact`, `damaged` (half output) or `ruined` (no output) |
| `damaged_since` TIMESTAMPTZ | When it became damaged (migration 0023); after `ruin_after_hours` the settle step ruins it. Cleared by a repair |

### `construction_queue`

Pending, completed, and cancelled construction items. `cost` stores the charged cost for refunds. Partial unique indexes allow only one pending `build` per tile, one pending upgrade per building, and one pending settlement upgrade.

| Column | Notes |
| --- | --- |
| `kind` TEXT | `build`, `upgrade_building`, `upgrade_settlement`, `repair` (migration 0023) |
| `building_kind`, `building_id`, `tile_id` | Target; nullable by kind |
| `target_level` INTEGER | Level reached on completion |
| `cost` JSONB | `{food, wood, stone, gold}` charged at queue time |
| `started_at`, `completes_at` | Database-clock timestamps |
| `status` TEXT | `pending`, `completed`, `cancelled` |

### `players` refuge and shield columns

`refuge_until` (end of comeback bonuses; granted after a province loss or a homeland occupation), `refuge_relocations` (always 0 since Phase -5) and `homeland_shield_until` (no new homeland occupation before this instant).

### `armies`

| Column | Notes |
| --- | --- |
| `id` UUID PK, `world_id`, `player_id` | Scope |
| `name` TEXT | Non-blank |
| `spearmen`, `archers`, `cavalry` INTEGER | Non-negative; the sum must be positive (empty armies are deleted) |
| `q`, `r` | Current tile, or the departure tile while moving |
| `status` | `idle` or `moving`; a check constraint requires `dest_q`, `dest_r`, `departed_at`, `arrives_at` exactly when moving |
| `ready_at` | Cooldown: no new order before this instant |

Partial indexes cover idle armies by tile (defenders) and moving armies by `arrives_at` (due arrivals).

### `training_queue` (migration 0022)

One row per training batch in a player's central queue. Batches run back to back; a due batch is deleted and becomes an `armies` row beside its building inside the settle step (lock order: resources → settlement → construction queue → training queue → armies).

| Column | Notes |
| --- | --- |
| `id` UUID PK, `world_id`, `player_id` | Scope |
| `building_id` UUID FK | The training building (cascade: a demolished building drops its batches) |
| `unit_kind` SMALLINT | 0 spearman, 1 archer, 2 cavalry |
| `troops` INTEGER | Batch size at queue time |
| `cost` JSONB | Charged at queue time, refunded in full on cancel |
| `starts_at`, `completes_at` | Game-clock schedule |

### `refresh_tokens` (migration 0025)

| Column | Notes |
| --- | --- |
| `id` UUID PK, `family_id` UUID | A family is one sign-in; rotation keeps the family |
| `user_id`, `player_id` | Owner |
| `token_hash` BYTEA UNIQUE | SHA-256 of the token; the token itself is never stored |
| `expires_at`, `revoked_at` | Lifetime; reuse of a revoked token revokes the family |
| `replaced_by` UUID | The token this one was rotated into |

### `battles`

One row per resolved arrival. Stores every replay input (`seed`, `variance_percent`, terrain/fortification percents, attacker/defender/militia troops) beside the result (strengths, loss percents and losses, `tile_captured`, `plunder`). `UNIQUE (attacker_army_id, occurred_at)` makes double resolution impossible.

### Economy locking

Every economy command (and `claim_tile`) takes locks in one order: `player_resources` rows (`FOR UPDATE`) → `settlements` row → due `construction_queue` rows → tiles. The resource lock serializes a player's commands, so charges cannot overspend and a queue item cannot complete twice. Charges still use conditional `UPDATE ... WHERE amount >= cost`.

Military locking: per-tile battle advisory lock (`battle:{world}:{q}:{r}`; an arrival waits for any older arrival on the same tile). Battles that share a player also queue on that player's resources, so only fights between unrelated players run truly in parallel → `player_resources` rows of both players, sorted by player → army rows → tile rows. Economy commands take resources first, so the two never form a cycle.

Audit events: `refuge.granted`, chronicle entries `alliance_formed`, `alliance_ended`, `alliance_broken`, `army.deserted`, `army.recruited`, `army.reinforced`, `army.moved`, `army.arrived`, `army.repelled`, `army.disbanded`, `battle.resolved`, `territory.conquered`, `building.demolished`, `economy.collected`, `building.queued`, `building.completed`, `building.upgrade_queued`, `settlement.upgrade_queued`, `settlement.upgraded`, `construction.cancelled`.

### Territory model (migrations 0009–0011)

| Table / column | Notes |
| --- | --- |
| `world_tiles.tile_class` | `frontier` or `homeland`. A trigger (`protect_homeland`) rejects any change of `owner_player_id` or of the class on a homeland tile |
| `dm_threads` | `(player_low, player_high)` primary key (low < high); `requested_by`, `status` (`pending`/`accepted`/`blocked`), `blocked_by`, each side's read position. The messages are `chat_messages` rows on channel `dm:<low>:<high>` |
| `provinces` | `(world_id, center_q, center_r)` unique; created lazily. Province membership of a tile is computed (`tol-core::province`), never stored; a province is the tiles within hex distance 3 of its centre |
| `province_state` | status, `controller_player_id`, `kingdom_id`, `governor_player_id`, `previous_controller_player_id`, `restitution_player_id/until`, `version` |
| `province_intel` | `(player_id, province_id)` → `scouted_at`, snapshot |
| `sieges` | one active (`siege`/`occupied`) row per `(province, defender)` (partial unique index); `pressure`, `occupation_ends_at`, `plundered`, optimistic `version`. Statuses: `siege, occupied, captured, relieved, liberated, lifted` |
| `kingdoms`, `kingdom_members`, `kingdom_invites`, `vassalages` | Political layer; collapsing deletes members and clears `kingdom_id` markers but touches no personal data |
| `wars` | A side is a kingdom or a single player; `war_side_has(...)` resolves membership. `ends_at`, `extended`, `truce_until`, `ended_early_at` |
| `treaties` | `white_peace`, `cession`, `vassalage`; one pending per `(war, kind)` |
| `buildings.builder_player_id`, `culture`, `condition`, `captured_from`, `captured_at` | Attribution that survives conquest |
| `chronicle` | **Append-only** (trigger blocks edits and deletes; foreign-key cascades are allowed). `event_id` is a deterministic idempotency key (UUID v5 of the event key) so a replayed transition cannot record twice. `narrative` is a server template |
| `outbox` | Written in the same transaction as every chronicle event; `idempotency_key` unique; at-least-once delivery with backoff to a pluggable sink. This is the seam for a future SpacetimeDB mirror |

**Source of truth.** PostgreSQL is authoritative for everything, live and historical. SpacetimeDB is *not* part of this repository; mirrors consume the outbox and must treat the idempotency key as the event identity. Clients never write to either store.

**Integrity.** Every ownership change is one transaction (ledger, `world_tiles`, `province_state`, buildings, chronicle, outbox). Transitions are guarded by `WHERE status = $expected` (and `version`), so concurrent or replayed completions do nothing twice. `WorldService::reconcile` (also run by the scheduler) restores missing ledger rows, releases stale ones, clears orphaned province controllers and logs a `reconciled` chronicle entry for each repair.

**Rollback.** Migrations are forward-only; `database/rollbacks/0011_down.sql` … `0009_down.sql` undo them in descending order (see `database/rollbacks/README.md`). Rolling back discards the chronicle.

### Real-time battles and social (migrations 0012–0014)

| Table / column | Notes |
| --- | --- |
| `battles.mode`, `ticks`, `commands` | `auto` (legacy math), `sim` (headless engine), `live` (human-commanded); `commands` is the ordered `(tick, command)` log that replays the fight |
| `armies.status = 'fighting'` | Frozen inside an open live battle; no orders accepted |
| `live_battles` | Open fights: the full `ctx` (armies, militia, bonuses, seed) plus the command log, appended as orders are accepted; one open row per attacking army. Finishing closes the row and applies the result in one transaction guarded by `status = 'open'` |
| `chat_messages`, `chat_mutes`, `chat_reports` | Channels are `global`, `kingdom:{id}`, `dm:{low}:{high}`. A per-sender advisory lock makes the rate limit race-free |
| `alliance_proposals`, `alliances` | Sides are `(player, kingdom)` pairs; `tribute` is the escrowed pledge of *each* side; unique active pact per pair; `allied_players()` is the SQL membership check |
| `players.oathbreaker_until` | No new pacts until then |

Escrow is plain accounting on `player_resources` under the usual sorted row locks: the pledge is deducted when made and credited back (clamped to storage) when a pact or offer ends; a break credits the wronged side its own pledge plus the surviving half of the breaker's.

### Completion tables (migration 0015)

| Table | Notes |
| --- | --- |
| `resource_claims` | Refunds that did not fit in storage; consumed under the player's resource lock |
| `vision_shares` | `(alliance, sharer) -> map|full`; deleted when the alliance ends |
| `defence_grants` | `(alliance, owner) -> enabled`; deleted when the alliance ends |
| `battle_participants` | One row per participant per battle (`attacker`, `defender`, `ally_defender`) with kingdom, war, siege and homeland snapshots, units in/lost and plunder; backfilled from `battles`; indexed by world/time, player, kingdom, war |
| `vassalages.suspended`, `tribute_ledger` | Tribute records (`pending`, `delivered`, `missed`) with basis, rate and amount |
| `kingdom_policies`, `kingdom_policy_log` | Active value, scheduled value and activation time per key; append-only change log |

Outposts need no table: they are `buildings` rows of kind 6 (the extracted resource comes from the tile row). **Lock order** is unchanged; tribute and escrow never lock two players' resources in one transaction (tribute is debited in the vassal's settle and credited in the overlord's), so they cannot deadlock with battles.

### Mirror tables (migration 0016)

`mirror_<entity>` views (player, settlement, tile, province, kingdom, member, alliance, building, army, resource, grant) define the canonical row mirrored to SpacetimeDB. `mirror_emit()` AFTER triggers on the source tables insert `state.<entity>` rows into `outbox` in the same transaction (`player_resources` has no trigger). `sync_checkpoint(world_id, entity)` stores the last reconciliation and the verified outbox position (`entity = '_outbox'`); `sync_audit` is the append-only audit trail of findings and repairs. Verified up/down on a copy of the development database with row counts unchanged.

### Migration 0015 rollback and backfill (verified on a copy of the dev database)

`0015_down.sql` conserves value (held claims return to stock; total 4,600,997 before and after) and drops the seven 0015 tables, leaving `battles` intact. It is **lossy** for data that exists only in those tables: ally-defender rows, kingdom/war snapshots, the tribute ledger, policies and their log, vision/defence grants. Re-applying 0015 rebuilds `battle_participants` only from `battles` (two rows per battle), so the copy went from 1,592 rows to 1,606 (803 battles × 2): the difference is rows the live code never wrote for some battles, and the rebuild cannot recreate ally-defender or snapshot columns. Take a backup before applying or rolling back 0015, and do not treat a rollback-then-reapply as a no-op.

## Read patterns

- One chunk: lookup `world_chunks` existence, then select tiles by `(world_id, chunk_x, chunk_y)` ordered by `q, r`.
- One tile: select by `(world_id, q, r)`.
- Batch: the API loops chunk coordinates and skips out-of-bounds chunks.
- Materialization: insert the chunk marker, bulk insert tiles with `ON CONFLICT DO NOTHING`, read back, verify the expected tile count, commit.
- Settlement founding: materialize the surrounding chunks, lock the region, validate spacing/ownership, insert the settlement, grant protected tiles, append ledger rows and an event.
- Territory: select `world_tiles WHERE owner_player_id = $1 ORDER BY q, r`.

## Backup and retention

- Back up the PostgreSQL volume or use `pg_dump` on a schedule.
- Game events are pruned by age; adjust `EVENT_RETENTION_DAYS` as needed.
- Do not run destructive migrations without a backup. The schema is designed for forward-only migrations.

### Building states (migration 0017)

`buildings.condition` also allows `ruined`. `mirror_building` now carries `state` (`constructing` from a pending `construction_queue` build, `fire` while a live battle is open on the tile, `burnt` for `ruined`, `broken` for `damaged`, else `built`) plus `since_us`/`until_us` for construction. New triggers: `mirror_construction` on `construction_queue` and `mirror_battle_state` on `live_battles` (touches the buildings on the battle's tile so the normal building trigger re-emits them). Rollback: `database/rollbacks/0017_down.sql`.

## harvested_props, tile_traffic (migrations 0018, 0019)

`harvested_props (world_id, q, r, prop_index, harvested_by, harvested_at, respawn_at)` holds props that are gone until
`respawn_at`. `tile_traffic (world_id, q, r, wear, updated_at)` counts crossings by marching armies; the stored wear is
as of `updated_at` and decays with `tol_core::traffic::HALF_LIFE_SECS` when read. Rollbacks: `database/rollbacks/0018_down.sql`,
`0019_down.sql`.

## Profile, names, achievements, account links (migration 0020)

`players` gains `name_key` (the skeleton of the display name, UNIQUE where not null: it makes a name claim race-safe),
`name_set`, `name_changed_at`, `title`, `avatar`, `bio` (at most 80 characters) and `tutorial_step` (0-100).
`player_achievements (player_id, achievement_id, tier, claimed_at)` has one row per claimed tier (its primary key makes a
claim idempotent); progress itself is never stored but derived from `game_events` (new index `(player_id, event_type)`),
`world_tiles`, `battle_participants` and `settlements`. `account_links (user_id, provider, subject)` holds the linked
Google Play Games account (one per user, `(provider, subject)` unique). `users.deleted_at` marks an anonymized account.
Rollback: `database/rollbacks/0020_down.sql`.
