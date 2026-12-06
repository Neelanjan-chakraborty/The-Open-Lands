DROP TABLE IF EXISTS live_battles;
UPDATE armies SET status = 'idle', dest_q = NULL, dest_r = NULL, departed_at = NULL, arrives_at = NULL
    WHERE status = 'fighting';
ALTER TABLE armies DROP CONSTRAINT armies_status_check;
ALTER TABLE armies ADD CONSTRAINT armies_status_check CHECK (status IN ('idle', 'moving'));
