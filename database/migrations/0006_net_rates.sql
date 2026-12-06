-- Army upkeep makes the stored hourly rate a *net* rate, which can be negative.
ALTER TABLE player_resources
    DROP CONSTRAINT player_resources_production_per_hour_check;
