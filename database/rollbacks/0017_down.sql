-- Removes building states from the mirror: ruined buildings become damaged, the view returns to its 0016 shape.
DROP TRIGGER IF EXISTS mirror_battle_state ON live_battles;
DROP FUNCTION IF EXISTS mirror_touch_battle_buildings();
DROP TRIGGER IF EXISTS mirror_construction ON construction_queue;
CREATE OR REPLACE VIEW mirror_building AS
    SELECT b.world_id, b.id::text AS id,
           jsonb_build_object('owner', b.player_id, 'q', t.q, 'r', t.r, 'kind', b.kind,
                              'level', b.level) AS data
    FROM buildings b JOIN world_tiles t ON t.id = b.tile_id;
UPDATE buildings SET condition = 'damaged' WHERE condition = 'ruined';
ALTER TABLE buildings DROP CONSTRAINT buildings_condition_check;
ALTER TABLE buildings ADD CONSTRAINT buildings_condition_check CHECK (condition IN ('intact', 'damaged'));
DELETE FROM _sqlx_migrations WHERE version = 17;
