-- Desire paths: how worn each tile is by marching armies. `wear` is the use count as of `updated_at`; it decays
-- with a half-life when read (see tol-core::traffic), so unused paths fade away again.
CREATE TABLE tile_traffic (
    world_id    UUID             NOT NULL REFERENCES worlds (id) ON DELETE CASCADE,
    q           INTEGER          NOT NULL,
    r           INTEGER          NOT NULL,
    wear        DOUBLE PRECISION NOT NULL,
    updated_at  TIMESTAMPTZ      NOT NULL,
    PRIMARY KEY (world_id, q, r)
);
