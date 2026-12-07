-- Props (trees, bushes, rocks, ore, crops) are generated from the world seed; only what has been harvested is
-- stored. A harvested prop stays gone until `respawn_at`.
CREATE TABLE harvested_props (
    world_id      UUID        NOT NULL REFERENCES worlds (id) ON DELETE CASCADE,
    q             INTEGER     NOT NULL,
    r             INTEGER     NOT NULL,
    prop_index    SMALLINT    NOT NULL,
    harvested_by  UUID        NOT NULL REFERENCES players (id) ON DELETE CASCADE,
    harvested_at  TIMESTAMPTZ NOT NULL,
    respawn_at    TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (world_id, q, r, prop_index)
);

CREATE INDEX harvested_props_respawn_idx ON harvested_props (world_id, respawn_at);
