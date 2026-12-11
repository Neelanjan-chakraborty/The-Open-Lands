# HTTP API

Base URL in local development: `http://localhost:8080`.

All gameplay endpoints are versioned under `/api/v1`. Requests and responses use JSON unless otherwise noted.

## Errors

Every handled error has the same shape:

```json
{
  "error": {
    "code": "VALIDATION_FAILED",
    "message": "one or more fields are invalid",
    "request_id": null,
    "details": {
      "fields": [
        { "field": "password", "message": "password must be between 10 and 128 characters" }
      ]
    }
  }
}
```

`request_id` is reserved for the propagated `x-request-id` header. `details` is only present for validation failures.

Stable codes:

| HTTP | Code | Meaning |
| --- | --- | --- |
| 400 | `CHUNK_OUT_OF_BOUNDS` | Requested chunk is outside the world |
| 400 | `TILE_OUT_OF_BOUNDS` | Requested tile is outside the world |
| 401 | `UNAUTHORIZED` | Missing, malformed, expired, or invalid token |
| 401 | `INVALID_CREDENTIALS` | Username or password is wrong |
| 403 | `FORBIDDEN` | Authenticated but not allowed |
| 404 | `NOT_FOUND` | Resource does not exist |
| 409 | `CONFLICT` | Uniqueness conflict, such as a taken username |
| 409 | `SETTLEMENT_EXISTS` | The player already founded a settlement |
| 409 | `TILE_OCCUPIED` | The founding tile is already owned |
| 409 | `SETTLEMENT_TOO_CLOSE` | Too close to another settlement |
| 409 | `TERRITORY_OVERLAP` | Starting territory overlaps another player |
| 409 | `TERRITORY_PROTECTED` | The tile is protected |
| 409 | `TERRITORY_ALREADY_OWNED` | The tile already has an owner |
| 409 | `INSUFFICIENT_GOLD` | Not enough gold to claim the tile |
| 422 | `VALIDATION_FAILED` | One or more request fields are invalid |
| 422 | `INVALID_LOCATION` | Tile is outside the world or unusable |
| 422 | `WATER_TILE` | Water cannot be settled or claimed |
| 422 | `NO_SUPPLY_CONNECTION` | Tile is not adjacent to owned territory |
| 422 | `TOO_FAR_FROM_SUPPLY` | Tile is beyond supply range |
| 429 | `RATE_LIMITED` | Per-IP rate limit exceeded |
| 500 | `INTERNAL_ERROR` | Unhandled server failure |

Rate limiting defaults to 20 requests per second with a burst of 40, keyed by peer IP.

## Health

### `GET /health`

Returns `200 OK` when the process is alive. No authentication.

### `GET /health/ready`

Returns `200 OK` when the API can reach PostgreSQL. No authentication.

## Authentication

### `POST /api/v1/auth/register`

Creates a user and their first player in the default world, creates the starting resource inventory, then returns an access token and a refresh token.

Request:

```json
{
  "username": "founder_01",
  "password": "correct horse battery staple",
  "civilization": "Highland Vale"
}
```

Rules:

- Username: 3–24 characters, ASCII letters, digits, `_`, `-`; must start with a letter.
- Password: 10–128 characters.
- Civilization: optional, 2–32 characters, letters, digits, spaces, apostrophes, hyphens. Defaults to `Frontier`.

Response `200`:

```json
{
  "token": "<jwt>",
  "expires_at": "2026-12-05T13:00:00Z",
  "refresh_token": "<64 hex characters>",
  "refresh_expires_at": "2027-01-04T12:00:00Z",
  "player": {
    "player_id": "0198...",
    "user_id": "0198...",
    "world_id": "0198...",
    "username": "founder_01",
    "display_name": "founder_01",
    "civilization": "Highland Vale",
    "created_at": "2026-12-05T12:00:00Z",
    "last_active_at": "2026-12-05T12:00:00Z"
  }
}
```

Errors: `422 VALIDATION_FAILED`, `409 CONFLICT`, `429 RATE_LIMITED`.

### `POST /api/v1/auth/login`

Request:

```json
{
  "username": "founder_01",
  "password": "correct horse battery staple"
}
```

Response is the same `AuthResponse` as registration. Login updates `last_active_at`.

Errors: `401 INVALID_CREDENTIALS`, `422 VALIDATION_FAILED`, `429 RATE_LIMITED`.

### `POST /api/v1/auth/refresh`

`{ "refresh_token": "..." }` → a new `AuthResponse` (new access token **and** new refresh token; the old refresh token is spent). Presenting a refresh token that was already rotated is treated as theft: every token of that sign-in (its *family*) is revoked and the call fails. Errors: `401 UNAUTHORIZED` (unknown, expired, revoked or reused).

### `POST /api/v1/auth/logout`

`{ "refresh_token": "..." }` → `204`. Revokes the token's family; idempotent. Access tokens already issued stay valid until they expire (`JWT_TTL_SECONDS`, default 1 hour).

### Authorization header

Protected endpoints require:

```
Authorization: Bearer <token>
```

## Player

### `GET /api/v1/player/profile`

Returns the authenticated player's profile.

Response `200`:

```json
{
  "player_id": "0198...",
  "user_id": "0198...",
  "world_id": "0198...",
  "username": "founder_01",
  "display_name": "founder_01",
  "civilization": "Highland Vale",
  "created_at": "2026-12-05T12:00:00Z",
  "last_active_at": "2026-12-05T12:05:00Z"
}
```

Errors: `401 UNAUTHORIZED`, `404 NOT_FOUND`.

## World

### `GET /api/v1/world`

Returns the authoritative world configuration.

```json
{
  "world_id": "0198...",
  "name": "The Open Lands",
  "seed": 42,
  "width": 256,
  "height": 256,
  "chunk_size": 16
}
```

### `GET /api/v1/world/chunks?cx=0&cy=0&radius=0`

Returns one or more chunks. `cx` and `cy` are axial chunk indices. Because the odd-r offset world origin maps to axial `(0, 0)`, western rows extend into negative `q`; valid chunk columns can therefore be negative (for the default world, `cx` is `-8..=15` and `cy` is `0..=15`). `radius` defaults to `0` and is currently capped at `1`, producing up to a 3×3 block.

Chunks outside the world are omitted from the batch rather than failing the whole request. An empty `chunks` array means the request was entirely out of bounds.

```json
{
  "world_id": "0198...",
  "chunk_size": 16,
  "chunks": [
    {
      "world_id": "0198...",
      "cx": 0,
      "cy": 0,
      "chunk_size": 16,
      "tiles": [
        {
          "tile_id": 1,
          "q": 0,
          "r": 0,
          "terrain": "plains",
          "resource": "food",
          "richness": 3,
          "owner_player_id": null,
          "kingdom_id": null,
          "explored": true,
          "protected_until": null
        }
      ]
    }
  ]
}
```

Errors: `400 CHUNK_OUT_OF_BOUNDS` is not returned for batch requests; invalid `radius` produces `422 VALIDATION_FAILED`.

### `GET /api/v1/world/tiles?q=0&r=0`

Returns one tile, materializing its containing chunk if needed.

```json
{
  "tile_id": 1,
  "q": 0,
  "r": 0,
  "terrain": "plains",
  "resource": "food",
  "richness": 3,
  "owner_player_id": null,
  "kingdom_id": null,
  "explored": true,
  "protected_until": null
}
```

Errors: `400 TILE_OUT_OF_BOUNDS`, `401 UNAUTHORIZED`.

## Settlements and territory

A player may found one settlement. Founding grants every claimable tile within three hexes of the settlement (up to 37 tiles), protects the grant for the configured beginner window (72 hours by default), and records every tile in the ownership ledger. Gold is not spent when founding.

Claiming costs gold based on distance from the settlement (`50 + 25 * (distance - 1)`): the first ring beyond the starting land (distance 4) costs 125, the next (distance 5) costs 150. Tiles must be in bounds, land, unowned, unprotected, adjacent to the player's territory, and within the maximum supply distance (5, plus the settlement level's supply bonus).

### `POST /api/v1/territory/hives`

`{ q, r }`: buy the tile and its six neighbours in one purchase, 30% cheaper than buying them one by one (`tol_core::rules::HIVE_DISCOUNT_PERCENT`). Tiles that are water, outside the map, owned, protected or out of reach are left out; fewer than 3 claimable tiles is `422 HIVE_TOO_SMALL`. All or nothing: gold is taken once (`409 INSUFFICIENT_GOLD` leaves everything as it was). Returns `{ tiles, gold_spent, gold_remaining, saved }`. Each tile writes the usual ledger rows and a `territory.claimed` event with `hive: true`.

### `GET /api/v1/player/resources`

Settles the economy (see below) and returns the authenticated player's stock. `production_per_hour` reflects completed buildings and the happiness multiplier.

```json
{
  "resources": [
    {
      "resource": "food",
      "amount": 250,
      "capacity": 1000,
      "production_per_hour": 0,
      "updated_at": "2026-12-05T12:00:00Z"
    }
  ]
}
```

Starting gold is 250 so a new player can claim a few tiles immediately.

### `POST /api/v1/settlements`

Found the player's capital. Both coordinates are optional; when omitted the server selects a valid location near the world origin with room for a full starting territory.

Request:

```json
{
  "name": "Dawn Watch",
  "q": 4,
  "r": 2
}
```

`name` is optional, 2–32 characters, and defaults to the civilization name or a truncated "{civilization} Capital" when it fits. `q` and `r` must be provided together.

Response `201`:

```json
{
  "settlement": {
    "settlement_id": "0198...",
    "world_id": "0198...",
    "player_id": "0198...",
    "name": "Dawn Watch",
    "level": 1,
    "q": 4,
    "r": 2,
    "founded_at": "2026-12-05T12:10:00Z"
  },
  "granted_tiles": [
    {
      "tile_id": 42,
      "q": 4,
      "r": 2,
      "terrain": "plains",
      "resource": "food",
      "richness": 3,
      "owner_player_id": "0198...",
      "kingdom_id": null,
      "explored": true,
      "protected_until": "2026-12-08T12:10:00Z"
    }
  ],
  "protected_until": "2026-12-08T12:10:00Z"
}
```

Errors: `409 SETTLEMENT_EXISTS`, `409 TILE_OCCUPIED`, `409 SETTLEMENT_TOO_CLOSE`, `409 TERRITORY_OVERLAP`, `422 WATER_TILE`, `422 INVALID_LOCATION`.

### `GET /api/v1/settlements/me`

Returns the authenticated player's settlement.

Errors: `404 NOT_FOUND`, `401 UNAUTHORIZED`.

### `GET /api/v1/territory`

Returns every tile currently owned by the player, ordered by `q`, then `r`.

```json
{
  "tiles": [ { "tile_id": 42, "q": 4, "r": 2, "terrain": "plains", "owner_player_id": "0198...", "protected_until": null } ],
  "total": 8
}
```

### `POST /api/v1/territory/claims`

Claim one adjacent tile.

Request:

```json
{ "q": 5, "r": 2 }
```

Response `200`:

```json
{
  "tile": {
    "tile_id": 57,
    "q": 5,
    "r": 2,
    "terrain": "forest",
    "resource": "wood",
    "richness": 4,
    "owner_player_id": "0198...",
    "kingdom_id": null,
    "explored": true,
    "protected_until": null
  },
  "gold_spent": 75,
  "gold_remaining": 175,
  "distance_from_supply": 2
}
```

Errors: `409 TERRITORY_ALREADY_OWNED`, `409 TERRITORY_PROTECTED`, `409 INSUFFICIENT_GOLD`, `422 WATER_TILE`, `422 NO_SUPPLY_CONNECTION`, `422 TOO_FAR_FROM_SUPPLY`, `422 INVALID_LOCATION`.

The claim settles the player's economy first, so freshly produced gold is spendable.

## Economy and construction

Accrual is **automatic and lazy**: every economy request first *settles* the player inside one transaction. Production is applied from the stored cursor up to the database clock, never a client clock, clamped to storage capacity. Construction items that are due complete in `completes_at` order, and production is accrued up to each completion instant before the new rates apply, so results do not depend on when the player polls. A sub-unit remainder is persisted, so frequent polling never loses production. `POST /economy/collect` is an explicit settle that also records an `economy.collected` event when something was gained; reads settle silently.

Rules:

- Buildings: `farm`, `lumberyard`, `quarry`, `market`, `house`, `storehouse`; levels 1–3. One building per owned land tile; the settlement tile is reserved.
- At most 2 pending construction items per player. Cost is deducted atomically at queue time.
- Population: `capacity` is housing (settlement base + houses); `current` people live there and grow toward it (20% of the gap per hour while food production is positive, −5% per hour while starving). Each building employs workers from `current`; pending items reserve theirs. `free = current − used`.
- Repair: a damaged building (half output) falls into ruin (no output, `ruined: true`) after 48 hours. `POST /buildings/{id}/repair` queues a `repair` item (needs a builder) costing 50% of its level's cost, 100% for a ruin; `409 NOT_DAMAGED` for an intact building.
- Happiness (0–100) scales production from 50% to 110%. It falls with overcrowding and food shortfall.
- Settlement levels 1–5. Upgrading needs gold/wood/stone, a count of completed buildings, and no pending settlement upgrade. Higher levels raise storage, population, and supply range.
- Cancelling a pending item refunds 50% of its cost (rounded down, clamped to capacity). Completed items cannot be cancelled.

Shared response `economy` object:

```json
{
  "server_time": "2026-12-05T12:00:00Z",
  "settlement_level": 1,
  "max_settlement_level": 5,
  "resources": [ { "resource": "food", "amount": 250, "capacity": 1000, "production_per_hour": 44, "updated_at": "..." } ],
  "population": { "capacity": 6, "used": 2, "free": 3, "current": 5 },
  "happiness": 100,
  "production_multiplier_percent": 110,
  "supply_bonus": 0,
  "buildings": [ { "id": "0198...", "kind": "farm", "level": 1, "q": 1, "r": 2, "created_at": "..." } ],
  "queue": [ { "id": "0198...", "kind": "build", "building_kind": "farm", "building_id": null, "q": 1, "r": 2, "target_level": 1, "started_at": "...", "completes_at": "..." } ]
}
```

| Endpoint | Purpose |
| --- | --- |
| `GET /api/v1/economy` | Settle and return the `economy` object |
| `POST /api/v1/economy/collect` | Settle; returns `{ "gained": {food,wood,stone,gold}, "economy": ... }` |
| `GET /api/v1/buildings` | Completed buildings |
| `DELETE /api/v1/buildings/{id}` | Demolish a completed building (50% refund of everything spent on it). `409 BUILDING_BUSY` while it has construction in progress |
| `POST /api/v1/buildings` | Queue a build: `{ "kind": "farm", "q": 1, "r": 2 }` → `201 { "item", "economy" }` |
| `POST /api/v1/buildings/{id}/upgrade` | Queue a building upgrade → `201 { "item", "economy" }` |
| `POST /api/v1/buildings/{id}/repair` | Queue a repair of a damaged or ruined building → `201 { "item", "economy" }` |
| `POST /api/v1/buildings/{id}/move` | Put a finished building on another tile of your land: `{ "q", "r" }` → the economy snapshot. Same placement rules as a new building; free; refused (`409`) for outposts or a building being upgraded |
| `POST /api/v1/settlements/me/upgrade` | Queue a settlement upgrade → `201 { "item", "economy" }` |
| `POST /api/v1/settlements/me/relocate` | **Superseded.** A homeland is permanent and fixed, so this always answers `409 HOMELAND_FIXED` (kept for client compatibility) |
| `GET /api/v1/construction` | Pending queue |
| `DELETE /api/v1/construction/{id}` | Cancel → `{ "item_id", "refunded", "economy" }` |

Errors: `404 SETTLEMENT_NOT_FOUND`, `404 BUILDING_NOT_FOUND`, `404 QUEUE_ITEM_NOT_FOUND`, `403 TILE_NOT_OWNED`, `409 TILE_OCCUPIED`, `409 TOO_CLOSE`, `422 TILE_OBSTRUCTED`, `409 ALREADY_QUEUED`, `409 INSUFFICIENT_RESOURCES`, `409 INSUFFICIENT_POPULATION`, `409 QUEUE_FULL`, `409 MAX_LEVEL`, `409 UPGRADE_REQUIREMENT_UNMET`, `409 QUEUE_ITEM_NOT_CANCELLABLE`, `422 WATER_TILE`, `422 INVALID_LOCATION`, `422 VALIDATION_FAILED` (unknown building kind, bad id).

## Armies and combat

Clients send only intents. The server decides arrival times, battle outcomes, losses, plunder, and ownership. Arrivals resolve **lazily and in order**: any army, battle, or economy request (and every scheduler tick) first resolves all armies whose `arrives_at` has passed, oldest first, under a per-tile advisory lock; fights involving the same player also queue on that player's resources. A battle is a pure function of inputs stored with its report, so any report can be replayed with `tol_core::combat::resolve`.

Rules:

- Refuge (comeback help): after a real loss (a province captured, or a homeland occupation ending) the player keeps everything they own and receives, once per 7-day window: a care package (150 food, 150 wood, 100 stone, 100 gold, limited by storage), a free "Refugee Guard" of 6 spearmen if army supply allows, +50% production, 50% cheaper and faster construction, and 50% cheaper land claims. A lost province also protects the player's remaining tiles for 48 hours. `GET /economy` shows `refuge_until`.
- Hunger: the food bill is paid from the stockpile. While the food store is empty and the net rate is negative, 10% of every army (at least one soldier per unit type) deserts each hour, until the bill is covered. Deserters are logged as `army.deserted` events.
- Units: `spearman` (6 atk / 10 def), `archer` (10 / 5), `cavalry` (14 / 8, twice the speed, 2 supply). Each costs resources and eats food every hour; the food rate shown in the economy is net of army upkeep and may be negative.
- Supply cap: `12 + 8 × settlement level`, counted across all of a player's armies **and queued training batches**.
- Training: troops are never instant. Batches run one at a time from a central queue; a batch takes `train_seconds_per_unit × batch_size` seconds (spearman 12 s, archer 18 s, cavalry 30 s per unit), 10% less per level of the training building above 1. A finished batch becomes an army (named after its unit, e.g. `Spearmen 3F2A`) on the first free passable tile next to its building; `GET /armies`, every economy read and the scheduler complete due batches.
- Troops are trained in buildings: every unit kind in an order needs a finished, undamaged Barracks (spearmen), Archery Range (archers) or Stable (cavalry); otherwise `409 NEEDS_TRAINING_BUILDING`. The Town Hall trains builders only. Recruits appear at the settlement. Reinforcement only works for an idle army standing on the settlement tile. Both set a short `ready_at` cooldown.
- Movement: one order per idle, ready army, to a land tile within 12 hexes. Cost uses A\* over deterministic terrain (mountains and swamps are slow, water is impassable); speed is the slowest unit in the army; `arrives_at = now + route time`.
- Arrival: an unowned or own tile stations the army (and records *intel* on that province). Hostile land needs an **active war** with its owner, otherwise the army is repelled; protected land also repels. Otherwise a battle is fought against the owner's idle armies on that tile, plus free militia and fortification on a homeland settlement tile. Enemy armies standing on land that is not theirs can also be fought (this is how an occupier is beaten) when the two sides are at war.
- Resolution: **every clash is fought by the deterministic real-time engine** (`tol_core::realtime`), seeded from the world seed, army, tile and arrival time. If nobody is connected it runs headless and instantly, so no one ever waits; if a participant is connected it is held open as a *live battle* (below). Defenders get terrain, fortification and free militia on a homeland settlement tile. The loser is routed (lost) unless it *retreated* in time; survivors are applied exactly. A winner plunders 20% of the loser's stockpile (bounded by free storage; resources are conserved). A battle never transfers land.
- Winning armies get a battle cooldown before their next order.

| Endpoint | Purpose |
| --- | --- |
| `GET /api/v1/armies` | The player's armies |
| `POST /api/v1/training` | Queue training batches: `{ "kind": "spearman", "batches": 2 }` → `201 { "queue", "slots", "economy" }`. Each batch is `batch_size` (5) troops and one queue slot; errors `409 NEEDS_TRAINING_BUILDING`, `409 TRAINING_QUEUE_FULL`, `409 SUPPLY_EXCEEDED` |
| `GET /api/v1/training` | The central training queue: `{ "queue": [ { "id", "building_id", "building_kind", "q", "r", "kind", "troops", "cost", "starts_at", "completes_at" } ], "slots", "economy" }` |
| `DELETE /api/v1/training/{id}` | Cancel a batch (full refund; later batches move up) → the queue |
| `POST /api/v1/armies/{id}/merge` | `{ "into": "<army id>" }`: fold an idle army into another idle army of yours on the same tile → `{ "army" }`; `409 CANNOT_MERGE` otherwise |
| `POST /api/v1/armies/{id}/move` | `{ "q": 3, "r": 4 }` → `{ "army" }` with `status: "moving"` and `arrives_at` |
| `DELETE /api/v1/armies/{id}` | Disband an idle army → `{ "army_id", "economy" }` |
| `GET /api/v1/battles?limit=20` | Reports where the player attacked or defended |
| `GET /api/v1/battles/{id}` | One report: replay inputs, `mode` (`auto` legacy, `sim`, `live`), `ticks`, `commands` (the human order log), `role`, losses, `plunder`. `tile_captured` and `settlement_fell` are always false since Phase -5 |

Errors: `404 ARMY_NOT_FOUND`, `404 BATTLE_NOT_FOUND`, `409 ARMY_NOT_IDLE`, `409 ARMY_NOT_READY`, `409 ARMY_NOT_AT_SETTLEMENT`, `409 SUPPLY_EXCEEDED`, `409 TERRITORY_PROTECTED`, `409 INSUFFICIENT_RESOURCES`, `422 INVALID_TROOPS`, `422 INVALID_DESTINATION`, `422 IMPASSABLE`, `422 UNREACHABLE`, `422 SAME_TILE`, `422 VALIDATION_FAILED`.

## Real-time battles

Matchmaking is the war itself: when an army reaches hostile land (or enemy armies on contested ground) under an active war, the fight opens **immediately**, between exactly those armies, which are always within map range because wars require proximity. There is no queue.

- **Headless (default):** nobody connected → fought instantly with AI commanders; the report has `mode: "sim"`.
- **Live:** a participant connected at the moment of the clash → both armies are frozen (`status: "fighting"`), the fight runs at 20 ticks per second for at most 3 minutes, and a human can take over their side at any moment (the AI commands it until then). The report has `mode: "live"` and the ordered command log in `commands`, so the fight replays exactly.
- **Fair by construction:** the server owns the simulation; clients send only orders (`advance`, `hold`, `retreat`, `focus`, `move_to`, and each squad's ability). Orders are validated, limited to 10 per second, applied at the next server tick, and logged. Both sides receive identical full-state snapshots, and the same rules, terrain bonuses and counters apply to both. Rock-paper-scissors counters (spears beat horse, horse beat archers, archers beat spears) and abilities (shield wall, volley, charge) reward tactics.
- **Recovery:** inputs and accepted orders are stored as they happen; after a crash the API and scheduler finish open battles by replaying them.

`GET /api/v1/battles/live/ws` upgrades to a WebSocket (send the normal `Authorization` header). Connecting marks you present. Server messages: `{"type":"waiting"}`, `{"type":"battle","battle_id","side","snapshot"}`, `{"type":"snapshot","battle_id","snapshot"}`, `{"type":"finished"}`, `{"type":"error","message"}`. Client message: `{"squad":"cavalry","action":{"type":"order","order":{"type":"retreat"}}}` or `{"squad":"archer","action":{"type":"ability"}}`; orders `advance`, `hold`, `retreat`, `focus{target}`, `move_to{x,y}` (arena 4000 x 2400). The messages are the typed, transport-neutral `LiveServerMessage` / `LiveClientMessage` in `tol-protocol`; see ADR-021 for why the transport is a WebSocket and how Lightyear would plug in. A reconnecting client is sent `battle` with the current snapshot again, so recovery needs no special protocol.

## Held refunds (escrow overflow)

Money owed to a player never disappears. When a refund (alliance escrow, a cancelled offer, a pact breaker's forfeited share, construction cancelled by conquest, vassal tribute) does not fit in storage, the remainder is parked in `resource_claims` and shown as `held` in every economy response. `POST /api/v1/economy/claims/collect` moves as much as fits into the stockpile and keeps the rest. It is safe to call repeatedly or concurrently: claims are consumed under the player's resource lock, so none is paid twice. Gifts (the refuge care package) are not owed money and still clamp to storage.

## Shared vision and joint defence

Allies can share what they see. Each ally decides for themselves, and sharing only exists while the alliance does (it ends with a break, a dissolve, or expiry).

- `POST /alliances/{id}/vision` `{ "level": "map" | "full" | null }` sets what *you* share with that pact (`null` stops).
- Direct messages: a message to a player is an ordinary chat post on the `direct` channel (`POST /chat/messages` with `{ channel: { kind: direct, player_id }, body }`, read with `GET /chat/messages?channel=direct&player_id=`). A first message is a **request**: the sender may send one message until the other side answers (a reply or `POST /dm/{player}/accept` opens the conversation, `DM_AWAITING_ACCEPT` otherwise). `POST /dm/{player}/block` stops delivery both ways (`DM_BLOCKED` for them, `DM_YOU_BLOCKED` for you), `POST /dm/{player}/unblock` lifts your block, and `GET /dm` lists conversations (`{ threads: [{ player_id, name, avatar, status, started_by_me, blocked_by_me, last_body, last_at, unread }] }`). Reading a conversation marks it read. The usual chat rate limit, mutes, length and report rules apply (`tol-core::dm` holds the rules).
- `GET /vision` also returns `players`: for every owner in the answer (not you) `{ player_id, name, title, avatar, level, kingdom, relation: ally|war|none, online }`, for name tags and the town-hall card.
- `GET /live/world` (WebSocket, `Authorization: Bearer`): the world connection. Binary frames, defined in `tol-protocol::presence`: the client sends its builders (12 bytes each, only when they change, plus a keepalive every 2 s); the server answers with everybody else's builders whenever anything changed (checked every 100 ms against an in-memory version, so an idle world costs nothing) and with a one-byte *dirty* hint, at most every 250 ms, after any successful write under `/harvest`, `/buildings`, `/construction`, `/settlements`, `/armies`, `/territory` or `/economy`; the client then re-reads `/vision` and `/harvested`. Nothing is stored; a player who disconnects or goes quiet for 8 s disappears.
- `GET /vision?q=&r=&radius=` (radius 1-24; `tiles=false` leaves the tile list out; buildings still going up come with `site: [started_ms, ends_ms]`) returns only what the server decides you may see: tiles and armies inside your own sight (settlement 16, armies 3, owned tiles 1) plus your allies' sight. Each item says `via: "own"` or `"allied"`. Other players' buildings and settlements inside your own sight are listed too. A `map` share shows an ally's territory and *their own* armies, **never enemy units**; `full` also shares the enemy units the ally can currently see, plus the ally's `buildings` (kind and level) and `settlements` (name, level). Remembered scouting `intel` (yours and allies') is returned with its age. Nothing outside your permitted sight is transmitted.
- `POST /alliances/{id}/defence` `{ "enabled": true }`: you permit allied armies standing on *your* land to defend it (off by default).
- `POST /alliances/{id}/defence/request` `{ "q", "r" }` asks your ally for help at a tile you own (a message in your direct chat).

Joint defence rules: allied armies stand on allied land freely (as before) but defend only while the owner's grant and the alliance are both live *at the moment of the clash*; at most 20 supply of allied troops join one defence; allied armies are fought as separate armies, lose units as their own owners, and are recorded as `ally_defender` in the battle history; plunder is taken only from the land's owner; allied armies still cost their owner upkeep. When a pact ends, any army standing on the former partner's land is sent home.

## Vassal tribute

Vassalage (agreed by treaty) now has teeth. Whenever a member of a vassal kingdom's economy settles, `tribute_percent` of what they **produced** since the last settle (net growth of the stock, so never more than was produced and never from existing wealth) is debited and recorded in `tribute_ledger`. The overlord's ruler is credited in their own next settle (through the held-refund path, so a full store never destroys it). Vassal and overlord see the same records (`GET /vassalage/tribute?before=&limit=`), with statuses `pending`, `delivered` and `missed`.

- The overlord ruler can **lower** the rate or **suspend/resume** collection (`POST /kingdoms/me/vassals/{id}/tribute` `{ "percent"?, "suspended"? }`); a suspended period is recorded as `missed` and nothing is debited. Raising the rate needs a new vassalage treaty the vassal accepts (cap 30%).
- `POST /kingdoms/me/vassals/{id}/release` frees the vassal; the vassal can also break free (`POST /kingdoms/me/vassalage/break`). Tribute stops from the next settle; already-earned pending tribute is still delivered.

## Kingdom laws and policies

A small typed registry (`tol-core::policy`) of governance settings, stored per kingdom with full history.

| Key | Values | Effect |
| --- | --- | --- |
| `military.war_declaration` | `ruler`, `ruler_and_governors` | who may declare war for the kingdom |
| `political.invitations` | `ruler`, `ruler_and_governors` | who may invite members |
| `territorial.expansion` | `anyone`, `governors` | whether plain members may claim frontier land |
| `territorial.outposts_per_member` | 0-5 | caps outposts per member (also capped by the server limit) |

Only the ruler changes policies. A change is logged immediately and becomes active after a delay (1 hour by default), is evaluated live for every member (so existing members get the new permissions), and never touches treaties, offers or sieges already in flight. `GET /kingdoms/me/policies`, `POST /kingdoms/me/policies` `{ "key", "value" }`, `GET /kingdoms/me/policies/log`. New policies are one entry in the registry; storage, history and delay are generic.

## Outposts

`outpost` is a building kind (`POST /buildings` with `"kind": "outpost"`) with real limits: **frontier land only** (never a homeland), on a tile **with a natural resource**, at least 2 hexes from your capital, at most 3 per player (and per the kingdom policy above), and **gold upkeep** every hour. It extracts the tile's resource in proportion to its richness, adds fortification (+25% per level) and a garrison (2 free defenders per level) on its tile, and follows the normal ownership rules: the province controller and the building's owner stay separate, a captured outpost is kept (damaged, with its builder and culture recorded), and an outpost must be demolished before its tile can be abandoned. Errors: `OUTPOST_NEEDS_FRONTIER`, `OUTPOST_NO_RESOURCE`, `OUTPOST_TOO_CLOSE`, `OUTPOST_LIMIT`.

## Combat history

`battle_participants` keeps one row per participant per battle, recording the kingdom and war *as they were*, so history survives leaving a kingdom or a kingdom collapsing.

| Endpoint | Purpose |
| --- | --- |
| `GET /leaderboards/combat/history?scope=player\|kingdom&period=day\|week\|month\|season\|all&limit=&offset=` | Paginated rankings with wins, losses, score, units deployed and lost. A season is 90 days from world creation |
| `GET /combat/history?before=&limit=` | Your own battles, newest first (keyset pagination) |
| `GET /combat/stats` | Lifetime totals, including homeland and siege battles |
| `GET /kingdoms/{id}/combat?before=&limit=` | `{summary, detailed, entries}`. The summary (totals) is public; `entries` (opponents, wars, troops, plunder) only for the kingdom's members and players allied with any member (`detailed: true`). Works after the kingdom collapsed |
| `GET /wars/{id}/report` | Per-participant totals for one war |

Scoring caps wins against the same opponent at 3 per day. The 7-day `GET /leaderboards/combat` board is unchanged.

## Live-state mirror (optional)

`POST /api/v1/mirror/link` (signed-in player) returns `{url, database, player_id, expires_unix, mac}` so a client can connect to the SpacetimeDB mirror and call its `link_identity` reducer; `404` unless `SPACETIMEDB_ENABLED=true`. The mirror is read-only for clients; every game intent still uses this REST API and the battle WebSocket. See `docs/SPACETIMEDB.md`.

## Chat

| Endpoint | Purpose |
| --- | --- |
| `POST /api/v1/chat/messages` | `{ "channel": {"type":"global"} \| {"type":"kingdom"} \| {"type":"direct","player_id"}, "body" }` |
| `GET /api/v1/chat/messages?channel=global\|kingdom\|direct&player_id=&after=&limit=` | Oldest first; only participants can read a channel. Each message carries `sender_name` (display name) |
| `POST /api/v1/chat/messages/{id}/report` | `{ "reason"? }` |

Messages are 1-280 plain characters, at most 5 per 10 seconds per player. Several distinct reporters within an hour auto-mute the sender for an hour; `WorldService::mute_player` is the moderation hook for tools. Errors: `CHAT_BODY_INVALID`, `CHAT_RATE_LIMITED`, `CHAT_MUTED`, `CHAT_FORBIDDEN`, `MESSAGE_NOT_FOUND`, `ALREADY_REPORTED`.

## Alliances (kingdom diplomacy)

An alliance is between two *sides*: a kingdom (led by its ruler) or a lone player. It is agreed through chat and backed by an **equal tribute** both leaders lock in escrow.

1. `POST /alliances/proposals` `{ "target_player_id", "tribute": {food,wood,stone,gold}, "term_hours" }` locks the proposer's pledge at once and posts an `alliance_proposal` message in their direct chat. Terms are 24-720 hours; tribute is at most 500 per resource and must be positive.
2. `POST /alliances/proposals/{id}/accept` (the other leader) locks the same pledge and seals the pact (`alliance_response` in chat). `POST /alliances/proposals/{id}/answer` declines (target) or cancels (proposer); an unanswered offer expires after 24 hours. All of these return the escrow in full.
3. Effects: allies cannot declare war on each other, their armies are welcome on allied land (no battle), and the pact is chronicled.
4. Ending: it expires at its term and both pledges are refunded; `POST /alliances/{id}/dissolve` ends it by mutual agreement (both must call) with full refunds; `POST /alliances/{id}/break` ends it at a price.

**Anti-exploit rules.** The tribute is capped and refunded in full on every clean ending, so escrow can neither move wealth nor protect it for long. A pact-breaker's pledge is **half destroyed** and half goes to the wronged side, so shuttling resources between alt accounts always loses value. A breaker becomes an *oathbreaker* (no new pacts for 7 days) and cannot declare war on the betrayed side for 24 hours. At most 2 alliances per side, none while at war or under truce with each other, none between members of one kingdom, and every rule is re-checked when an offer is accepted. Errors: `TRIBUTE_INVALID`, `TERM_INVALID`, `OATHBREAKER`, `TOO_MANY_ALLIANCES`, `WAR_BETWEEN`, `ALREADY_ALLIED`, `PROPOSAL_NOT_PENDING`, `NOT_PROPOSAL_TARGET`, `TARGET_NOT_LEADER`, `ALLIED`, `BACKSTAB_COOLDOWN`. `GET /api/v1/alliances` lists pacts and proposals.

## Leaderboards

`GET /api/v1/leaderboards/{territory|economy|combat}?limit=` returns the top entries and the caller's own rank. Territory counts owned tiles; economy is settlement level and building levels; combat counts victories (attack or defence) in the last 7 days, **at most 3 scoring wins per opponent per day**, so farming a friend or an alt earns nothing extra.

## Territory: homelands, provinces, sieges, kingdoms

World ownership has three separate layers.

1. **Homeland** (permanent). A player's capital plus the six starting tiles. `tile_class = 'homeland'`. A homeland can be *occupied* for a limited time but **never transferred**; this is enforced by the service and by a database trigger that refuses any owner change.
2. **Frontier** (contestable). Everything else a player claims. The world is partitioned into **provinces**: hexagonal clusters of 37 tiles (radius 3) whose centres sit on a lattice, so the province of any tile is computed, not stored. Tiles keep their own owner, buildings and history; the province is the unit that is besieged and captured.
3. **Kingdoms** (political). A kingdom controls provinces and tiles through `kingdom_id` markers. Joining, leaving, collapsing or being ceded to another kingdom changes only those markers: **homeland, tiles, buildings and culture never change**.

Province status: `unclaimed → explored → claimed → settled → contested → under_siege → occupied → captured → liberated / abandoned`, validated by a transition table (illegal jumps are ignored and logged).

**Conquest lifecycle** (server-authoritative; clients only send intents):

1. *Scouting*: an army arriving in or near a province records intel; `POST /provinces/{q}/{r}/scout` does it manually (needs an own army within 5 hexes). Intel stays valid 24 hours.
2. *Conflict*: a valid **war** (below) lets armies fight on enemy land. A won battle alone only plunders.
3. *Siege*: `POST /sieges` needs a war, fresh intel, an idle own army in the province, and unprotected targets. Each later *winning* battle in that province adds pressure (it resets after 24 hours without a new win). A war-exhausted defender needs up to +2 extra pressure; it is a modifier, never immunity.
4. *Occupation*: at 3 pressure the province becomes `occupied` for 24 hours (12 hours for a homeland). The occupier's army must stay. Beating the occupier in battle **liberates** the land.
5. *Capture* (frontier only): when the occupation ends with the occupier still present, **one transaction** moves the defender's eligible frontier tiles to the captor: ledger rows closed and a `conquest` row appended, buildings **kept but damaged** (50% output until repaired) with the original builder, culture and `captured_from` preserved, pending construction cancelled and fully refunded to the old owner, defending armies withdrawn to their homeland, chronicle and outbox written. A homeland occupation instead ends in `relieved`: nothing changes hands.
6. *Administration*: a kingdom's ruler can name a governor for a province it controls.
7. *Recovery*: the loser gets the refuge package, a 72-hour **restitution window** (50% cheaper claims in the lost province), and war exhaustion that raises the price of further conquest.

Homeland rules: while occupied, production is 50% lower and claims inside are suspended; buildings stay. After an occupation a **12-hour shield** blocks any new homeland occupation, and the same attacker must wait **48 hours** for that homeland. Beginner protection still applies.

Wars: a war lasts 24 hours (a battle in the last 6 hours extends it once to 48), then both sides share a 24-hour truce. A side is a kingdom (declared by its ruler) or a lone player. Limits: 2 concurrent wars per player, a 40-hex range, a 4× power-ratio guard against bullying, accounts at least 24 hours old, and no wars between a vassal and its overlord or inside a kingdom.

| Endpoint | Purpose |
| --- | --- |
| `GET /api/v1/homeland` | Homeland tiles, shield, current occupation |
| `GET /api/v1/provinces?q=&r=&radius=` | Materialized provinces near a tile (map streaming) |
| `GET /api/v1/provinces/{q}/{r}` | One province by centre tile: status, controller, kingdom, governor, restitution, owners, active siege |
| `POST /api/v1/provinces/{q}/{r}/scout` | Record intel (`204`) |
| `POST /api/v1/territory/abandon` | `{ "q", "r" }` give up a frontier tile with no buildings or construction |
| `POST /api/v1/sieges` | `{ "q", "r", "kind": "province"\|"homeland", "target_player_id"? }` → `201` siege |
| `GET /api/v1/sieges` | Sieges involving the player |
| `GET /api/v1/chronicle?player_id=&q=&r=&before=&limit=` | The world's history, newest first, with narrated entries |
| `POST /api/v1/wars` / `GET /api/v1/wars` | Declare war on a player (`{ "target_player_id" }`) / list |
| `POST /api/v1/kingdoms` | `{ "name" }` found a kingdom |
| `GET /api/v1/kingdoms/me`, `GET /api/v1/kingdoms/{id}` | Kingdom, members, overlord, vassals |
| `POST /api/v1/kingdoms/me/invite` | Ruler invites `{ "player_id" }` |
| `POST /api/v1/kingdoms/invites/{kingdom_id}/accept` | Accept an invitation |
| `POST /api/v1/kingdoms/me/leave`, `/independence` | Leave (a ruler hands over the crown) |
| `POST /api/v1/kingdoms/me/governors` | Ruler appoints `{ "player_id", "province"? }` |
| `POST /api/v1/kingdoms/me/vassalage/break` | A vassal throws off its overlord |
| `POST /api/v1/treaties`, `GET /api/v1/treaties` | Propose `{ "war_id", "terms" }` / list. Terms: `{"kind":"white_peace"}`, `{"kind":"cession","from":"proposer","provinces":[[q,r]]}`, `{"kind":"vassalage","vassal":"target","tribute_percent":10}` |
| `POST /api/v1/treaties/{id}/accept`, `/decline` | Answered by the other side's ruler; everything is re-validated at acceptance |

Treaty safety: both rulers must consent, only during an active war; cession moves *political* control only, never a province holding a homeland, at most a third of the ceder's provinces and not twice within 24 hours; tribute is capped at 30%; offers expire after 24 hours; a collapsed kingdom voids its treaties. A kingdom collapses after 24 hours below two members.

Errors (stable codes): `HOMELAND_FIXED`, `HOMELAND_TILE`, `HOMELAND_SHIELDED`, `HOMELAND_COOLDOWN`, `NO_WAR`, `NO_INTEL`, `NO_ARMY_PRESENT`, `ALREADY_UNDER_SIEGE`, `NOTHING_TO_SIEGE`, `AMBIGUOUS_TARGET`, `SAME_KINGDOM`, `TERRITORY_PROTECTED`, `UNDER_OCCUPATION`, `TILE_IN_USE`, `INVALID_PROVINCE`, `NAME_TAKEN`, `NAME_INVALID`, `ALREADY_IN_KINGDOM`, `NOT_IN_KINGDOM`, `NOT_RULER`, `ACCOUNT_TOO_NEW`, `KINGDOM_FULL`, `NO_INVITE`, `TRUCE_ACTIVE`, `TOO_MANY_WARS`, `TOO_FAR`, `UNFAIR_WAR`, `VASSALAGE`, `WAR_NOT_ACTIVE`, `TREATY_NOT_PENDING`, `NOT_TREATY_TARGET`, `INVALID_TREATY`, `CESSION_COOLDOWN`.

## Terrain codes

The wire format uses snake_case names: `plains`, `forest`, `mountains`, `hills`, `desert`, `river`, `lake`, `swamp`, `fertile_land`, `coastal_land`.

Resource codes: `food`, `wood`, `stone`, `gold`.

## Example session

```sh
curl -s -X POST http://localhost:8080/api/v1/auth/register \
  -H 'content-type: application/json' \
  -d '{"username":"founder_01","password":"correct horse battery staple","civilization":"Highland Vale"}'

TOKEN="<token>"
curl -s http://localhost:8080/api/v1/player/profile \
  -H "authorization: Bearer $TOKEN"
curl -s "http://localhost:8080/api/v1/world/chunks?cx=0&cy=0&radius=1" \
  -H "authorization: Bearer $TOKEN"

curl -s -X POST http://localhost:8080/api/v1/settlements \
  -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' \
  -d '{"name":"Dawn Watch"}'

curl -s http://localhost:8080/api/v1/territory \
  -H "authorization: Bearer $TOKEN"

curl -s -X POST http://localhost:8080/api/v1/territory/claims \
  -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' \
  -d '{"q":5,"r":2}'
```

## Harvesting and worn ground

Props (trees, bushes, rocks, ore, crops) come from the world seed (`tol-core::props`), so the server stores only what has
been taken.

- `POST /harvest` `{ q, r, prop }` — gather the `prop`-th prop of a tile you own, or of free (unowned) land within 6 tiles of your capital. Returns `{ gained, economy }` like
  `/economy/collect`. A tree gives 15 wood (back in 4 h), a bush or crop food, a rock stone, an ore rock gold (back in
  24 h). Errors: `403 TILE_NOT_OWNED`, `422 NOT_HARVESTABLE`, `409 PROP_DEPLETED`, `409 STORAGE_FULL`, `422 INVALID_LOCATION`.
- `GET /harvested?q=&r=&radius=` — props near a tile that have not grown back, with `respawn_at`.
- `GET /traffic?q=&r=&radius=` — desire paths: tiles marching armies keep crossing, with their current wear (decays with
  a 3-day half-life; shown from wear 2, fully from 16). Every ordered march adds one crossing to each tile it walks.

## Names, profile, achievements, Google sign-in (migration 0020)

All need the bearer token except `/auth/config` and `/auth/google/login`.

- `GET /names/check?name=` → `{ valid, available, reason?, suggestions[] }`. Rules (`tol_core::names`): 3-16 characters,
  letters, digits, `_` and single spaces, starting with a letter, no run of more than 3 equal characters, not reserved
  (`guest…`, `admin`, …) or blocked. A name is unique by its *skeleton* (lower case, `0→o 1/i→l 3→e 4→a 5→s 7→t`,
  separators removed, `rn→m`, `vv→w`, repeats collapsed), so `Neel`, `NEEL`, `Ne_el` and `NeeI` are one name.
- `POST /player/name` `{ name }` → `200`, `422 INVALID_NAME`, `409 NAME_TAKEN` (the UNIQUE index on `players.name_key`
  decides a race), `409 NAME_COOLDOWN` (the first choice is free, then once every 7 days). Sets `display_name`, which
  chat, the feed and the leaderboards already show.
- `GET /profile`, `PUT /profile` `{ avatar?, bio?, title? }` (avatar 0-11, bio at most 80 characters, a title must be
  earned; `""` takes it off) → `{ player_id, display_name, name_set, title, avatar, bio, tutorial_step, joined, stats,
  titles[], google_linked, claimable }`.
- `POST /profile/tutorial` `{ step }` (0-100, only moves forward; 100 = finished) → the profile.
- `GET /players/{id}/profile` → the public view: name, title, avatar, bio, joined, stats and up to three featured
  achievements.
- `GET /achievements` → every achievement and milestone with `progress`, `tiers[{ threshold, reward, title, claimed }]`.
  Progress is derived (harvests, completed buildings, tiles owned, troops trained, battles won, town hall level, name,
  walkthrough). `POST /achievements/{id}/claim` pays every reached, unclaimed tier once (through `refund`, so overflow
  waits in your claims) → `{ reward, tier, title }`; `409 NOTHING_TO_CLAIM` when there is nothing.
- `DELETE /player` → `204`: the login stops working, the name is freed and the profile wiped; land and history stay
  under "Former player". (Tokens already issued live until they expire.)
- `GET /auth/config` → `{ google, google_client_id }` (the web client id the device asks Google for a server auth code with; `dev` on a dev server). `POST /profile/google` `{ code }` links the signed-in account to a Google Play
  Games account (`409` if that Google account belongs to another player); `POST /auth/google/login` `{ code }` → `{ auth: AuthResponse, username, password }` for the linked player
  (`404` if none): the account gets a *new password* on every Google sign-in, returned only to that device, so a device
  without a password can renew its session; any older device is signed out when its token expires. `GOOGLE_AUTH_MODE` is `off` (default), `dev` (a code
  `dev:<subject>` is accepted as that subject) or `live` (`GOOGLE_CLIENT_ID` and `GOOGLE_CLIENT_SECRET`: the Play Games
  server auth code is exchanged at Google; needs a configured Play Console project and is not covered by tests).
