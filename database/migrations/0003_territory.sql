-- Phase 2: settlements, player resources, and current-ownership claims.
--
-- The ownership ledger is append-only history. Only one row per tile may be
-- unreleased; historical rows remain for audit and future replay.

ALTER TABLE territory_ownership
    DROP CONSTRAINT IF EXISTS territory_ownership_single_current;

CREATE UNIQUE INDEX territory_ownership_current_unique
    ON territory_ownership (tile_id)
    WHERE released_at IS NULL;

CREATE INDEX territory_ownership_tile_idx ON territory_ownership (tile_id);

CREATE TABLE settlements (
    id          UUID PRIMARY KEY,
    world_id    UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    player_id   UUID NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    tile_id     BIGINT NOT NULL REFERENCES world_tiles(id) ON DELETE CASCADE,
    name        TEXT NOT NULL,
    level       INTEGER NOT NULL DEFAULT 1 CHECK (level >= 1),
    founded_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT settlements_player_unique UNIQUE (player_id),
    CONSTRAINT settlements_tile_unique UNIQUE (tile_id),
    CONSTRAINT settlements_name_not_blank CHECK (length(trim(name)) > 0)
);

CREATE INDEX settlements_world_idx ON settlements (world_id);

CREATE TABLE player_resources (
    player_id            UUID NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    world_id             UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    resource             SMALLINT NOT NULL,
    amount               BIGINT NOT NULL DEFAULT 0 CHECK (amount >= 0),
    capacity             BIGINT NOT NULL CHECK (capacity > 0),
    production_per_hour  BIGINT NOT NULL DEFAULT 0 CHECK (production_per_hour >= 0),
    updated_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (player_id, resource)
);

CREATE INDEX player_resources_world_idx ON player_resources (world_id);
