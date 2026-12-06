ALTER TABLE buildings DROP COLUMN captured_at, DROP COLUMN captured_from, DROP COLUMN condition,
    DROP COLUMN culture, DROP COLUMN builder_player_id;
DROP TABLE IF EXISTS sieges;
