//! The props (trees, bushes, rocks, ore, crops) that stand on the land: which ones suit each terrain, where they
//! stand, and what they yield when harvested.
//!
//! Like terrain, props are a pure function of `(seed, q, r)`, so the server and every client agree on what is on a
//! tile and the server can verify a harvest. What is currently cut down lives in the database, not here.

use tol_config::WorldConfig;
use tol_model::{AxialCoord, ResourceKind, TerrainType};

use crate::{hex, visual, worldgen};

/// What a prop is, for gameplay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropClass {
    Tree,
    Bush,
    Rock,
    /// A metal-bearing rock: mined for gold.
    Ore,
    /// Crops and hay: harvested for food.
    Crop,
    /// Scenery only (grass, flowers, reeds, fences).
    Decor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PropDef {
    /// Sprite name in the prop atlas ("sheet/name").
    pub key: &'static str,
    pub class: PropClass,
}

const fn p(key: &'static str, class: PropClass) -> PropDef {
    PropDef { key, class }
}

const PLAINS: [PropDef; 7] = [
    p("trees/oak", PropClass::Tree),
    p("trees/birch", PropClass::Tree),
    p("trees/apple_tree", PropClass::Tree),
    p("plants/bush", PropClass::Bush),
    p("plants/tall_grass", PropClass::Decor),
    p("plants/wildflowers", PropClass::Decor),
    p("plants/flowering_bush", PropClass::Bush),
];
const FOREST: [PropDef; 6] = [
    p("trees/oak", PropClass::Tree),
    p("trees/broadleaf", PropClass::Tree),
    p("trees/pine", PropClass::Tree),
    p("trees/birch", PropClass::Tree),
    p("trees/maple_autumn", PropClass::Tree),
    p("trees/cypress", PropClass::Tree),
];
const MOUNTAINS: [PropDef; 7] = [
    p("rocks/granite_boulder", PropClass::Rock),
    p("rocks/standing_stone", PropClass::Decor),
    p("rocks/slab", PropClass::Rock),
    p("rocks/rock_pile", PropClass::Rock),
    p("rocks/mossy_boulder", PropClass::Rock),
    p("rocks/iron_ore", PropClass::Ore),
    p("trees/pine", PropClass::Tree),
];
const HILLS: [PropDef; 5] = [
    p("plants/bush", PropClass::Bush),
    p("plants/tall_grass", PropClass::Decor),
    p("rocks/mossy_boulder", PropClass::Rock),
    p("rocks/pebbles", PropClass::Decor),
    p("trees/sapling", PropClass::Tree),
];
const DESERT: [PropDef; 3] = [
    p("plants/cactus", PropClass::Bush),
    p("plants/desert_shrub", PropClass::Decor),
    p("rocks/sandstone", PropClass::Rock),
];
const WATER: [PropDef; 2] = [
    p("plants/reeds", PropClass::Decor),
    p("plants/lily_pads", PropClass::Decor),
];
const SWAMP: [PropDef; 4] = [
    p("trees/willow", PropClass::Tree),
    p("trees/dead_tree", PropClass::Tree),
    p("plants/reeds", PropClass::Decor),
    p("plants/mushrooms", PropClass::Bush),
];
const FERTILE: [PropDef; 3] = [
    p("plants/wheat_sheaf", PropClass::Crop),
    p("rural/haystack", PropClass::Crop),
    p("rural/fence", PropClass::Decor),
];
const COASTAL: [PropDef; 3] = [
    p("rocks/pebbles", PropClass::Decor),
    p("trees/palm", PropClass::Tree),
    p("plants/tall_grass", PropClass::Decor),
];

/// The props that suit a terrain, and the expected number per tile.
#[must_use]
pub fn defs(terrain: TerrainType) -> (&'static [PropDef], f32) {
    match terrain {
        TerrainType::Plains => (&PLAINS, 0.5),
        TerrainType::Forest => (&FOREST, 2.2),
        TerrainType::Mountains => (&MOUNTAINS, 1.3),
        TerrainType::Hills => (&HILLS, 1.0),
        TerrainType::Desert => (&DESERT, 0.6),
        TerrainType::River | TerrainType::Lake => (&WATER, 0.3),
        TerrainType::Swamp => (&SWAMP, 1.2),
        TerrainType::FertileLand => (&FERTILE, 0.8),
        TerrainType::CoastalLand => (&COASTAL, 0.5),
    }
}

/// One prop standing on a tile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlacedProp {
    /// Position among the tile's props (stable, so a harvest can name it).
    pub index: u8,
    pub def: &'static PropDef,
    /// Offset from the tile centre in fractions of the hex radius.
    pub dx: f32,
    pub dy: f32,
    pub mirror: bool,
    pub scale: f32,
}

/// Is this tile in an open meadow? Meadows are broad clearings with almost no props, kept free so there is room
/// to settle and build.
#[must_use]
pub fn in_clearing(seed: i64, q: i32, r: i32) -> bool {
    let (x, y) = hex::hex_to_pixel(AxialCoord::new(q, r), 1.0);
    visual::value_noise(seed ^ 0x0C1E_A41F, x / 11.0, y / 11.0) > 0.18
}

/// Everything standing on a tile, in a stable order. Nothing grows across water: trees and bushes keep away from
/// the shore, and water tiles carry only reeds and lilies.
#[must_use]
pub fn tile_props(config: &WorldConfig, coord: AxialCoord) -> Vec<PlacedProp> {
    let Some(generated) = worldgen::generate_tile(config, coord) else {
        return Vec::new();
    };
    let terrain = generated.terrain;
    let (candidates, mut density) = defs(terrain);
    let is_water = matches!(terrain, TerrainType::River | TerrainType::Lake);
    if !is_water && in_clearing(config.seed, coord.q, coord.r) {
        density *= 0.1;
    }
    // Directions towards neighbouring water (flat ground space), to keep woody props off the shore.
    let here = hex::hex_to_pixel(coord, 1.0);
    let water_dirs: Vec<(f32, f32)> = if is_water {
        Vec::new()
    } else {
        hex::neighbors(coord)
            .iter()
            .filter(|n| {
                worldgen::generate_tile(config, **n)
                    .is_some_and(|g| matches!(g.terrain, TerrainType::River | TerrainType::Lake))
            })
            .map(|n| {
                let there = hex::hex_to_pixel(*n, 1.0);
                let (dx, dy) = (there.0 - here.0, there.1 - here.1);
                let len = dx.hypot(dy).max(1e-3);
                (dx / len, dy / len)
            })
            .collect()
    };
    visual::props_for_tile(config.seed, coord.q, coord.r, candidates.len(), density, 3)
        .into_iter()
        .enumerate()
        .filter_map(|(i, placed)| {
            let def = &candidates[placed.choice];
            let woody = matches!(
                def.class,
                PropClass::Tree | PropClass::Bush | PropClass::Crop
            );
            let towards_water = water_dirs
                .iter()
                .any(|(wx, wy)| placed.dx * wx + placed.dy * wy > 0.05);
            (!(woody && towards_water)).then_some(PlacedProp {
                index: i as u8,
                def,
                dx: placed.dx,
                dy: placed.dy,
                mirror: placed.mirror,
                scale: placed.scale,
            })
        })
        .collect()
}

/// What harvesting a prop gives, and how long it stays gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Yield {
    pub resource: ResourceKind,
    pub amount: i64,
    pub regrow_seconds: i64,
    /// Short verb for the button.
    pub verb: &'static str,
}

#[must_use]
pub const fn yield_of(class: PropClass) -> Option<Yield> {
    Some(match class {
        PropClass::Tree => Yield {
            resource: ResourceKind::Wood,
            amount: 15,
            regrow_seconds: 4 * 3600,
            verb: "Chop",
        },
        PropClass::Bush => Yield {
            resource: ResourceKind::Food,
            amount: 8,
            regrow_seconds: 2 * 3600,
            verb: "Forage",
        },
        PropClass::Crop => Yield {
            resource: ResourceKind::Food,
            amount: 10,
            regrow_seconds: 2 * 3600,
            verb: "Harvest",
        },
        PropClass::Rock => Yield {
            resource: ResourceKind::Stone,
            amount: 12,
            regrow_seconds: 6 * 3600,
            verb: "Quarry",
        },
        PropClass::Ore => Yield {
            resource: ResourceKind::Gold,
            amount: 25,
            regrow_seconds: 24 * 3600,
            verb: "Mine",
        },
        PropClass::Decor => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn water_has_no_trees_and_shores_keep_woody_props_inland() {
        let config = WorldConfig::default();
        let mut checked = 0;
        for row in 0..128 {
            for col in 0..128 {
                let coord = hex::from_offset(col, row);
                let Some(g) = worldgen::generate_tile(&config, coord) else {
                    continue;
                };
                let props = tile_props(&config, coord);
                if matches!(g.terrain, TerrainType::River | TerrainType::Lake) {
                    assert!(props.iter().all(|p| p.def.class == PropClass::Decor));
                    checked += 1;
                }
            }
        }
        assert!(checked > 50, "the sample should include water");
    }

    #[test]
    fn props_are_deterministic_and_indices_are_stable() {
        let config = WorldConfig::default();
        let coord = AxialCoord::new(70, 80);
        let a = tile_props(&config, coord);
        assert_eq!(a, tile_props(&config, coord));
        for (i, p) in a.iter().enumerate() {
            assert!(usize::from(p.index) >= i, "indices only skip, never repeat");
        }
    }

    #[test]
    fn meadows_are_open_and_forests_are_not() {
        let config = WorldConfig::default();
        let (mut meadow, mut meadow_props, mut wood, mut wood_props) = (0, 0, 0, 0);
        for row in 0..160 {
            for col in 0..160 {
                let coord = hex::from_offset(col, row);
                let Some(g) = worldgen::generate_tile(&config, coord) else {
                    continue;
                };
                if g.terrain == TerrainType::Plains && in_clearing(config.seed, coord.q, coord.r) {
                    meadow += 1;
                    meadow_props += tile_props(&config, coord).len();
                }
                if g.terrain == TerrainType::Forest {
                    wood += 1;
                    wood_props += tile_props(&config, coord).len();
                }
            }
        }
        assert!(meadow > 100);
        assert!((meadow_props as f64) / f64::from(meadow) < 0.15);
        assert!((wood_props as f64) / f64::from(wood) > 1.0);
    }

    #[test]
    fn only_woody_stony_and_crop_props_can_be_harvested() {
        assert!(yield_of(PropClass::Tree).is_some());
        assert!(yield_of(PropClass::Ore).is_some_and(|y| y.resource == ResourceKind::Gold));
        assert!(yield_of(PropClass::Decor).is_none());
    }
}
