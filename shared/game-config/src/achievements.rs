//! The achievements and milestones: what is counted, the tiers and what each tier pays.
//!
//! Progress is never stored: the server derives each metric from what the game already records (events, tiles,
//! battles), and stores only which tiers were claimed. A milestone is an achievement with one tier.

use serde::{Deserialize, Serialize};

use crate::ResourceCost;

/// What an achievement counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Metric {
    Harvests,
    BuildingsBuilt,
    /// Tiles owned now.
    TilesOwned,
    TroopsTrained,
    BattlesWon,
    SettlementLevel,
    /// 1 once the player has chosen a name.
    NameChosen,
    /// 1 once the walkthrough is finished.
    TutorialDone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Milestone,
    Achievement,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tier {
    pub threshold: i64,
    pub reward: ResourceCost,
    /// A title the player may wear once this tier is claimed.
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AchievementDef {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: Category,
    pub metric: Metric,
    pub tiers: Vec<Tier>,
}

fn cost(food: i64, wood: i64, stone: i64, gold: i64) -> ResourceCost {
    ResourceCost {
        food,
        wood,
        stone,
        gold,
    }
}

fn tier(threshold: i64, reward: ResourceCost, title: Option<&str>) -> Tier {
    Tier {
        threshold,
        reward,
        title: title.map(ToOwned::to_owned),
    }
}

fn def(
    id: &str,
    name: &str,
    description: &str,
    category: Category,
    metric: Metric,
    tiers: Vec<Tier>,
) -> AchievementDef {
    AchievementDef {
        id: id.to_owned(),
        name: name.to_owned(),
        description: description.to_owned(),
        category,
        metric,
        tiers,
    }
}

/// Every achievement and milestone of the game.
#[must_use]
pub fn catalogue() -> Vec<AchievementDef> {
    use Category::{Achievement, Milestone};
    vec![
        def(
            "tutorial",
            "Settler",
            "Finish the walkthrough.",
            Milestone,
            Metric::TutorialDone,
            vec![tier(1, cost(150, 150, 60, 100), Some("Settler"))],
        ),
        def(
            "named",
            "A name of your own",
            "Choose your name.",
            Milestone,
            Metric::NameChosen,
            vec![tier(1, cost(0, 0, 0, 100), None)],
        ),
        def(
            "first_harvest",
            "First harvest",
            "Bring home your first load.",
            Milestone,
            Metric::Harvests,
            vec![tier(1, cost(30, 30, 0, 0), None)],
        ),
        def(
            "first_building",
            "First building",
            "Finish your first building.",
            Milestone,
            Metric::BuildingsBuilt,
            vec![tier(1, cost(0, 60, 30, 0), None)],
        ),
        def(
            "first_army",
            "First squad",
            "Train your first troops.",
            Milestone,
            Metric::TroopsTrained,
            vec![tier(1, cost(40, 0, 0, 40), None)],
        ),
        def(
            "first_victory",
            "First victory",
            "Win a battle.",
            Milestone,
            Metric::BattlesWon,
            vec![tier(1, cost(0, 0, 0, 150), None)],
        ),
        def(
            "harvester",
            "Harvester",
            "Bring in loads of wood, stone, gold and food.",
            Achievement,
            Metric::Harvests,
            vec![
                tier(10, cost(40, 40, 20, 0), None),
                tier(50, cost(100, 100, 60, 20), Some("Gatherer")),
                tier(200, cost(250, 250, 150, 60), None),
                tier(1000, cost(600, 600, 400, 200), Some("Provider")),
            ],
        ),
        def(
            "builder",
            "Builder",
            "Finish buildings.",
            Achievement,
            Metric::BuildingsBuilt,
            vec![
                tier(3, cost(0, 80, 40, 0), None),
                tier(10, cost(0, 200, 120, 40), Some("Builder")),
                tier(25, cost(0, 450, 300, 100), None),
                tier(60, cost(0, 1000, 700, 250), Some("Master Builder")),
            ],
        ),
        def(
            "landholder",
            "Landholder",
            "Own more land.",
            Achievement,
            Metric::TilesOwned,
            vec![
                tier(12, cost(0, 0, 0, 60), None),
                tier(30, cost(0, 0, 0, 150), Some("Landholder")),
                tier(80, cost(0, 0, 0, 400), None),
                tier(200, cost(0, 0, 0, 900), Some("Lord of the Lands")),
            ],
        ),
        def(
            "commander",
            "Commander",
            "Train troops.",
            Achievement,
            Metric::TroopsTrained,
            vec![
                tier(10, cost(60, 0, 0, 40), None),
                tier(50, cost(150, 0, 0, 120), Some("Captain")),
                tier(200, cost(400, 0, 0, 300), None),
                tier(1000, cost(1000, 0, 0, 800), Some("Warlord")),
            ],
        ),
        def(
            "conqueror",
            "Conqueror",
            "Win battles.",
            Achievement,
            Metric::BattlesWon,
            vec![
                tier(1, cost(0, 0, 0, 100), None),
                tier(5, cost(0, 0, 0, 250), Some("Skirmisher")),
                tier(20, cost(0, 0, 0, 700), None),
                tier(60, cost(0, 0, 0, 1800), Some("Conqueror")),
            ],
        ),
        def(
            "town_hall",
            "Growing town",
            "Raise your town hall.",
            Achievement,
            Metric::SettlementLevel,
            vec![
                tier(2, cost(100, 200, 100, 50), None),
                tier(3, cost(200, 400, 250, 120), None),
                tier(4, cost(400, 800, 500, 300), Some("Mayor")),
                tier(5, cost(800, 1500, 1000, 700), Some("Steward of the Realm")),
            ],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_tiers_climb() {
        let all = catalogue();
        let mut ids: Vec<&str> = all.iter().map(|a| a.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), all.len());
        for a in &all {
            assert!(!a.tiers.is_empty());
            assert!(
                a.tiers.windows(2).all(|w| w[0].threshold < w[1].threshold),
                "{} tiers must climb",
                a.id
            );
            assert!(a.tiers.iter().all(|t| t.threshold > 0));
        }
    }
}
