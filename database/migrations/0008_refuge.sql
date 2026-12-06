-- Phase 4.2: a fallen capital becomes a refugee camp, not a game over.

ALTER TABLE players
    ADD COLUMN refuge_until TIMESTAMPTZ,
    ADD COLUMN refuge_relocations INTEGER NOT NULL DEFAULT 0 CHECK (refuge_relocations >= 0);
