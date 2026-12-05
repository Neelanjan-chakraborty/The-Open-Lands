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
| 422 | `VALIDATION_FAILED` | One or more request fields are invalid |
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

Creates a user and their first player in the default world, then returns an access token.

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
```
