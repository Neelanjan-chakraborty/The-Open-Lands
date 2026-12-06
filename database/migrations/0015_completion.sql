-- Completion pass: held refunds, shared vision, joint defence, vassal tribute,
-- kingdom policies, durable combat history.

-- Refunds that do not fit in storage wait here until the player has room.
-- Nothing legitimately refundable is ever destroyed.
CREATE TABLE resource_claims (
    id         BIGSERIAL PRIMARY KEY,
    world_id   UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    player_id  UUID NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    resource   SMALLINT NOT NULL,
    amount     BIGINT NOT NULL CHECK (amount > 0),
    reason     TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL
);

CREATE INDEX resource_claims_player_idx ON resource_claims (player_id, id);

-- Each ally chooses what to share with the pact; sharing ends with the pact.
CREATE TABLE vision_shares (
    alliance_id      UUID NOT NULL REFERENCES alliances(id) ON DELETE CASCADE,
    sharer_player_id UUID NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    level            TEXT NOT NULL CHECK (level IN ('map', 'full')),
    updated_at       TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (alliance_id, sharer_player_id)
);

-- A land owner decides whether allied armies standing on their land defend it.
CREATE TABLE defence_grants (
    alliance_id     UUID NOT NULL REFERENCES alliances(id) ON DELETE CASCADE,
    owner_player_id UUID NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    enabled         BOOLEAN NOT NULL,
    updated_at      TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (alliance_id, owner_player_id)
);

-- One row per participant per battle. Kingdom and war are snapshots, so
-- history survives leaving a kingdom or a kingdom collapsing.
CREATE TABLE battle_participants (
    id             BIGSERIAL PRIMARY KEY,
    battle_id      UUID NOT NULL REFERENCES battles(id) ON DELETE CASCADE,
    world_id       UUID NOT NULL,
    player_id      UUID REFERENCES players(id) ON DELETE SET NULL,
    kingdom_id     UUID,
    role           TEXT NOT NULL CHECK (role IN ('attacker', 'defender', 'ally_defender')),
    war_id         UUID,
    siege_id       UUID,
    homeland       BOOLEAN NOT NULL DEFAULT FALSE,
    won            BOOLEAN NOT NULL,
    troops_in      JSONB NOT NULL,
    troops_lost    JSONB NOT NULL,
    plunder        JSONB NOT NULL DEFAULT '[0,0,0,0]'::jsonb,
    opponent_player_id UUID,
    occurred_at    TIMESTAMPTZ NOT NULL
);

CREATE INDEX battle_participants_world_idx ON battle_participants (world_id, occurred_at DESC);
CREATE INDEX battle_participants_player_idx ON battle_participants (player_id, occurred_at DESC);
CREATE INDEX battle_participants_kingdom_idx ON battle_participants (kingdom_id, occurred_at DESC)
    WHERE kingdom_id IS NOT NULL;
CREATE INDEX battle_participants_war_idx ON battle_participants (war_id) WHERE war_id IS NOT NULL;

INSERT INTO battle_participants
    (battle_id, world_id, player_id, role, won, troops_in, troops_lost, plunder,
     opponent_player_id, homeland, occurred_at)
SELECT id, world_id, attacker_player_id, 'attacker', attacker_wins, attacker_troops,
       attacker_losses, plunder, defender_player_id, FALSE, occurred_at
FROM battles
UNION ALL
SELECT id, world_id, defender_player_id, 'defender', NOT attacker_wins, defender_troops,
       defender_losses, '[0,0,0,0]'::jsonb, attacker_player_id, FALSE, occurred_at
FROM battles WHERE defender_player_id IS NOT NULL;

-- Vassal tribute: a share of what the vassal *produces*, recorded for both sides.
ALTER TABLE vassalages ADD COLUMN suspended BOOLEAN NOT NULL DEFAULT FALSE;

CREATE TABLE tribute_ledger (
    id                  BIGSERIAL PRIMARY KEY,
    world_id            UUID NOT NULL,
    vassal_kingdom_id   UUID NOT NULL,
    overlord_kingdom_id UUID NOT NULL,
    from_player_id      UUID REFERENCES players(id) ON DELETE SET NULL,
    to_player_id        UUID REFERENCES players(id) ON DELETE SET NULL,
    resource            SMALLINT NOT NULL,
    basis               BIGINT NOT NULL CHECK (basis >= 0),
    percent             INTEGER NOT NULL,
    amount              BIGINT NOT NULL CHECK (amount >= 0),
    status              TEXT NOT NULL CHECK (status IN ('pending', 'delivered', 'missed')),
    period_end          TIMESTAMPTZ NOT NULL,
    created_at          TIMESTAMPTZ NOT NULL,
    delivered_at        TIMESTAMPTZ
);

CREATE INDEX tribute_pending_idx ON tribute_ledger (to_player_id) WHERE status = 'pending';
CREATE INDEX tribute_from_idx ON tribute_ledger (from_player_id, id DESC);
CREATE INDEX tribute_vassal_idx ON tribute_ledger (vassal_kingdom_id, id DESC);

-- Kingdom governance: a change is recorded and becomes active after a delay.
CREATE TABLE kingdom_policies (
    kingdom_id    UUID NOT NULL REFERENCES kingdoms(id) ON DELETE CASCADE,
    key           TEXT NOT NULL,
    value         JSONB NOT NULL,
    pending_value JSONB,
    effective_at  TIMESTAMPTZ,
    changed_by    UUID REFERENCES players(id) ON DELETE SET NULL,
    changed_at    TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (kingdom_id, key)
);

CREATE TABLE kingdom_policy_log (
    id           BIGSERIAL PRIMARY KEY,
    kingdom_id   UUID NOT NULL,
    key          TEXT NOT NULL,
    old_value    JSONB,
    new_value    JSONB NOT NULL,
    changed_by   UUID,
    changed_at   TIMESTAMPTZ NOT NULL,
    effective_at TIMESTAMPTZ NOT NULL
);

CREATE INDEX kingdom_policy_log_idx ON kingdom_policy_log (kingdom_id, id DESC);
