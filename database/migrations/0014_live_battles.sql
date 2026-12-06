-- Phase 5: battles that humans can command in real time.
-- An open row freezes both sides' armies (status 'fighting'); the full input
-- and the ordered command log live here, so a crash can be recovered by
-- replaying the fight deterministically.

ALTER TABLE armies DROP CONSTRAINT armies_status_check;
ALTER TABLE armies ADD CONSTRAINT armies_status_check
    CHECK (status IN ('idle', 'moving', 'fighting'));

CREATE TABLE live_battles (
    id                 UUID PRIMARY KEY,
    world_id           UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    attacker_player_id UUID NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    defender_player_id UUID NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    attacker_army_id   UUID NOT NULL,
    ctx                JSONB NOT NULL,
    commands           JSONB NOT NULL DEFAULT '[]'::jsonb,
    status             TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'finished')),
    started_at         TIMESTAMPTZ NOT NULL,
    finished_at        TIMESTAMPTZ
);

CREATE INDEX live_battles_open_idx ON live_battles (world_id) WHERE status = 'open';
CREATE UNIQUE INDEX live_battles_one_per_army ON live_battles (attacker_army_id) WHERE status = 'open';
