//! Territorial state machines and pure conquest rules.
//!
//! Every ownership change in the world passes through these transition tables
//! on the server; a client can only express intents.

use chrono::{DateTime, TimeDelta, Utc};
use tol_config::TerritoryConfig;
use tol_model::{ProvinceStatus, SiegeStatus};

/// Is `from -> to` a legal province transition?
#[must_use]
pub const fn province_transition_allowed(from: ProvinceStatus, to: ProvinceStatus) -> bool {
    use ProvinceStatus::{
        Abandoned, Captured, Claimed, Contested, Explored, Liberated, Occupied, Settled, Unclaimed,
        UnderSiege,
    };
    matches!(
        (from, to),
        (Unclaimed, Explored | Claimed | Settled)
            | (Explored, Claimed | Settled)
            | (Claimed, Settled | Contested | UnderSiege | Abandoned)
            | (Settled, Contested | UnderSiege | Abandoned)
            | (Contested, Claimed | Settled | UnderSiege | Abandoned)
            | (
                UnderSiege,
                Occupied | Liberated | Claimed | Settled | Contested
            )
            | (Occupied, Captured | Liberated | Claimed | Settled)
            | (
                Captured,
                Claimed | Settled | Contested | UnderSiege | Abandoned
            )
            | (
                Liberated,
                Claimed | Settled | Contested | UnderSiege | Abandoned
            )
            | (Abandoned, Explored | Claimed | Settled)
    )
}

/// Is `from -> to` a legal siege transition?
#[must_use]
pub const fn siege_transition_allowed(from: SiegeStatus, to: SiegeStatus) -> bool {
    use SiegeStatus::{Captured, Liberated, Lifted, Occupied, Relieved, Siege};
    matches!(
        (from, to),
        (Siege, Occupied | Lifted) | (Occupied, Captured | Relieved | Liberated | Lifted)
    )
}

#[must_use]
pub const fn siege_is_active(status: SiegeStatus) -> bool {
    matches!(status, SiegeStatus::Siege | SiegeStatus::Occupied)
}

/// Pressure remaining after decay: it resets when the last winning attack is
/// older than the decay window, so scattered raids never add up.
#[must_use]
pub fn decayed_pressure(
    pressure: i32,
    last_pressure_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    decay_seconds: i64,
) -> i32 {
    match last_pressure_at {
        Some(last) if now - last <= TimeDelta::seconds(decay_seconds) => pressure,
        _ => 0,
    }
}

/// Pressure needed to begin an occupation. A war-exhausted defender is harder
/// to push over, a modifier and never immunity.
#[must_use]
pub fn required_pressure(config: &TerritoryConfig, exhaustion: i32) -> i32 {
    let extra = (exhaustion.max(0) / config.exhaustion_per_extra_pressure.max(1))
        .min(config.max_extra_pressure);
    config.pressure_threshold + extra
}

/// When an occupation that starts at `now` ends.
#[must_use]
pub fn occupation_end(
    config: &TerritoryConfig,
    now: DateTime<Utc>,
    homeland: bool,
) -> DateTime<Utc> {
    let hours = if homeland {
        config.homeland_occupation_hours
    } else {
        config.occupation_hours
    };
    now + TimeDelta::hours(hours)
}

/// Exhaustion after `elapsed_hours` of recovery.
#[must_use]
pub fn decayed_exhaustion(config: &TerritoryConfig, exhaustion: i32, elapsed_hours: i64) -> i32 {
    let drop = i64::from(config.exhaustion_decay_per_hour) * elapsed_hours.max(0);
    i32::try_from((i64::from(exhaustion) - drop).max(0)).unwrap_or(0)
}

/// Rough army power used by the war fairness guard.
#[must_use]
pub fn army_power(config: &tol_config::MilitaryConfig, troops: &tol_model::Troops) -> i64 {
    tol_model::UnitKind::ALL
        .iter()
        .map(|kind| {
            config.unit(*kind).map_or(0, |def| {
                (def.attack + def.defense) * i64::from(troops.get(*kind))
            })
        })
        .sum()
}

/// May `attacker_power` declare war on `defender_power`? Bullying much weaker
/// players is rejected; very small armies are always allowed to fight.
#[must_use]
pub fn war_is_fair(config: &TerritoryConfig, attacker_power: i64, defender_power: i64) -> bool {
    attacker_power <= config.war_power_ratio_cap * defender_power.max(config.war_power_floor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn province_lifecycle_allows_the_documented_path() {
        use ProvinceStatus::{
            Abandoned, Captured, Claimed, Occupied, Settled, Unclaimed, UnderSiege,
        };
        let path = [
            Unclaimed, Claimed, Settled, UnderSiege, Occupied, Captured, Claimed,
        ];
        for pair in path.windows(2) {
            assert!(province_transition_allowed(pair[0], pair[1]), "{pair:?}");
        }
        assert!(province_transition_allowed(Settled, Abandoned));
    }

    #[test]
    fn illegal_province_jumps_are_rejected() {
        use ProvinceStatus::{Captured, Claimed, Occupied, Unclaimed};
        assert!(
            !province_transition_allowed(Unclaimed, Captured),
            "no capture from nothing"
        );
        assert!(
            !province_transition_allowed(Claimed, Occupied),
            "occupation needs a siege first"
        );
        assert!(!province_transition_allowed(Captured, Captured));
    }

    #[test]
    fn sieges_cannot_skip_occupation_or_restart() {
        use SiegeStatus::{Captured, Liberated, Lifted, Occupied, Relieved, Siege};
        assert!(siege_transition_allowed(Siege, Occupied));
        assert!(siege_transition_allowed(Occupied, Captured));
        assert!(siege_transition_allowed(Occupied, Relieved));
        assert!(siege_transition_allowed(Occupied, Liberated));
        assert!(
            !siege_transition_allowed(Siege, Captured),
            "capture needs occupation"
        );
        assert!(!siege_transition_allowed(Captured, Siege));
        assert!(!siege_transition_allowed(Liberated, Occupied));
        assert!(siege_transition_allowed(Siege, Lifted));
        assert!(siege_is_active(Siege) && siege_is_active(Occupied) && !siege_is_active(Captured));
    }

    #[test]
    fn pressure_decays_and_exhaustion_raises_the_bar() {
        let config = TerritoryConfig::default();
        let now = Utc::now();
        assert_eq!(
            decayed_pressure(2, Some(now - TimeDelta::hours(2)), now, 86_400),
            2
        );
        assert_eq!(
            decayed_pressure(2, Some(now - TimeDelta::hours(30)), now, 86_400),
            0
        );
        assert_eq!(decayed_pressure(2, None, now, 86_400), 0);
        assert_eq!(required_pressure(&config, 0), 3);
        assert_eq!(required_pressure(&config, 85), 5);
        assert_eq!(
            required_pressure(&config, 10_000),
            5,
            "capped, never immunity"
        );
    }

    #[test]
    fn homelands_are_occupied_for_less_time_and_exhaustion_fades() {
        let config = TerritoryConfig::default();
        let now = Utc::now();
        assert!(occupation_end(&config, now, true) < occupation_end(&config, now, false));
        assert_eq!(decayed_exhaustion(&config, 10, 3), 4);
        assert_eq!(decayed_exhaustion(&config, 10, 100), 0);
    }

    #[test]
    fn the_fairness_guard_blocks_bullying_but_not_small_fights() {
        let config = TerritoryConfig::default();
        assert!(
            war_is_fair(&config, 700, 100),
            "small armies may always fight"
        );
        assert!(!war_is_fair(&config, 10_000, 500));
        assert!(war_is_fair(&config, 2_000, 500));
    }
}
