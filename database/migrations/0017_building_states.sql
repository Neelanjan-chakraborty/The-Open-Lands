-- Building states for the client: what a building looks like (foundation, under construction, built, burning,
-- broken, burnt to the ground). The state is derived, never stored twice:
--   constructing  a pending 'build' item in construction_queue (the client splits it into foundation / building by progress)
--   fire          an open live battle on the building's tile
--   burnt         buildings.condition = 'ruined' (supported here; no game rule ruins a building yet)
--   broken        buildings.condition = 'damaged' (captured or damaged)
--   built         everything else
ALTER TABLE buildings DROP CONSTRAINT buildings_condition_check;
ALTER TABLE buildings ADD CONSTRAINT buildings_condition_check
    CHECK (condition IN ('intact', 'damaged', 'ruined'));

CREATE OR REPLACE VIEW mirror_building AS
    SELECT b.world_id, b.id::text AS id,
           jsonb_build_object(
               'owner', b.player_id, 'q', t.q, 'r', t.r, 'kind', b.kind, 'level', b.level,
               'state', CASE
                   WHEN b.condition = 'ruined' THEN 'burnt'
                   WHEN EXISTS (SELECT 1 FROM live_battles lb
                                WHERE lb.world_id = b.world_id AND lb.status = 'open'
                                  AND (lb.ctx -> 'dest' ->> 'q')::int = t.q
                                  AND (lb.ctx -> 'dest' ->> 'r')::int = t.r) THEN 'fire'
                   WHEN b.condition = 'damaged' THEN 'broken'
                   ELSE 'built' END,
               'since_us', 0, 'until_us', 0) AS data
    FROM buildings b JOIN world_tiles t ON t.id = b.tile_id
    UNION ALL
    SELECT q.world_id, q.id::text AS id,
           jsonb_build_object(
               'owner', q.player_id, 'q', t.q, 'r', t.r, 'kind', q.building_kind, 'level', 1,
               'state', 'constructing',
               'since_us', floor(extract(epoch FROM q.started_at) * 1000000)::bigint,
               'until_us', floor(extract(epoch FROM q.completes_at) * 1000000)::bigint) AS data
    FROM construction_queue q JOIN world_tiles t ON t.id = q.tile_id
    WHERE q.kind = 'build' AND q.status = 'pending' AND q.building_kind IS NOT NULL;

-- A queued build is a mirror entity too (id = the queue item); it disappears from the view when it completes.
CREATE TRIGGER mirror_construction AFTER INSERT OR UPDATE OR DELETE
    ON construction_queue FOR EACH ROW EXECUTE FUNCTION mirror_emit('building');

-- A battle starting or ending on a tile changes how its building looks: touch the building so the normal trigger re-emits it.
CREATE FUNCTION mirror_touch_battle_buildings() RETURNS trigger AS $$
DECLARE
    rec RECORD;
    bq  INTEGER;
    br  INTEGER;
BEGIN
    IF TG_OP = 'DELETE' THEN rec := OLD; ELSE rec := NEW; END IF;
    bq := (rec.ctx -> 'dest' ->> 'q')::int;
    br := (rec.ctx -> 'dest' ->> 'r')::int;
    IF bq IS NULL OR br IS NULL THEN RETURN NULL; END IF;
    UPDATE buildings b SET level = b.level
    FROM world_tiles t
    WHERE t.id = b.tile_id AND t.world_id = rec.world_id AND t.q = bq AND t.r = br;
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER mirror_battle_state AFTER INSERT OR UPDATE OF status OR DELETE
    ON live_battles FOR EACH ROW EXECUTE FUNCTION mirror_touch_battle_buildings();
