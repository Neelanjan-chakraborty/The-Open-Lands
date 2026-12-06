DROP TABLE IF EXISTS kingdom_policy_log;
DROP TABLE IF EXISTS kingdom_policies;
DROP TABLE IF EXISTS tribute_ledger;
ALTER TABLE vassalages DROP COLUMN IF EXISTS suspended;
DROP TABLE IF EXISTS battle_participants;
DROP TABLE IF EXISTS defence_grants;
DROP TABLE IF EXISTS vision_shares;
-- Held refunds are player property: return them to stock before dropping.
UPDATE player_resources r SET amount = r.amount + c.total
    FROM (SELECT player_id, resource, sum(amount) AS total FROM resource_claims GROUP BY 1, 2) c
    WHERE r.player_id = c.player_id AND r.resource = c.resource;
DROP TABLE IF EXISTS resource_claims;
