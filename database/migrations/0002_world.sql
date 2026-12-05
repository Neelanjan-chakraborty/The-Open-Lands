-- Persistent world chunks and tiles.
--
-- Terrain content is deterministic from the world seed. These rows are a cache
-- and the authoritative store for mutable ownership/protection state.

CREATE TABLE world_chunks (
    id           BIGSERIAL PRIMARY KEY,
    world_id     UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    chunk_x      INTEGER NOT NULL,
    chunk_y      INTEGER NOT NULL,
    generated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT world_chunks_unique UNIQUE (world_id, chunk_x, chunk_y)
);

CREATE TABLE world_tiles (
    id                BIGSERIAL PRIMARY KEY,
    world_id          UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    q                 INTEGER NOT NULL,
    r                 INTEGER NOT NULL,
    chunk_x           INTEGER NOT NULL,
    chunk_y           INTEGER NOT NULL,
    terrain           SMALLINT NOT NULL,
    resource          SMALLINT,
    richness          SMALLINT NOT NULL DEFAULT 0 CHECK (richness BETWEEN 0 AND 5),
    owner_player_id   UUID REFERENCES players(id) ON DELETE SET NULL,
    kingdom_id        UUID,
    explored          BOOLEAN NOT NULL DEFAULT TRUE,
    protected_until   TIMESTAMPTZ,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT world_tiles_unique_coord UNIQUE (world_id, q, r)
);

CREATE INDEX world_tiles_chunk_idx ON world_tiles (world_id, chunk_x, chunk_y);
CREATE INDEX world_tiles_owner_idx ON world_tiles (owner_player_id)
    WHERE owner_player_id IS NOT NULL;
CREATE INDEX world_tiles_kingdom_idx ON world_tiles (kingdom_id)
    WHERE kingdom_id IS NOT NULL;

-- Claim ledger. The current owner is denormalized onto world_tiles for fast map
-- queries; every ownership transition also appends a ledger row in the same
-- transaction once territory claiming is implemented.
CREATE TABLE territory_ownership (
    id              BIGSERIAL PRIMARY KEY,
    world_id        UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    tile_id         BIGINT NOT NULL REFERENCES world_tiles(id) ON DELETE CASCADE,
    player_id       UUID REFERENCES players(id) ON DELETE SET NULL,
    kingdom_id      UUID,
    acquired_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    released_at     TIMESTAMPTZ,
    claim_reason    TEXT NOT NULL DEFAULT 'claim',
    CONSTRAINT territory_ownership_single_current UNIQUE (tile_id)
        DEFERRABLE INITIALLY IMMEDIATE
);

CREATE INDEX territory_ownership_player_idx ON territory_ownership (player_id);
