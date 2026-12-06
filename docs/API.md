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

Creates a user and their first player in the default world, creates the starting resource inventory, then returns an access token.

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
  "expires_at": "2026-12-12T12:00:00Z",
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

A player may found one settlement. Founding grants every claimable tile within one hex of the settlement, protects the grant for the configured beginner window (72 hours by default), and records every tile in the ownership ledger. Gold is not spent when founding.

Claiming costs gold based on distance from the settlement: adjacent expansion (distance 2) costs 75, the next ring (distance 3) costs 100. Tiles must be in bounds, land, unowned, unprotected, adjacent to the player's territory, and within the maximum supply distance (3, plus the settlement level's supply bonus).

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
- Workers: each building consumes workers from the population cap (settlement base + houses). Pending items reserve their workers.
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
  "population": { "capacity": 6, "used": 2, "free": 4 },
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
| `POST /api/v1/settlements/me/upgrade` | Queue a settlement upgrade → `201 { "item", "economy" }` |
| `POST /api/v1/settlements/me/relocate` | Refuge cart: `{ "q": 3, "r": 4 }` moves the capital to another owned, empty tile, once per refuge → `economy`. `409 RELOCATION_UNAVAILABLE` otherwise |
| `GET /api/v1/construction` | Pending queue |
| `DELETE /api/v1/construction/{id}` | Cancel → `{ "item_id", "refunded", "economy" }` |

Errors: `404 SETTLEMENT_NOT_FOUND`, `404 BUILDING_NOT_FOUND`, `404 QUEUE_ITEM_NOT_FOUND`, `403 TILE_NOT_OWNED`, `409 TILE_OCCUPIED`, `409 ALREADY_QUEUED`, `409 INSUFFICIENT_RESOURCES`, `409 INSUFFICIENT_POPULATION`, `409 QUEUE_FULL`, `409 MAX_LEVEL`, `409 UPGRADE_REQUIREMENT_UNMET`, `409 QUEUE_ITEM_NOT_CANCELLABLE`, `422 WATER_TILE`, `422 INVALID_LOCATION`, `422 VALIDATION_FAILED` (unknown building kind, bad id).

## Armies and combat

Clients send only intents. The server decides arrival times, battle outcomes, losses, plunder, and ownership. Arrivals resolve **lazily and in order**: any army, battle, or economy request (and every scheduler tick) first resolves all armies whose `arrives_at` has passed, oldest first, under a per-tile advisory lock; fights involving the same player also queue on that player's resources. A battle is a pure function of inputs stored with its report, so any report can be replayed with `tol_core::combat::resolve`.

Rules:

- Refuge: when a capital falls, the survivors load the cart and keep everything they still own (resources, other tiles, buildings, queued construction, armies). Automatically they: (1) pitch a camp on the owned tile farthest from the danger, preferring empty ground, at one settlement level lower (never below 1); (2) get all their remaining tiles protected for 48 hours; (3) receive a care package (150 food, 150 wood, 100 stone, 100 gold, limited by storage); (4) gain a free "Refugee Guard" of 6 spearmen if army supply allows; and (5) for 7 days enjoy +50% production, 50% cheaper and faster construction, and 50% cheaper land claims. Once during the refuge they can move the capital with `POST /api/v1/settlements/me/relocate`. A player left with no land at all keeps their wealth and armies and can found a new capital, with the same bonuses. A second fall inside an active refuge relocates the camp but does not renew the bonuses. `GET /economy` shows `refuge_until` and `refuge_relocations`. (Allies sheltering refugees arrives with alliances in Phase 5.)
- Hunger: the food bill is paid from the stockpile. While the food store is empty and the net rate is negative, 10% of every army (at least one soldier per unit type) deserts each hour, until the bill is covered. Deserters are logged as `army.deserted` events.
- Units: `spearman` (6 atk / 10 def), `archer` (10 / 5), `cavalry` (14 / 8, twice the speed, 2 supply). Each costs resources and eats food every hour; the food rate shown in the economy is net of army upkeep and may be negative.
- Supply cap: `12 + 8 × settlement level`, counted across all of a player's armies.
- Recruits appear at the settlement. Reinforcement only works for an idle army standing on the settlement tile. Both set a short `ready_at` cooldown.
- Movement: one order per idle, ready army, to a land tile within 12 hexes. Cost uses A\* over deterministic terrain (mountains and swamps are slow, water is impassable); speed is the slowest unit in the army; `arrives_at = now + route time`.
- Arrival: an unowned or own tile just stations the army. A tile under beginner protection repels it back to idle. Otherwise a battle is fought against the defender's idle armies on that tile, plus free militia and fortification if it is a settlement.
- Outcome: defender strength gets terrain and fortification bonuses; both sides get seeded ±10% variance (seed = world seed, army, tile, arrival time). The loser is wiped out; the winner loses a share that grows with how close the fight was. A winning attacker plunders 20% of the defender's stockpile (bounded by their free storage; resources are conserved), and captures non-settlement tiles. Capturing destroys the buildings and pending construction on that tile and, in one transaction, releases the old ledger row, appends a `conquest` row, and updates `world_tiles`. A settlement tile is different: each winning attack adds a *breach* (they fade after 24 hours without a new one), and when the third breach lands the capital **falls**. The attacker takes the tile, but the defender is not eliminated; see *Refuge* below. Battle reports carry `settlement_fell` and `siege_breaches`.
- Winning armies get a battle cooldown before their next order.

| Endpoint | Purpose |
| --- | --- |
| `GET /api/v1/armies` | The player's armies |
| `POST /api/v1/armies` | Recruit: `{ "name": "Vanguard", "troops": { "spearmen": 4, "archers": 0, "cavalry": 0 } }` → `201 { "army", "economy" }` |
| `POST /api/v1/armies/{id}/reinforce` | `{ "troops": {...} }` → `{ "army", "economy" }` |
| `POST /api/v1/armies/{id}/move` | `{ "q": 3, "r": 4 }` → `{ "army" }` with `status: "moving"` and `arrives_at` |
| `DELETE /api/v1/armies/{id}` | Disband an idle army → `{ "army_id", "economy" }` |
| `GET /api/v1/battles?limit=20` | Reports where the player attacked or defended |
| `GET /api/v1/battles/{id}` | One report (all replay inputs, `role`, losses, `plunder`, `tile_captured`) |

Errors: `404 ARMY_NOT_FOUND`, `404 BATTLE_NOT_FOUND`, `409 ARMY_NOT_IDLE`, `409 ARMY_NOT_READY`, `409 ARMY_NOT_AT_SETTLEMENT`, `409 SUPPLY_EXCEEDED`, `409 TERRITORY_PROTECTED`, `409 INSUFFICIENT_RESOURCES`, `422 INVALID_TROOPS`, `422 INVALID_DESTINATION`, `422 IMPASSABLE`, `422 UNREACHABLE`, `422 SAME_TILE`, `422 VALIDATION_FAILED`.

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
