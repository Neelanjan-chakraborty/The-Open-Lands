-- Population is stored and grows toward the housing cap over time (lazily, in the settle step). Buildings need
-- workers from it. `population_remainder` keeps the fractional growth between settles (millionths of a person).
ALTER TABLE settlements ADD COLUMN population BIGINT;
ALTER TABLE settlements ADD COLUMN population_remainder BIGINT NOT NULL DEFAULT 0;
-- NULL means "not yet tracked": the first settle sets it to the current housing cap, so nobody loses workers.
