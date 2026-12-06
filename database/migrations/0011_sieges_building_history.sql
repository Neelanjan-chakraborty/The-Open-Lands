-- Phase -5: the siege/occupation lifecycle and building attribution.

CREATE TABLE sieges (
    id                  UUID PRIMARY KEY,
    world_id            UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    province_id         BIGINT NOT NULL REFERENCES provinces(id) ON DELETE CASCADE,
    target_kind         TEXT NOT NULL CHECK (target_kind IN ('province', 'homeland')),
    attacker_player_id  UUID NOT NULL REFERENCES players(id),
    attacker_kingdom_id UUID REFERENCES kingdoms(id),
    defender_player_id  UUID NOT NULL REFERENCES players(id),
    defender_kingdom_id UUID REFERENCES kingdoms(id),
    war_id              UUID NOT NULL REFERENCES wars(id),
    status              TEXT NOT NULL DEFAULT 'siege' CHECK (status IN (
        'siege', 'occupied', 'captured', 'relieved', 'liberated', 'lifted')),
    pressure            INTEGER NOT NULL DEFAULT 0 CHECK (pressure >= 0),
    last_pressure_at    TIMESTAMPTZ,
    started_at          TIMESTAMPTZ NOT NULL,
    occupation_started_at TIMESTAMPTZ,
    occupation_ends_at  TIMESTAMPTZ,
    finished_at         TIMESTAMPTZ,
    plundered           BOOLEAN NOT NULL DEFAULT FALSE,
    version             BIGINT NOT NULL DEFAULT 0
);

CREATE UNIQUE INDEX sieges_one_active ON sieges (province_id, defender_player_id)
    WHERE status IN ('siege', 'occupied');
CREATE INDEX sieges_due_idx ON sieges (occupation_ends_at) WHERE status = 'occupied';
CREATE INDEX sieges_attacker_idx ON sieges (attacker_player_id, started_at DESC);
CREATE INDEX sieges_defender_idx ON sieges (defender_player_id, started_at DESC);

-- Buildings remember who built them and in which culture, so a captured
-- province keeps its history instead of becoming blank land.
ALTER TABLE buildings
    ADD COLUMN builder_player_id UUID REFERENCES players(id) ON DELETE SET NULL,
    ADD COLUMN culture TEXT,
    ADD COLUMN condition TEXT NOT NULL DEFAULT 'intact' CHECK (condition IN ('intact', 'damaged')),
    ADD COLUMN captured_from UUID REFERENCES players(id) ON DELETE SET NULL,
    ADD COLUMN captured_at TIMESTAMPTZ;

UPDATE buildings b
SET builder_player_id = b.player_id,
    culture = (SELECT civilization FROM players p WHERE p.id = b.player_id);
