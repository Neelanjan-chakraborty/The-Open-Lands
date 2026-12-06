# Manual rollbacks

sqlx migrations are forward-only. Each script here undoes the matching
migration and must be run in **descending** order, with the API and scheduler
stopped, and after `DELETE FROM _sqlx_migrations WHERE version >= <n>`.
Rolling back discards ownership history recorded by the dropped tables, so
take a backup first.
