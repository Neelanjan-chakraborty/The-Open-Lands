-- Player profile, unique names, achievements and linked sign-in accounts.
--
-- `name_key` is the skeleton of the chosen display name (see tol-core::names): look-alike names collapse to the
-- same key, so the UNIQUE index below makes a name claim race-safe. It stays NULL until the player picks a name
-- (new guests start unnamed and are asked after the walkthrough).
ALTER TABLE players
    ADD COLUMN name_key        TEXT,
    ADD COLUMN name_set        BOOLEAN     NOT NULL DEFAULT FALSE,
    ADD COLUMN name_changed_at TIMESTAMPTZ,
    ADD COLUMN title           TEXT,
    ADD COLUMN avatar          SMALLINT    NOT NULL DEFAULT 0 CHECK (avatar >= 0),
    ADD COLUMN bio             TEXT        NOT NULL DEFAULT '' CHECK (char_length(bio) <= 80),
    -- 0 = not started; 100 = the walkthrough is finished
    ADD COLUMN tutorial_step   SMALLINT    NOT NULL DEFAULT 0 CHECK (tutorial_step BETWEEN 0 AND 100);

CREATE UNIQUE INDEX players_name_key_unique ON players (name_key) WHERE name_key IS NOT NULL;

-- Counting a player's events by kind (harvests, completed buildings, ...) for achievement progress.
CREATE INDEX game_events_player_type_idx ON game_events (player_id, event_type);

-- One row per claimed tier; the primary key makes a claim idempotent.
CREATE TABLE player_achievements (
    player_id       UUID        NOT NULL REFERENCES players (id) ON DELETE CASCADE,
    achievement_id  TEXT        NOT NULL,
    tier            SMALLINT    NOT NULL CHECK (tier >= 1),
    claimed_at      TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (player_id, achievement_id, tier)
);

-- Sign-in accounts linked to a user (Google Play Games). One account per provider per user, and one user per
-- provider account.
CREATE TABLE account_links (
    user_id    UUID        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    provider   TEXT        NOT NULL,
    subject    TEXT        NOT NULL,
    linked_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, provider),
    CONSTRAINT account_links_subject_unique UNIQUE (provider, subject)
);

-- Deleting an account anonymizes it instead of removing rows the world still refers to.
ALTER TABLE users ADD COLUMN deleted_at TIMESTAMPTZ;
