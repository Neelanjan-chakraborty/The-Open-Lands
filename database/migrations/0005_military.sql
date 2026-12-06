-- Phase 4: armies, movement orders, and battle reports.

CREATE TABLE armies (
    id           UUID PRIMARY KEY,
    world_id     UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    player_id    UUID NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    spearmen     INTEGER NOT NULL DEFAULT 0 CHECK (spearmen >= 0),
    archers      INTEGER NOT NULL DEFAULT 0 CHECK (archers >= 0),
    cavalry      INTEGER NOT NULL DEFAULT 0 CHECK (cavalry >= 0),
    q            INTEGER NOT NULL,
    r            INTEGER NOT NULL,
    status       TEXT NOT NULL DEFAULT 'idle' CHECK (status IN ('idle', 'moving')),
    dest_q       INTEGER,
    dest_r       INTEGER,
    departed_at  TIMESTAMPTZ,
    arrives_at   TIMESTAMPTZ,
    ready_at     TIMESTAMPTZ NOT NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT armies_not_empty CHECK (spearmen + archers + cavalry > 0),
    CONSTRAINT armies_name_not_blank CHECK (length(trim(name)) > 0),
    CONSTRAINT armies_moving_fields CHECK (
        (status = 'moving') = (
            dest_q IS NOT NULL AND dest_r IS NOT NULL
            AND departed_at IS NOT NULL AND arrives_at IS NOT NULL
        )
    )
);

CREATE INDEX armies_player_idx ON armies (player_id);
CREATE INDEX armies_idle_tile_idx ON armies (world_id, q, r) WHERE status = 'idle';
CREATE INDEX armies_due_idx ON armies (arrives_at) WHERE status = 'moving';

-- Every input needed to replay the battle is stored beside the result.
CREATE TABLE battles (
    id                       UUID PRIMARY KEY,
    world_id                 UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    attacker_player_id       UUID NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    defender_player_id       UUID REFERENCES players(id) ON DELETE SET NULL,
    attacker_army_id         UUID NOT NULL,
    q                        INTEGER NOT NULL,
    r                        INTEGER NOT NULL,
    occurred_at              TIMESTAMPTZ NOT NULL,
    seed                     BIGINT NOT NULL,
    variance_percent         INTEGER NOT NULL,
    terrain_defense_percent  INTEGER NOT NULL,
    fortification_percent    INTEGER NOT NULL,
    attacker_troops          JSONB NOT NULL,
    defender_troops          JSONB NOT NULL,
    militia                  JSONB NOT NULL,
    attacker_strength        BIGINT NOT NULL,
    defender_strength        BIGINT NOT NULL,
    attacker_wins            BOOLEAN NOT NULL,
    attacker_loss_percent    INTEGER NOT NULL,
    defender_loss_percent    INTEGER NOT NULL,
    attacker_losses          JSONB NOT NULL,
    defender_losses          JSONB NOT NULL,
    tile_captured            BOOLEAN NOT NULL,
    plunder                  JSONB NOT NULL
);

CREATE INDEX battles_attacker_idx ON battles (attacker_player_id, occurred_at DESC);
CREATE INDEX battles_defender_idx ON battles (defender_player_id, occurred_at DESC);
-- One battle per army per arrival instant: resolving twice is impossible.
CREATE UNIQUE INDEX battles_army_arrival_unique ON battles (attacker_army_id, occurred_at);
