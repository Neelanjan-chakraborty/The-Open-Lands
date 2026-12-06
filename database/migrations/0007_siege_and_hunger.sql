-- Phase 4.1: sieges of settlements and desertion when armies starve.

ALTER TABLE player_resources ADD COLUMN starving_since TIMESTAMPTZ;

ALTER TABLE settlements
    ADD COLUMN siege_breaches INTEGER NOT NULL DEFAULT 0 CHECK (siege_breaches >= 0),
    ADD COLUMN last_breach_at TIMESTAMPTZ;

ALTER TABLE battles
    ADD COLUMN settlement_fell BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN siege_breaches INTEGER NOT NULL DEFAULT 0;
