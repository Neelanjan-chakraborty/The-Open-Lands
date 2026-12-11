//! Training batches: one central queue per player, run one batch at a time.
//!
//! A batch is `batch_size` troops of one kind, trained in the player's best
//! building of that kind. Batches never overlap: each starts when the one
//! before it ends (or now, if the queue is idle).

use chrono::{DateTime, TimeDelta, Utc};
use tol_config::MilitaryConfig;
use tol_model::UnitKind;

/// Seconds one batch of `kind` takes in a building of `building_level`.
#[must_use]
pub fn batch_seconds(config: &MilitaryConfig, kind: UnitKind, building_level: i32) -> i64 {
    let per_unit = config
        .unit(kind)
        .map_or(0, |def| def.train_seconds_per_unit);
    let base = per_unit * i64::from(config.batch_size);
    let speedup =
        (config.training_level_speedup_percent * i64::from(building_level.max(1) - 1)).clamp(0, 75);
    base * (100 - speedup) / 100
}

/// Start and end of `count` batches of `seconds` each, queued behind `tail`
/// (when the last queued batch ends) or starting at `now`.
#[must_use]
pub fn schedule(
    tail: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    seconds: i64,
    count: i32,
) -> Vec<(DateTime<Utc>, DateTime<Utc>)> {
    let mut start = tail.filter(|at| *at > now).unwrap_or(now);
    (0..count.max(0))
        .map(|_| {
            let end = start + TimeDelta::seconds(seconds.max(0));
            let slot = (start, end);
            start = end;
            slot
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn higher_levels_train_faster() {
        let config = MilitaryConfig::default();
        let one = batch_seconds(&config, UnitKind::Spearman, 1);
        let three = batch_seconds(&config, UnitKind::Spearman, 3);
        assert_eq!(one, 12 * 5);
        assert_eq!(three, one * 80 / 100);
        assert!(batch_seconds(&config, UnitKind::Spearman, 50) >= one / 4);
    }

    #[test]
    fn batches_run_back_to_back_behind_the_tail() {
        let now = DateTime::<Utc>::from_timestamp(1_000, 0).unwrap();
        let tail = now + TimeDelta::seconds(30);
        let slots = schedule(Some(tail), now, 60, 2);
        assert_eq!(slots[0], (tail, tail + TimeDelta::seconds(60)));
        assert_eq!(slots[1].0, slots[0].1);
        let idle = schedule(Some(now - TimeDelta::seconds(5)), now, 60, 1);
        assert_eq!(idle[0].0, now);
    }
}
