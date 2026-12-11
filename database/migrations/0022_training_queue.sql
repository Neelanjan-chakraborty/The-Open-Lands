-- Troops are trained in batches through one central queue per player. Each row is one batch (one queue slot) of one
-- unit kind, trained in a specific building; batches run back to back, and a finished batch becomes an army standing
-- next to the building that trained it. The cost is charged when the batch is queued and refunded if it is cancelled.
CREATE TABLE training_queue (
    id           UUID PRIMARY KEY,
    world_id     UUID NOT NULL REFERENCES worlds(id) ON DELETE CASCADE,
    player_id    UUID NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    building_id  UUID NOT NULL REFERENCES buildings(id) ON DELETE CASCADE,
    unit_kind    SMALLINT NOT NULL,
    troops       INTEGER NOT NULL CHECK (troops > 0),
    cost         JSONB NOT NULL,
    starts_at    TIMESTAMPTZ NOT NULL,
    completes_at TIMESTAMPTZ NOT NULL,
    created_at   TIMESTAMPTZ NOT NULL,
    CONSTRAINT training_queue_time_order CHECK (completes_at >= starts_at)
);

CREATE INDEX training_queue_player_idx ON training_queue (player_id, completes_at);
CREATE INDEX training_queue_due_idx ON training_queue (completes_at);
