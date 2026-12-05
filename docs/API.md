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

Claiming costs gold based on distance from the settlement: adjacent expansion (distance 2) costs 75, the next ring (distance 3) costs 100. Tiles must be in bounds, land, unowned, unprotected, adjacent to the player's territory, and within the maximum supply distance of 3.

### `GET /api/v1/player/resources`

Creates any missing resource rows from the configured starting inventory, then returns the authenticated player's stock.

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
