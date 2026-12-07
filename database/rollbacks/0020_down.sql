ALTER TABLE users DROP COLUMN IF EXISTS deleted_at;
DROP TABLE IF EXISTS account_links;
DROP TABLE IF EXISTS player_achievements;
DROP INDEX IF EXISTS game_events_player_type_idx;
DROP INDEX IF EXISTS players_name_key_unique;
ALTER TABLE players
    DROP COLUMN IF EXISTS tutorial_step,
    DROP COLUMN IF EXISTS bio,
    DROP COLUMN IF EXISTS avatar,
    DROP COLUMN IF EXISTS title,
    DROP COLUMN IF EXISTS name_changed_at,
    DROP COLUMN IF EXISTS name_set,
    DROP COLUMN IF EXISTS name_key;
