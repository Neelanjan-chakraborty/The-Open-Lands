-- A building left damaged for too long falls into ruin (condition 'ruined', drawn burnt by mirror_building). Repair
-- is a construction item that needs a builder; it restores the building to intact.
ALTER TABLE buildings ADD COLUMN damaged_since TIMESTAMPTZ;
UPDATE buildings SET damaged_since = COALESCE(captured_at, created_at) WHERE condition = 'damaged';

ALTER TABLE construction_queue DROP CONSTRAINT construction_queue_kind_check;
ALTER TABLE construction_queue ADD CONSTRAINT construction_queue_kind_check
    CHECK (kind IN ('build', 'upgrade_building', 'upgrade_settlement', 'repair'));
