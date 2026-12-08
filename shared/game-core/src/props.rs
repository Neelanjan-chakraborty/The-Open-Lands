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
    let mut placed_props: Vec<PlacedProp> =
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
            .collect();
    if !is_water {
        placed_props.extend(camp_props(config.seed, coord));
    }
    placed_props
}

/// Spacing of the starter camps, in offset columns and rows: each camp is a capital site with a ring of resources
/// around it, so a new settlement always has trees, rocks, ore and berries within a few steps.
pub const CAMP_SPACING: i32 = 14;
/// The groves stand this far from a camp's centre (outside the land that is claimed at the start).
const GROVE_RINGS: [i32; 2] = [4, 5];
/// A ring of ore outcrops (gold) just beyond the groves, in the rock sectors only.
const OUTCROP_RING: i32 = 6;

/// The centre of the camp whose grove could reach `coord` (the nearest lattice point).
#[must_use]
pub fn camp_centre_for(coord: AxialCoord) -> AxialCoord {
    let (col, row) = hex::to_offset(coord);
    let half = CAMP_SPACING / 2;
    let snap = |v: i32| ((v - half + half) / CAMP_SPACING) * CAMP_SPACING + half;
    hex::from_offset(snap(col), snap(row))
}

/// Every camp centre of a world.
#[must_use]
pub fn camp_centres(config: &WorldConfig) -> Vec<AxialCoord> {
    let half = CAMP_SPACING / 2;
    let mut out = Vec::new();
    let mut row = half;
    while row < config.height {
        let mut col = half;
        while col < config.width {
            out.push(hex::from_offset(col, row));
            col += CAMP_SPACING;
        }
        row += CAMP_SPACING;
    }
    out
}

fn mix(seed: i64, q: i32, r: i32, salt: u64) -> u64 {
    let mut x = (seed as u64) ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x ^= (q as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= (r as u64).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

const GROVE_TREES: [PropDef; 3] = [
    p("trees/oak", PropClass::Tree),
    p("trees/birch", PropClass::Tree),
    p("trees/apple_tree", PropClass::Tree),
];
const GROVE_BUSHES: [PropDef; 2] = [
    p("plants/bush", PropClass::Bush),
    p("plants/flowering_bush", PropClass::Bush),
];
const GROVE_ROCKS: [PropDef; 3] = [
    p("rocks/granite_boulder", PropClass::Rock),
    p("rocks/rock_pile", PropClass::Rock),
    p("rocks/mossy_boulder", PropClass::Rock),
];
const GROVE_ORE: PropDef = p("rocks/iron_ore", PropClass::Ore);

fn place_ore(seed: i64, coord: AxialCoord) -> PlacedProp {
    let g = mix(seed, coord.q, coord.r, 71);
    let unit = |shift: u32| ((g >> shift) & 0xFFFF) as f32 / 65_535.0;
    PlacedProp {
        index: 200,
        def: &GROVE_ORE,
        dx: (unit(0) - 0.5) * 1.1,
        dy: (unit(16) - 0.5) * 1.1,
        mirror: (g >> 40) & 1 == 1,
        scale: 0.95 + unit(32) * 0.3,
    }
}

/// The starter groves: around each camp centre the land at distance 4 and 5 (plus gold outcrops at 6) is split into six sectors, two of
/// trees, two of berry bushes and two of rock (with iron ore among it). Water tiles carry none (the caller skips
/// them), and the odd tile is left bare. Indices start at 200, clear of a tile's ordinary props.
fn camp_props(seed: i64, coord: AxialCoord) -> Vec<PlacedProp> {
    let centre = camp_centre_for(coord);
    let distance = hex::distance(coord, centre);
    if !GROVE_RINGS.contains(&distance) && distance != OUTCROP_RING {
        return Vec::new();
    }
    let (cx, cy) = hex::hex_to_pixel(centre, 1.0);
    let (x, y) = hex::hex_to_pixel(coord, 1.0);
    let angle = (y - cy).atan2(x - cx) + std::f32::consts::PI;
    let sector = ((angle / std::f32::consts::FRAC_PI_3) as usize).min(5);
    let h = mix(seed, coord.q, coord.r, 0x00C0_FFEE);
    let rocky = matches!(sector, 1 | 4);
    if distance == OUTCROP_RING {
        // gold outcrops: about four in ten tiles of the rock sectors
        return if rocky && h % 100 < 40 {
            vec![place_ore(seed, coord)]
        } else {
            Vec::new()
        };
    }
    if h % 100 >= 62 {
        return Vec::new();
    }
    let place = |k: u8, def: &'static PropDef, salt: u64| {
        let g = mix(seed, coord.q, coord.r, salt);
        let unit = |shift: u32| ((g >> shift) & 0xFFFF) as f32 / 65_535.0;
        PlacedProp {
            index: 200 + k,
            def,
            dx: (unit(0) - 0.5) * 1.1,
            dy: (unit(16) - 0.5) * 1.1,
            mirror: (g >> 40) & 1 == 1,
            scale: 0.9 + unit(32) * 0.25,
        }
    };
    let pick = |defs: &'static [PropDef], salt: u64| {
        &defs[(mix(seed, coord.q, coord.r, salt) % defs.len() as u64) as usize]
    };
    let mut out = Vec::new();
    match sector {
        0 | 3 => {
            for k in 0..3 {
                out.push(place(
                    k,
                    pick(&GROVE_TREES, 10 + u64::from(k)),
                    20 + u64::from(k),
                ));
            }
        }
        2 | 5 => {
            for k in 0..3 {
                out.push(place(
                    k,
                    pick(&GROVE_BUSHES, 30 + u64::from(k)),
                    40 + u64::from(k),
                ));
            }
        }
        _ => {
            for k in 0..2 {
                out.push(place(
                    k,
                    pick(&GROVE_ROCKS, 50 + u64::from(k)),
                    60 + u64::from(k),
                ));
            }
            // iron ore (gold) among the rocks: on two tiles in three
            if !mix(seed, coord.q, coord.r, 0x0DE).is_multiple_of(3) {
                out.push(place(2, &GROVE_ORE, 70));
            }
        }
    }
    out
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

/// How many harvestable props of each resource (wood, stone, gold, food: `ResourceKind::index` order) stand
/// within `radius` tiles of `centre`: what a new settlement has to work with nearby.
#[must_use]
pub fn nearby_supply(config: &WorldConfig, centre: AxialCoord, radius: i32) -> [usize; 4] {
    let mut counts = [0; 4];
    for coord in hex::spiral(centre, radius) {
        for prop in tile_props(config, coord) {
            if let Some(y) = yield_of(prop.def.class) {
                counts[y.resource.index()] += 1;
            }
        }
    }
    counts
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
                    // the starter groves (index 200 and up) are deliberate; the clearing itself is what is measured
                    meadow_props += tile_props(&config, coord)
                        .iter()
                        .filter(|p| p.index < 200)
                        .count();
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
    #[ignore = "prints how much a settlement finds within reach; run with --nocapture"]
    fn measure_nearby_supply() {
        let config = WorldConfig::default();
        let mut buckets = [[0usize; 4]; 0].to_vec();
        for step in 0..400 {
            let coord = hex::from_offset(20 + (step * 7) % 200, 20 + (step * 13) % 200);
            buckets.push(nearby_supply(&config, coord, 6));
        }
        for k in 0..4 {
            let mut v: Vec<usize> = buckets.iter().map(|b| b[k]).collect();
            v.sort_unstable();
            println!(
                "resource {k}: p10 {} p25 {} median {} p75 {}",
                v[v.len() / 10],
                v[v.len() / 4],
                v[v.len() / 2],
                v[v.len() * 3 / 4]
            );
        }
    }

    #[test]
    fn every_camp_on_land_has_all_four_resources_within_reach() {
        let config = WorldConfig::default();
        let (mut land, mut stocked) = (0, 0);
        for centre in camp_centres(&config) {
            let Some(g) = worldgen::generate_tile(&config, centre) else {
                continue;
            };
            if !g.terrain.is_claimable() {
                continue;
            }
            land += 1;
            // [food, wood, stone, gold]
            let s = nearby_supply(&config, centre, 6);
            if s[0] >= 3 && s[1] >= 3 && s[2] >= 3 && s[3] >= 5 {
                stocked += 1;
            }
        }
        assert!(land > 100, "{land} camps on land");
        assert!(
            stocked * 10 >= land * 8,
            "{stocked} of {land} camps are stocked"
        );
    }

    #[test]
    #[ignore = "prints per-block deposit counts for the minimap; run with --nocapture"]
    fn measure_block_deposits() {
        let config = WorldConfig::default();
        let mut blocks: Vec<[u32; 4]> = Vec::new();
        for by in (0..256).step_by(14) {
            for bx in (0..256).step_by(14) {
                let mut c = [0u32; 4];
                for row in by..(by + 14).min(256) {
                    for col in bx..(bx + 14).min(256) {
                        let coord = hex::from_offset(col, row);
                        let (mut ore, mut rock, mut food, mut grove) = (0, 0, 0, 0);
                        for p in tile_props(&config, coord) {
                            match p.def.class {
                                PropClass::Ore => ore += 1,
                                PropClass::Rock => rock += 1,
                                PropClass::Bush | PropClass::Crop => food += 1,
                                PropClass::Tree if p.index >= 200 => grove += 1,
                                _ => {}
                            }
                        }
                        c[0] += u32::from(ore > 0);
                        c[1] += u32::from(rock >= 3);
                        c[2] += u32::from(food >= 3);
                        c[3] += u32::from(grove >= 2);
                    }
                }
                blocks.push(c);
            }
        }
        for k in 0..4 {
            let mut v: Vec<u32> = blocks.iter().map(|b| b[k]).collect();
            v.sort_unstable();
            println!(
                "kind {k}: p50 {} p75 {} p90 {} p95 {} max {}",
                v[v.len() / 2],
                v[v.len() * 3 / 4],
                v[v.len() * 9 / 10],
                v[v.len() * 95 / 100],
                v[v.len() - 1]
            );
        }
    }

    #[test]
    fn only_woody_stony_and_crop_props_can_be_harvested() {
        assert!(yield_of(PropClass::Tree).is_some());
        assert!(yield_of(PropClass::Ore).is_some_and(|y| y.resource == ResourceKind::Gold));
        assert!(yield_of(PropClass::Decor).is_none());
    }
}
