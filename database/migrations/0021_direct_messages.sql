-- Direct messages between two players. The messages themselves are ordinary `chat_messages` rows on the channel
-- `dm:<low>:<high>`; this table holds the request/accept/block state and each side's read position.
CREATE TABLE dm_threads (
    world_id     UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    player_low   UUID NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    player_high  UUID NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    requested_by UUID NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    status       TEXT NOT NULL CHECK (status IN ('pending', 'accepted', 'blocked')),
    blocked_by   UUID REFERENCES players(id) ON DELETE SET NULL,
    low_read     BIGINT NOT NULL DEFAULT 0,
    high_read    BIGINT NOT NULL DEFAULT 0,
    created_at   TIMESTAMPTZ NOT NULL,
    updated_at   TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (player_low, player_high),
    CONSTRAINT dm_threads_ordered CHECK (player_low < player_high)
);

CREATE INDEX dm_threads_high_idx ON dm_threads (player_high);
