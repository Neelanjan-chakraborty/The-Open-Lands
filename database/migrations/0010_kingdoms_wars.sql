-- Phase -5: political layer. Kingdoms are separate from homelands and culture.

CREATE TABLE kingdoms (
    id              UUID PRIMARY KEY,
    world_id        UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    name            TEXT NOT NULL,
    name_lower      TEXT NOT NULL,
    ruler_player_id UUID NOT NULL REFERENCES players(id),
    status          TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'collapsed')),
    founded_at      TIMESTAMPTZ NOT NULL,
    collapsed_at    TIMESTAMPTZ,
    below_minimum_since TIMESTAMPTZ,
    war_exhaustion  INTEGER NOT NULL DEFAULT 0 CHECK (war_exhaustion >= 0),
    exhaustion_at   TIMESTAMPTZ,
    CONSTRAINT kingdoms_name_not_blank CHECK (length(trim(name)) > 0)
);

CREATE UNIQUE INDEX kingdoms_name_unique ON kingdoms (world_id, name_lower) WHERE status = 'active';

CREATE TABLE kingdom_members (
    player_id  UUID PRIMARY KEY REFERENCES players(id) ON DELETE CASCADE,
    kingdom_id UUID NOT NULL REFERENCES kingdoms(id) ON DELETE CASCADE,
    role       TEXT NOT NULL CHECK (role IN ('ruler', 'governor', 'member')),
    joined_at  TIMESTAMPTZ NOT NULL
);

CREATE INDEX kingdom_members_kingdom_idx ON kingdom_members (kingdom_id);

CREATE TABLE kingdom_invites (
    kingdom_id UUID NOT NULL REFERENCES kingdoms(id) ON DELETE CASCADE,
    player_id  UUID NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    invited_by UUID NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (kingdom_id, player_id)
);

CREATE TABLE vassalages (
    vassal_kingdom_id   UUID PRIMARY KEY REFERENCES kingdoms(id) ON DELETE CASCADE,
    overlord_kingdom_id UUID NOT NULL REFERENCES kingdoms(id) ON DELETE CASCADE,
    tribute_percent     INTEGER NOT NULL CHECK (tribute_percent BETWEEN 0 AND 30),
    since               TIMESTAMPTZ NOT NULL,
    CONSTRAINT vassalages_not_self CHECK (vassal_kingdom_id <> overlord_kingdom_id)
);

-- Is `candidate` on the side described by (side_player, side_kingdom)?
CREATE FUNCTION war_side_has(side_player UUID, side_kingdom UUID, candidate UUID)
RETURNS BOOLEAN AS $$
    SELECT CASE
        WHEN side_kingdom IS NOT NULL THEN EXISTS (
            SELECT 1 FROM kingdom_members km
            WHERE km.player_id = candidate AND km.kingdom_id = side_kingdom)
        ELSE side_player = candidate
    END
$$ LANGUAGE sql STABLE;

-- A war is between two sides. A side is a kingdom (all its members) or a
-- single kingdomless player.
CREATE TABLE wars (
    id                 UUID PRIMARY KEY,
    world_id           UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    declarer_player_id UUID NOT NULL REFERENCES players(id),
    target_player_id   UUID NOT NULL REFERENCES players(id),
    declarer_kingdom_id UUID REFERENCES kingdoms(id),
    target_kingdom_id  UUID REFERENCES kingdoms(id),
    declared_at        TIMESTAMPTZ NOT NULL,
    ends_at            TIMESTAMPTZ NOT NULL,
    extended           BOOLEAN NOT NULL DEFAULT FALSE,
    truce_until        TIMESTAMPTZ NOT NULL,
    ended_early_at     TIMESTAMPTZ,
    CONSTRAINT wars_not_self CHECK (declarer_player_id <> target_player_id)
);

CREATE INDEX wars_declarer_idx ON wars (declarer_player_id, ends_at DESC);
CREATE INDEX wars_target_idx ON wars (target_player_id, ends_at DESC);

CREATE TABLE treaties (
    id                  UUID PRIMARY KEY,
    world_id            UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    war_id              UUID REFERENCES wars(id),
    kind                TEXT NOT NULL CHECK (kind IN ('white_peace', 'cession', 'vassalage')),
    proposer_player_id  UUID NOT NULL REFERENCES players(id),
    target_player_id    UUID NOT NULL REFERENCES players(id),
    proposer_kingdom_id UUID REFERENCES kingdoms(id),
    target_kingdom_id   UUID REFERENCES kingdoms(id),
    terms               JSONB NOT NULL DEFAULT '{}'::jsonb,
    status              TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'accepted', 'declined', 'expired', 'void')),
    proposed_at         TIMESTAMPTZ NOT NULL,
    expires_at          TIMESTAMPTZ NOT NULL,
    resolved_at         TIMESTAMPTZ
);

CREATE INDEX treaties_target_idx ON treaties (target_player_id, status);
CREATE UNIQUE INDEX treaties_one_pending_per_war ON treaties (war_id, kind) WHERE status = 'pending';
