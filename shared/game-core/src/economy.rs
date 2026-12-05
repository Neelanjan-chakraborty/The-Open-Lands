//! Server-authoritative offline resource accrual.
//!
//! Production is a pure function of a stored amount, capacity, hourly rate, and
//! elapsed server time. This makes it safe to apply lazily on read or inside a
//! transaction after an action; the client never supplies the clock.

use chrono::{DateTime, Utc};
use tol_model::ResourceStock;

/// Accrue whole resource units for `elapsed_seconds`, capped at `capacity`.
///
/// Negative rates, negative elapsed time, and already-full stores are handled
/// without panics. A tiny positive elapsed interval may produce zero units.
#[must_use]
pub fn accrue(
    amount: i64,
    capacity: i64,
    production_per_hour: i64,
    elapsed_seconds: i64,
) -> i64 {
    let amount = amount.max(0).min(capacity.max(0));
    if elapsed_seconds <= 0 || production_per_hour <= 0 || amount >= capacity {
        return amount;
    }

    let produced = (i128::from(production_per_hour) * i128::from(elapsed_seconds)) / 3_600;
    amount
        .saturating_add(i64::try_from(produced).unwrap_or(i64::MAX))
        .min(capacity)
}

#[must_use]
pub fn accrue_since(stock: &ResourceStock, last_updated: DateTime<Utc>, now: DateTime<Utc>) -> i64 {
    accrue(
        stock.amount,
        stock.capacity,
        stock.production_per_hour,
        (now - last_updated).num_seconds(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;

    #[test]
    fn no_change_without_elapsed_time() {
        assert_eq!(accrue(10, 100, 60, 0), 10);
        assert_eq!(accrue(10, 100, 60, -100), 10);
    }

    #[test]
    fn accrues_full_hours() {
        assert_eq!(accrue(10, 100, 60, 3_600), 70);
        assert_eq!(accrue(10, 100, 60, 7_200), 100);
    }

    #[test]
    fn caps_at_capacity() {
        assert_eq!(accrue(95, 100, 60, 3_600), 100);
    }

    #[test]
    fn ignores_non_positive_rates() {
        assert_eq!(accrue(10, 100, 0, 3_600), 10);
        assert_eq!(accrue(10, 100, -50, 3_600), 10);
    }

    #[test]
    fn offline_accrual_uses_server_timestamps() {
        let now = Utc::now();
        let stock = ResourceStock::new(5, 1_000, 100);
        let one_day_ago = now - TimeDelta::hours(24);
        assert_eq!(accrue_since(&stock, one_day_ago, now), 2_405);
    }
}
