-- Phase 3: buildings, construction queue, and exact lazy accrual.

ALTER TABLE player_resources
    ADD COLUMN accrual_remainder BIGINT NOT NULL DEFAULT 0
        CHECK (accrual_remainder >= 0 AND accrual_remainder < 3600);

ALTER TABLE settlements
    ADD CONSTRAINT settlements_level_max CHECK (level <= 10);

CREATE TABLE buildings (
    id            UUID PRIMARY KEY,
    world_id      UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    player_id     UUID NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    settlement_id UUID NOT NULL REFERENCES settlements(id) ON DELETE CASCADE,
    tile_id       BIGINT NOT NULL REFERENCES world_tiles(id) ON DELETE CASCADE,
    kind          SMALLINT NOT NULL,
    level         INTEGER NOT NULL DEFAULT 1 CHECK (level >= 1),
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT buildings_tile_unique UNIQUE (tile_id)
);

CREATE INDEX buildings_player_idx ON buildings (player_id);

CREATE TABLE construction_queue (
    id             UUID PRIMARY KEY,
    world_id       UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    player_id      UUID NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    settlement_id  UUID NOT NULL REFERENCES settlements(id) ON DELETE CASCADE,
    kind           TEXT NOT NULL
        CHECK (kind IN ('build', 'upgrade_building', 'upgrade_settlement')),
    building_kind  SMALLINT,
    building_id    UUID REFERENCES buildings(id) ON DELETE CASCADE,
    tile_id        BIGINT REFERENCES world_tiles(id) ON DELETE CASCADE,
    target_level   INTEGER NOT NULL CHECK (target_level >= 1),
    cost           JSONB NOT NULL,
    started_at     TIMESTAMPTZ NOT NULL,
    completes_at   TIMESTAMPTZ NOT NULL,
    status         TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'completed', 'cancelled')),
    finished_at    TIMESTAMPTZ,
    CONSTRAINT construction_queue_time_order CHECK (completes_at >= started_at)
);

CREATE INDEX construction_queue_pending_player_idx
    ON construction_queue (player_id, completes_at) WHERE status = 'pending';
CREATE INDEX construction_queue_pending_due_idx
    ON construction_queue (completes_at) WHERE status = 'pending';
CREATE UNIQUE INDEX construction_queue_pending_tile_unique
    ON construction_queue (tile_id) WHERE status = 'pending' AND kind = 'build';
CREATE UNIQUE INDEX construction_queue_pending_building_unique
    ON construction_queue (building_id) WHERE status = 'pending' AND kind = 'upgrade_building';
CREATE UNIQUE INDEX construction_queue_pending_settlement_unique
    ON construction_queue (settlement_id) WHERE status = 'pending' AND kind = 'upgrade_settlement';
