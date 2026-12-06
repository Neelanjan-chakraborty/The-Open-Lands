-- Phase -5: permanent homelands, provinces, the chronicle, and the outbox.
--
-- Source of truth: PostgreSQL. Ownership lives on world_tiles (personal) and
-- province_state / kingdoms (political); history is append-only.

ALTER TABLE world_tiles
    ADD COLUMN tile_class TEXT NOT NULL DEFAULT 'frontier'
        CHECK (tile_class IN ('frontier', 'homeland'));

-- Backfill: every settlement's tile and the ring around it that the owner holds.
UPDATE world_tiles t
SET tile_class = 'homeland'
FROM settlements s
JOIN world_tiles c ON c.id = s.tile_id
WHERE t.world_id = s.world_id
  AND t.owner_player_id = s.player_id
  AND ABS(t.q - c.q) <= 1
  AND ABS(t.r - c.r) <= 1
  AND ABS((t.q - c.q) + (t.r - c.r)) <= 1;

CREATE INDEX world_tiles_class_idx ON world_tiles (owner_player_id) WHERE tile_class = 'homeland';

-- Defence in depth: a homeland tile can never change owner or stop being homeland.
CREATE FUNCTION protect_homeland() RETURNS trigger AS $$
BEGIN
    IF OLD.tile_class = 'homeland' THEN
        IF NEW.owner_player_id IS DISTINCT FROM OLD.owner_player_id THEN
            RAISE EXCEPTION 'homeland tiles cannot change owner' USING ERRCODE = '23514';
        END IF;
        IF NEW.tile_class <> 'homeland' THEN
            RAISE EXCEPTION 'homeland tiles cannot be reclassified' USING ERRCODE = '23514';
        END IF;
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER world_tiles_protect_homeland
    BEFORE UPDATE OF owner_player_id, tile_class ON world_tiles
    FOR EACH ROW EXECUTE FUNCTION protect_homeland();

-- After a homeland occupation ends, nobody can occupy it again for a while.
ALTER TABLE players ADD COLUMN homeland_shield_until TIMESTAMPTZ;

CREATE TABLE provinces (
    id         BIGSERIAL PRIMARY KEY,
    world_id   UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    center_q   INTEGER NOT NULL,
    center_r   INTEGER NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT provinces_center_unique UNIQUE (world_id, center_q, center_r)
);

CREATE TABLE province_state (
    province_id                   BIGINT PRIMARY KEY REFERENCES provinces(id) ON DELETE CASCADE,
    status                        TEXT NOT NULL DEFAULT 'unclaimed' CHECK (status IN (
        'unclaimed', 'explored', 'claimed', 'settled', 'contested', 'under_siege',
        'occupied', 'captured', 'abandoned', 'liberated')),
    controller_player_id          UUID REFERENCES players(id) ON DELETE SET NULL,
    kingdom_id                    UUID,
    governor_player_id            UUID REFERENCES players(id) ON DELETE SET NULL,
    previous_controller_player_id UUID REFERENCES players(id) ON DELETE SET NULL,
    strategic_value               INTEGER NOT NULL DEFAULT 1 CHECK (strategic_value >= 0),
    restitution_player_id         UUID REFERENCES players(id) ON DELETE SET NULL,
    restitution_until             TIMESTAMPTZ,
    updated_at                    TIMESTAMPTZ NOT NULL DEFAULT now(),
    version                       BIGINT NOT NULL DEFAULT 0
);

CREATE TABLE province_intel (
    player_id   UUID NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    province_id BIGINT NOT NULL REFERENCES provinces(id) ON DELETE CASCADE,
    scouted_at  TIMESTAMPTZ NOT NULL,
    snapshot    JSONB NOT NULL DEFAULT '{}'::jsonb,
    PRIMARY KEY (player_id, province_id)
);

-- Append-only world history. `event_id` is the idempotency key: replaying a
-- transition can never record it twice.
CREATE TABLE chronicle (
    id               BIGSERIAL PRIMARY KEY,
    event_id         UUID NOT NULL UNIQUE,
    world_id         UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    kind             TEXT NOT NULL,
    province_id      BIGINT REFERENCES provinces(id) ON DELETE SET NULL,
    q                INTEGER,
    r                INTEGER,
    actor_player_id  UUID REFERENCES players(id) ON DELETE SET NULL,
    actor_kingdom_id UUID,
    from_player_id   UUID REFERENCES players(id) ON DELETE SET NULL,
    from_kingdom_id  UUID,
    to_player_id     UUID REFERENCES players(id) ON DELETE SET NULL,
    to_kingdom_id    UUID,
    payload          JSONB NOT NULL DEFAULT '{}'::jsonb,
    narrative        TEXT NOT NULL,
    occurred_at      TIMESTAMPTZ NOT NULL,
    recorded_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX chronicle_world_idx ON chronicle (world_id, id DESC);
CREATE INDEX chronicle_province_idx ON chronicle (province_id, id DESC);
CREATE INDEX chronicle_actor_idx ON chronicle (actor_player_id, id DESC);

CREATE FUNCTION chronicle_is_append_only() RETURNS trigger AS $$
BEGIN
    -- Foreign-key actions (world deletion, SET NULL) run as nested triggers; direct edits do not.
    IF pg_trigger_depth() > 1 THEN
        RETURN COALESCE(NEW, OLD);
    END IF;
    RAISE EXCEPTION 'the chronicle is append-only' USING ERRCODE = '23514';
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER chronicle_no_update
    BEFORE UPDATE OR DELETE ON chronicle
    FOR EACH ROW EXECUTE FUNCTION chronicle_is_append_only();

-- Seed history from the existing ownership ledger.
INSERT INTO chronicle (event_id, world_id, kind, q, r, to_player_id, payload, narrative, occurred_at)
SELECT
    ('00000000-0000-8000-8000-' || lpad(to_hex(o.id), 12, '0'))::uuid,
    o.world_id,
    CASE o.claim_reason WHEN 'settlement' THEN 'homeland_founded'
                        WHEN 'conquest' THEN 'territory_captured'
                        ELSE 'territory_claimed' END,
    t.q, t.r, o.player_id,
    jsonb_build_object('ledger_id', o.id, 'reason', o.claim_reason),
    CASE o.claim_reason
        WHEN 'settlement' THEN 'A homeland was founded at (' || t.q || ', ' || t.r || ').'
        WHEN 'conquest' THEN 'The tile at (' || t.q || ', ' || t.r || ') was taken by force.'
        ELSE 'The tile at (' || t.q || ', ' || t.r || ') was claimed.'
    END,
    o.acquired_at
FROM territory_ownership o
JOIN world_tiles t ON t.id = o.tile_id
WHERE o.player_id IS NOT NULL;

-- Transactional outbox: written in the same transaction as every ownership
-- change and delivered at-least-once to mirrors (e.g. a future SpacetimeDB).
CREATE TABLE outbox (
    id              BIGSERIAL PRIMARY KEY,
    world_id        UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    topic           TEXT NOT NULL,
    idempotency_key TEXT NOT NULL UNIQUE,
    payload         JSONB NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    attempts        INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    delivered_at    TIMESTAMPTZ
);

CREATE INDEX outbox_pending_idx ON outbox (next_attempt_at) WHERE delivered_at IS NULL;
