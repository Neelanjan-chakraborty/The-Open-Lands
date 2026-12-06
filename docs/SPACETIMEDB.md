# SpacetimeDB mirror

**Status: adapter implemented, off by default, not yet run against a real SpacetimeDB server.** PostgreSQL remains the only source of truth (ADR-001). The mirror is a read-optimised, eventually consistent copy for live multiplayer state; it never decides anything.

## Data flow

```
WorldService (rules) -> PostgreSQL (state + outbox, one transaction)
                             |
                tol-scheduler dispatch_outbox (at-least-once, backoff)
                             |
                SpacetimeSink -> POST /v1/database/<db>/call/apply_outbox_event
                             |
                SpacetimeDB module (idempotent by key) -> subscribed clients
```

The existing WebSocket for live battles is unchanged. A client may later subscribe to SpacetimeDB for world state (ownership, armies, chronicle) while battles stay on the authoritative WebSocket.

## Enabling

Set on the scheduler: `SPACETIMEDB_ENABLED=true`, `SPACETIMEDB_URL`, `SPACETIMEDB_DATABASE`, optional `SPACETIMEDB_TOKEN`. Anything missing keeps the log sink. A failed call is retried by the outbox with backoff, so a down server loses nothing.

## Module contract (to be written when the server is stood up)

- One reducer: `apply_outbox_event(topic: String, idempotency_key: String, payload_json: String)`.
- It must be idempotent: keep a table of seen `idempotency_key`s and ignore repeats (delivery is at-least-once).
- Topics and payloads are those written by `chronicle.rs` for territory events. Tables to project: `tile_owner(q, r, owner, kingdom)`, `province_state`, `chronicle`.
- Reducers that clients can call must not mutate game state; all intents still go through the REST API.

## Not done

Running a SpacetimeDB instance, publishing the module, a reconciliation job comparing mirror and Postgres, and client subscriptions. The sink mapping and flag handling are unit-tested with a mock transport only.
