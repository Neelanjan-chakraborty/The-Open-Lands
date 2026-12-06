//! Deterministic combat resolution.
//!
//! A battle is a pure function of its [`BattleInput`]. The server stores the
//! input with every report, so any result can be replayed exactly.

use tol_config::MilitaryConfig;
use tol_model::{AxialCoord, TerrainType, Troops, UnitKind};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BattleInput {
    pub attacker: Troops,
    pub defender: Troops,
    /// Free defenders that fight but are never lost (settlement militia).
    pub militia: Troops,
    pub terrain_defense_percent: i64,
    pub fortification_percent: i64,
    pub seed: u64,
    pub variance_percent: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BattleOutcome {
    pub attacker_strength: i64,
    pub defender_strength: i64,
    pub attacker_wins: bool,
    pub attacker_loss_percent: i64,
    pub defender_loss_percent: i64,
}

/// Defensive bonus from the ground the defender stands on.
#[must_use]
pub const fn terrain_defense_percent(terrain: TerrainType) -> i64 {
    match terrain {
        TerrainType::Mountains => 35,
        TerrainType::Hills => 20,
        TerrainType::Forest => 15,
        TerrainType::Swamp => 5,
        _ => 0,
    }
}

/// Movement cost multiplier in percent; `None` means impassable.
#[must_use]
pub const fn movement_cost_percent(terrain: TerrainType) -> Option<i64> {
    match terrain {
        TerrainType::River | TerrainType::Lake => None,
        TerrainType::Plains | TerrainType::FertileLand | TerrainType::CoastalLand => Some(100),
        TerrainType::Desert => Some(130),
        TerrainType::Forest | TerrainType::Hills => Some(150),
        TerrainType::Swamp => Some(200),
        TerrainType::Mountains => Some(250),
    }
}

/// SplitMix64: a small, well-distributed, platform-independent generator.
#[must_use]
pub const fn splitmix64(mut state: u64) -> u64 {
    state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Seed derived only from stored facts: world seed, attacking army, tile, and
/// the arrival instant in milliseconds.
#[must_use]
pub fn battle_seed(
    world_seed: i64,
    attacker_army: Uuid,
    coord: AxialCoord,
    arrival_ms: i64,
) -> u64 {
    let mut state = splitmix64(world_seed.cast_unsigned());
    for chunk in attacker_army.as_bytes().chunks(8) {
        let mut word = [0_u8; 8];
        word[..chunk.len()].copy_from_slice(chunk);
        state = splitmix64(state ^ u64::from_le_bytes(word));
    }
    state = splitmix64(state ^ i64::from(coord.q).cast_unsigned());
    state = splitmix64(state ^ i64::from(coord.r).cast_unsigned());
    splitmix64(state ^ arrival_ms.cast_unsigned())
}

fn attack_power(config: &MilitaryConfig, troops: &Troops) -> i64 {
    UnitKind::ALL
        .iter()
        .map(|kind| {
            config
                .unit(*kind)
                .map_or(0, |def| def.attack * i64::from(troops.get(*kind)))
        })
        .sum()
}

fn defense_power(config: &MilitaryConfig, troops: &Troops) -> i64 {
    UnitKind::ALL
        .iter()
        .map(|kind| {
            config
                .unit(*kind)
                .map_or(0, |def| def.defense * i64::from(troops.get(*kind)))
        })
        .sum()
}

fn variance(roll: u64, percent: i64) -> i64 {
    let span = u64::try_from(percent.max(0) * 2 + 1).unwrap_or(1);
    100 + i64::try_from(roll % span).unwrap_or(0) - percent.max(0)
}

#[must_use]
pub fn resolve(config: &MilitaryConfig, input: &BattleInput) -> BattleOutcome {
    let first = splitmix64(input.seed);
    let second = splitmix64(first);

    let attack =
        attack_power(config, &input.attacker) * variance(first, input.variance_percent) / 100;
    let defenders = input.defender.plus(&input.militia);
    let defense = defense_power(config, &defenders)
        * (100 + input.terrain_defense_percent + input.fortification_percent)
        / 100
        * variance(second, input.variance_percent)
        / 100;

    let attacker_wins = attack > defense;
    let (winner, loser) = if attacker_wins {
        (attack, defense)
    } else {
        (defense, attack)
    };
    let ratio = if winner == 0 { 0 } else { loser * 100 / winner };
    let winner_loss = (ratio * ratio / 100).min(90);

    let (attacker_loss_percent, defender_loss_percent) = if attacker_wins {
        (winner_loss, 100)
    } else {
        (100, winner_loss)
    };

    BattleOutcome {
        attacker_strength: attack,
        defender_strength: defense,
        attacker_wins,
        attacker_loss_percent,
        defender_loss_percent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(attacker: Troops, defender: Troops) -> BattleInput {
        BattleInput {
            attacker,
            defender,
            militia: Troops::default(),
            terrain_defense_percent: 0,
            fortification_percent: 0,
            seed: 7,
            variance_percent: 0,
        }
    }

    #[test]
    fn identical_inputs_give_identical_outcomes() {
        let config = MilitaryConfig::default();
        let mut battle = input(Troops::new(10, 10, 5), Troops::new(20, 5, 0));
        battle.variance_percent = 10;
        assert_eq!(resolve(&config, &battle), resolve(&config, &battle));
    }

    #[test]
    fn stronger_attacker_wins_and_loser_is_wiped() {
        let config = MilitaryConfig::default();
        let outcome = resolve(&config, &input(Troops::new(0, 50, 0), Troops::new(5, 0, 0)));
        assert!(outcome.attacker_wins);
        assert_eq!(outcome.defender_loss_percent, 100);
        assert!(outcome.attacker_loss_percent < 10);
    }

    #[test]
    fn ties_and_empty_attackers_favour_the_defender() {
        let config = MilitaryConfig::default();
        let outcome = resolve(&config, &input(Troops::default(), Troops::default()));
        assert!(!outcome.attacker_wins);
        assert_eq!(outcome.attacker_loss_percent, 100);
        assert_eq!(outcome.defender_loss_percent, 0);
    }

    #[test]
    fn terrain_and_fortification_help_the_defender() {
        let config = MilitaryConfig::default();
        let open = input(Troops::new(0, 20, 0), Troops::new(20, 0, 0));
        let mut dug_in = open.clone();
        dug_in.terrain_defense_percent = 35;
        dug_in.fortification_percent = 60;
        assert!(
            resolve(&config, &dug_in).defender_strength > resolve(&config, &open).defender_strength
        );
    }

    #[test]
    fn militia_defends_but_variance_stays_bounded() {
        let config = MilitaryConfig::default();
        let mut battle = input(Troops::new(0, 4, 0), Troops::default());
        battle.militia = Troops::new(8, 0, 0);
        assert!(!resolve(&config, &battle).attacker_wins);

        for seed in 0..200 {
            assert!((90..=110).contains(&variance(splitmix64(seed), 10)));
        }
    }

    #[test]
    fn seeds_depend_on_every_input() {
        let army = Uuid::from_u128(1);
        let base = battle_seed(42, army, AxialCoord::new(1, 2), 1_000);
        assert_eq!(base, battle_seed(42, army, AxialCoord::new(1, 2), 1_000));
        assert_ne!(base, battle_seed(43, army, AxialCoord::new(1, 2), 1_000));
        assert_ne!(
            base,
            battle_seed(42, Uuid::from_u128(2), AxialCoord::new(1, 2), 1_000)
        );
        assert_ne!(base, battle_seed(42, army, AxialCoord::new(2, 1), 1_000));
        assert_ne!(base, battle_seed(42, army, AxialCoord::new(1, 2), 1_001));
    }

    #[test]
    fn water_blocks_movement_and_mountains_slow_it() {
        assert_eq!(movement_cost_percent(TerrainType::Lake), None);
        assert!(
            movement_cost_percent(TerrainType::Mountains)
                > movement_cost_percent(TerrainType::Plains)
        );
    }
}
