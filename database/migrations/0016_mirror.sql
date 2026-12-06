-- SpacetimeDB mirror support. PostgreSQL stays authoritative: every change to
-- live multiplayer state is written to the existing outbox in the same
-- transaction, and the scheduler delivers it. Reconciliation state is kept here.

-- One canonical row shape per mirrored entity. The triggers below and the
-- reconciler both read these views, so what is sent and what is compared are
-- always the same thing.
CREATE VIEW mirror_player AS
    SELECT world_id, id::text AS id,
           jsonb_build_object('display_name', display_name, 'civilization', civilization) AS data
    FROM players;

CREATE VIEW mirror_settlement AS
    SELECT s.world_id, s.player_id::text AS id,
           jsonb_build_object('name', s.name, 'level', s.level, 'q', t.q, 'r', t.r) AS data
    FROM settlements s JOIN world_tiles t ON t.id = s.tile_id;

CREATE VIEW mirror_tile AS
    SELECT world_id, q || ',' || r AS id,
           jsonb_build_object('q', q, 'r', r, 'owner', owner_player_id, 'kingdom', kingdom_id,
                              'tile_class', tile_class) AS data
    FROM world_tiles WHERE owner_player_id IS NOT NULL;

CREATE VIEW mirror_province AS
    SELECT p.world_id, p.id::text AS id,
           jsonb_build_object('center_q', p.center_q, 'center_r', p.center_r, 'status', s.status,
                              'controller', s.controller_player_id, 'kingdom', s.kingdom_id,
                              'governor', s.governor_player_id) AS data
    FROM provinces p JOIN province_state s ON s.province_id = p.id;

CREATE VIEW mirror_kingdom AS
    SELECT world_id, id::text AS id,
           jsonb_build_object('name', name, 'ruler', ruler_player_id, 'status', status) AS data
    FROM kingdoms;

CREATE VIEW mirror_member AS
    SELECT k.world_id, m.player_id::text AS id,
           jsonb_build_object('kingdom_id', m.kingdom_id, 'role', m.role) AS data
    FROM kingdom_members m JOIN kingdoms k ON k.id = m.kingdom_id;

CREATE VIEW mirror_alliance AS
    SELECT world_id, id::text AS id,
           jsonb_build_object('a_player', a_player_id, 'b_player', b_player_id, 'status', status,
                              'ends_at_us', floor(extract(epoch FROM ends_at) * 1000000)::bigint) AS data
    FROM alliances;

CREATE VIEW mirror_building AS
    SELECT b.world_id, b.id::text AS id,
           jsonb_build_object('owner', b.player_id, 'q', t.q, 'r', t.r, 'kind', b.kind,
                              'level', b.level) AS data
    FROM buildings b JOIN world_tiles t ON t.id = b.tile_id;

CREATE VIEW mirror_army AS
    SELECT world_id, id::text AS id,
           jsonb_build_object('owner', player_id, 'q', q, 'r', r, 'status', status,
                              'dest_q', dest_q, 'dest_r', dest_r, 'spearmen', spearmen,
                              'archers', archers, 'cavalry', cavalry) AS data
    FROM armies;

CREATE VIEW mirror_resource AS
    SELECT world_id, player_id || ':' || resource AS id,
           jsonb_build_object('owner', player_id, 'resource', resource, 'amount', amount,
                              'capacity', capacity, 'per_hour', production_per_hour) AS data
    FROM player_resources;

-- What each ally lets the *other* party see (only while the pact is active).
CREATE VIEW mirror_grant AS
    SELECT a.world_id,
           CASE WHEN v.sharer_player_id = a.a_player_id THEN b_player_id ELSE a_player_id END
               || ':' || v.sharer_player_id AS id,
           jsonb_build_object(
               'viewer', CASE WHEN v.sharer_player_id = a.a_player_id THEN b_player_id ELSE a_player_id END,
               'owner', v.sharer_player_id, 'level', v.level) AS data
    FROM vision_shares v JOIN alliances a ON a.id = v.alliance_id
    WHERE a.status = 'active';

-- Emit one outbox event per changed entity. `version` is the commit-order
-- clock in microseconds; the mirror ignores anything older than what it holds.
CREATE FUNCTION mirror_emit() RETURNS trigger AS $$
DECLARE
    ent  TEXT := TG_ARGV[0];
    rec  RECORD;
    j    JSONB;
    eid  TEXT;
    wid  UUID;
    d    JSONB;
    op   TEXT := 'upsert';
    v    BIGINT := floor(extract(epoch FROM clock_timestamp()) * 1000000)::bigint;
BEGIN
    IF TG_OP = 'DELETE' THEN rec := OLD; ELSE rec := NEW; END IF;
    j := to_jsonb(rec); -- records resolve fields eagerly; jsonb lookups do not
    eid := CASE ent
        WHEN 'tile' THEN (j ->> 'q') || ',' || (j ->> 'r')
        WHEN 'resource' THEN (j ->> 'player_id') || ':' || (j ->> 'resource')
        WHEN 'settlement' THEN j ->> 'player_id'
        WHEN 'member' THEN j ->> 'player_id'
        WHEN 'province' THEN j ->> 'province_id'
        WHEN 'grant' THEN NULL
        ELSE j ->> 'id' END;

    IF ent = 'grant' THEN
        -- vision_shares: resolve through the alliance (also for deletes).
        SELECT a.world_id,
               CASE WHEN (j ->> 'sharer_player_id')::uuid = a.a_player_id THEN a.b_player_id ELSE a.a_player_id END
                   || ':' || (j ->> 'sharer_player_id')
          INTO wid, eid FROM alliances a WHERE a.id = (j ->> 'alliance_id')::uuid;
        IF eid IS NULL THEN RETURN NULL; END IF;
    END IF;

    IF wid IS NULL THEN
        wid := COALESCE((j ->> 'world_id')::uuid,
            CASE ent
                WHEN 'member' THEN (SELECT world_id FROM kingdoms WHERE id = (j ->> 'kingdom_id')::uuid)
                WHEN 'province' THEN (SELECT world_id FROM provinces WHERE id = (j ->> 'province_id')::bigint)
            END);
    END IF;
    IF wid IS NULL THEN RETURN NULL; END IF;

    IF TG_OP = 'DELETE' THEN
        op := 'delete';
    ELSE
        -- ids are only unique within a world
        EXECUTE format('SELECT data FROM mirror_%s WHERE world_id = $1 AND id = $2', ent)
            INTO d USING wid, eid;
        IF d IS NULL THEN op := 'delete'; END IF;
    END IF;

    INSERT INTO outbox (world_id, topic, idempotency_key, payload, next_attempt_at)
    VALUES (wid, 'state.' || ent,
            'state:' || ent || ':' || eid || ':' || v || ':' || substr(md5(random()::text), 1, 8),
            jsonb_build_object('entity', ent, 'op', op, 'id', eid, 'version', v, 'data', d),
            now());
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER mirror_players AFTER INSERT OR UPDATE OF display_name, civilization OR DELETE
    ON players FOR EACH ROW EXECUTE FUNCTION mirror_emit('player');
CREATE TRIGGER mirror_settlements AFTER INSERT OR UPDATE OR DELETE
    ON settlements FOR EACH ROW EXECUTE FUNCTION mirror_emit('settlement');
CREATE TRIGGER mirror_tiles_ins AFTER INSERT ON world_tiles
    FOR EACH ROW WHEN (NEW.owner_player_id IS NOT NULL) EXECUTE FUNCTION mirror_emit('tile');
CREATE TRIGGER mirror_tiles_upd AFTER UPDATE OF owner_player_id, kingdom_id, tile_class ON world_tiles
    FOR EACH ROW WHEN (OLD.owner_player_id IS DISTINCT FROM NEW.owner_player_id
                    OR OLD.kingdom_id IS DISTINCT FROM NEW.kingdom_id
                    OR OLD.tile_class IS DISTINCT FROM NEW.tile_class)
    EXECUTE FUNCTION mirror_emit('tile');
CREATE TRIGGER mirror_provinces AFTER INSERT OR UPDATE OR DELETE
    ON province_state FOR EACH ROW EXECUTE FUNCTION mirror_emit('province');
CREATE TRIGGER mirror_kingdoms AFTER INSERT OR UPDATE OR DELETE
    ON kingdoms FOR EACH ROW EXECUTE FUNCTION mirror_emit('kingdom');
CREATE TRIGGER mirror_members AFTER INSERT OR UPDATE OR DELETE
    ON kingdom_members FOR EACH ROW EXECUTE FUNCTION mirror_emit('member');
CREATE TRIGGER mirror_alliances AFTER INSERT OR UPDATE OR DELETE
    ON alliances FOR EACH ROW EXECUTE FUNCTION mirror_emit('alliance');
CREATE TRIGGER mirror_buildings AFTER INSERT OR UPDATE OR DELETE
    ON buildings FOR EACH ROW EXECUTE FUNCTION mirror_emit('building');
CREATE TRIGGER mirror_armies AFTER INSERT OR UPDATE OR DELETE
    ON armies FOR EACH ROW EXECUTE FUNCTION mirror_emit('army');
CREATE TRIGGER mirror_grants AFTER INSERT OR UPDATE OR DELETE
    ON vision_shares FOR EACH ROW EXECUTE FUNCTION mirror_emit('grant');
-- player_resources changes on every settle, so resources are mirrored by the
-- reconciler's periodic snapshot rather than by a trigger.

-- Reconciliation: one checkpoint row per entity and run, plus an audit trail.
CREATE TABLE sync_checkpoint (
    world_id          UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    entity            TEXT NOT NULL,
    last_run_at       TIMESTAMPTZ NOT NULL,
    last_outbox_id    BIGINT NOT NULL DEFAULT 0,
    rows_postgres     BIGINT NOT NULL,
    rows_mirror       BIGINT NOT NULL,
    discrepancies     INTEGER NOT NULL,
    PRIMARY KEY (world_id, entity)
);

CREATE TABLE sync_audit (
    id         BIGSERIAL PRIMARY KEY,
    world_id   UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    run_id     UUID NOT NULL,
    at         TIMESTAMPTZ NOT NULL,
    entity     TEXT NOT NULL,
    entity_id  TEXT,
    kind       TEXT NOT NULL CHECK (kind IN (
        'missing_in_mirror', 'extra_in_mirror', 'digest_mismatch', 'mirror_newer',
        'undelivered_event', 'stuck_event', 'repaired', 'repair_failed', 'run_summary')),
    detail     JSONB NOT NULL DEFAULT '{}'
);

CREATE INDEX sync_audit_world_idx ON sync_audit (world_id, id DESC);
CREATE INDEX sync_audit_run_idx ON sync_audit (run_id);
