-- Phase 5: every clash is fought by the deterministic real-time engine.
-- `commands` is the ordered log of human orders (tick, command); with the
-- stored inputs it replays the battle exactly.

ALTER TABLE battles
    ADD COLUMN mode TEXT NOT NULL DEFAULT 'auto' CHECK (mode IN ('auto', 'sim', 'live')),
    ADD COLUMN ticks INTEGER NOT NULL DEFAULT 0,
    ADD COLUMN commands JSONB NOT NULL DEFAULT '[]'::jsonb;
