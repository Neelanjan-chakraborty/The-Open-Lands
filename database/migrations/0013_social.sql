-- Phase 5: chat, alliances between sides (kingdoms or lone players), leaderboards.

CREATE TABLE chat_messages (
    id                  BIGSERIAL PRIMARY KEY,
    world_id            UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    channel             TEXT NOT NULL,
    kind                TEXT NOT NULL DEFAULT 'text'
        CHECK (kind IN ('text', 'alliance_proposal', 'alliance_response', 'system')),
    sender_player_id    UUID NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    recipient_player_id UUID REFERENCES players(id) ON DELETE CASCADE,
    kingdom_id          UUID REFERENCES kingdoms(id) ON DELETE CASCADE,
    body                TEXT NOT NULL CHECK (length(body) BETWEEN 1 AND 400),
    ref_id              UUID,
    created_at          TIMESTAMPTZ NOT NULL
);

CREATE INDEX chat_channel_idx ON chat_messages (world_id, channel, id DESC);
CREATE INDEX chat_sender_idx ON chat_messages (sender_player_id, created_at DESC);

CREATE TABLE chat_mutes (
    player_id  UUID PRIMARY KEY REFERENCES players(id) ON DELETE CASCADE,
    until      TIMESTAMPTZ NOT NULL,
    reason     TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL
);

CREATE TABLE chat_reports (
    message_id         BIGINT NOT NULL REFERENCES chat_messages(id) ON DELETE CASCADE,
    reporter_player_id UUID NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    reason             TEXT NOT NULL DEFAULT '',
    created_at         TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (message_id, reporter_player_id)
);

ALTER TABLE players ADD COLUMN oathbreaker_until TIMESTAMPTZ;

-- Alliances are agreed through chat and backed by an equal tribute that both
-- sides lock in escrow. `a` is the proposer's side, `b` the accepting side.
CREATE TABLE alliance_proposals (
    id                  UUID PRIMARY KEY,
    world_id            UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    proposer_player_id  UUID NOT NULL REFERENCES players(id),
    target_player_id    UUID NOT NULL REFERENCES players(id),
    proposer_kingdom_id UUID REFERENCES kingdoms(id),
    target_kingdom_id   UUID REFERENCES kingdoms(id),
    tribute             JSONB NOT NULL,
    term_hours          INTEGER NOT NULL CHECK (term_hours > 0),
    status              TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'accepted', 'declined', 'cancelled', 'expired')),
    created_at          TIMESTAMPTZ NOT NULL,
    expires_at          TIMESTAMPTZ NOT NULL,
    resolved_at         TIMESTAMPTZ,
    CONSTRAINT alliance_proposals_not_self CHECK (proposer_player_id <> target_player_id)
);

CREATE UNIQUE INDEX alliance_proposals_pair_pending
    ON alliance_proposals (LEAST(proposer_player_id, target_player_id),
                           GREATEST(proposer_player_id, target_player_id))
    WHERE status = 'pending';

CREATE TABLE alliances (
    id                  UUID PRIMARY KEY,
    world_id            UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    a_player_id         UUID NOT NULL REFERENCES players(id),
    b_player_id         UUID NOT NULL REFERENCES players(id),
    a_kingdom_id        UUID REFERENCES kingdoms(id),
    b_kingdom_id        UUID REFERENCES kingdoms(id),
    tribute             JSONB NOT NULL,
    formed_at           TIMESTAMPTZ NOT NULL,
    ends_at             TIMESTAMPTZ NOT NULL,
    status              TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'expired', 'dissolved', 'broken')),
    ended_at            TIMESTAMPTZ,
    broken_by           UUID REFERENCES players(id),
    dissolve_requested_by UUID REFERENCES players(id),
    CONSTRAINT alliances_not_self CHECK (a_player_id <> b_player_id)
);

CREATE UNIQUE INDEX alliances_pair_active
    ON alliances (LEAST(a_player_id, b_player_id), GREATEST(a_player_id, b_player_id))
    WHERE status = 'active';
CREATE INDEX alliances_a_idx ON alliances (a_player_id, status);
CREATE INDEX alliances_b_idx ON alliances (b_player_id, status);

-- Are `x` and `y` on allied sides at `at`?
CREATE FUNCTION allied_players(x UUID, y UUID, at TIMESTAMPTZ) RETURNS BOOLEAN AS $$
    SELECT EXISTS (
        SELECT 1 FROM alliances al
        WHERE al.status = 'active' AND al.formed_at <= at AND at < al.ends_at
          AND ((war_side_has(al.a_player_id, al.a_kingdom_id, x)
                AND war_side_has(al.b_player_id, al.b_kingdom_id, y))
            OR (war_side_has(al.a_player_id, al.a_kingdom_id, y)
                AND war_side_has(al.b_player_id, al.b_kingdom_id, x))))
$$ LANGUAGE sql STABLE;
