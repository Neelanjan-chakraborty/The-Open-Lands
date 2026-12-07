//! Painted art: textured terrain, props, buildings and animated units.
//!
//! The art files are produced by `tools/art/*` (see docs/ART.md). What goes where is decided by the
//! pure, deterministic rules in `tol_core::visual`, so every client draws the same map.

use std::collections::HashMap;

use crate::world::Blockers;
use bevy::{
    asset::RenderAssetUsages,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use serde::Deserialize;
use tol_core::visual;
use tol_model::TerrainType;

pub const HEX_SIZE: f32 = 28.0;
/// Sprite scales below were tuned at a hex radius of 18; scale them with the hex.
const WORLD_SCALE: f32 = HEX_SIZE / 18.0;
/// World units one terrain texture spans before it repeats.
const TEXTURE_SPAN: f32 = HEX_SIZE * 4.0;
/// Texels per world unit in the baked tile images (2 = sharp on a 2x-density phone screen).
const TEXELS_PER_UNIT: f32 = 2.0;
/// Time spent baking tiles per frame (at least one tile), so panning stays smooth while tiles stream in.
const BAKE_BUDGET: std::time::Duration = std::time::Duration::from_millis(6);
/// Distance stand-in for a candidate that cannot influence the blend.
const FAR: f32 = 1.0e6;
/// Beyond nearest + this (noise 2*0.32*HEX plus the softmax tail) a terrain's weight is under 1%.
const CUTOFF: f32 = 0.64 * HEX_SIZE + 0.20 * HEX_SIZE * 4.7;
const UNIT_SCALE: f32 = 0.12 * WORLD_SCALE;
/// World units per metre of a building's footprint (a hex is about 3.2 m across at this scale, a house about 1.5 hexes).
const BUILDING_UNITS_PER_METRE: f32 = 15.0;
/// The player colour palette (until players choose their own): crimson, azure, gold, violet, green, orange, white, slate.
const TEAM_PALETTE: [(f32, f32, f32); 8] = [
    (0.80, 0.14, 0.16),
    (0.16, 0.42, 0.85),
    (0.95, 0.74, 0.16),
    (0.55, 0.25, 0.78),
    (0.15, 0.65, 0.40),
    (0.90, 0.50, 0.10),
    (0.92, 0.92, 0.94),
    (0.25, 0.27, 0.34),
];

#[derive(Deserialize)]
struct TerrainEntry {
    variants: usize,
    rotate: bool,
}

#[derive(Deserialize)]
struct SpriteMeta {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    anchor_x: u32,
    anchor_y: u32,
}

#[derive(Deserialize)]
struct AtlasMeta {
    sprites: HashMap<String, SpriteMeta>,
}

#[derive(Deserialize, Clone)]
pub struct ClipMeta {
    pub frames: u32,
    pub frame_w: u32,
    pub frame_h: u32,
    pub fps: f32,
    pub anchor: [u32; 2],
    pub file: String,
}

#[derive(Deserialize, Clone)]
struct FireMeta {
    frames: u32,
    frame_w: u32,
    frame_h: u32,
    offset: [f32; 2],
    fps: f32,
}

#[derive(Deserialize, Clone)]
struct BuildingMeta {
    /// One state's cell in the atlases, in pixels.
    cell: [f32; 2],
    /// Where the building's centre is inside the cell.
    anchor: [f32; 2],
    footprint_m: f32,
    fire: FireMeta,
}

#[derive(Deserialize)]
struct BuildingManifest {
    px_per_m: f32,
    states: Vec<String>,
    kinds: Vec<String>,
    buildings: HashMap<String, BuildingMeta>,
}

/// The packed art of one building: six states stacked in each layer atlas, plus the burning loop.
struct BuildingArt {
    base: Handle<Image>,
    team: Handle<Image>,
    logo: Handle<Image>,
    fire: Handle<Image>,
    meta: BuildingMeta,
}

#[derive(Deserialize)]
struct ClipIndex {
    walk: HashMap<String, HashMap<String, ClipMeta>>,
    attack: HashMap<String, HashMap<String, ClipMeta>>,
}

/// One sprite cut out of an atlas.
#[derive(Clone)]
pub struct AtlasSprite {
    pub image: Handle<Image>,
    pub rect: Rect,
    /// Feet / base point, in sprite pixels from the top-left.
    pub anchor: Vec2,
}

#[derive(Clone)]
pub struct Clip {
    pub image: Handle<Image>,
    pub meta: ClipMeta,
}

#[derive(Resource, Default)]
pub struct Art {
    terrain: HashMap<&'static str, (Vec<Handle<Image>>, bool)>,
    sprites: HashMap<String, AtlasSprite>, // "trees/oak"
    clips: HashMap<(String, &'static str, String), Clip>, // (unit, walk|attack, front|back)
    /// Soft round shadow (alpha falls off smoothly from the middle), stretched per object.
    shadow: Handle<Image>,
    /// The same soft round shape in white, for the drifting cloud that clears as land is revealed.
    cloud: Handle<Image>,
    buildings: HashMap<String, BuildingArt>,
    building_kinds: Vec<String>,
    building_states: Vec<String>,
    building_px_per_m: f32,
    /// Slab side strips per material (earth, sand, rock, snow), a few variants each.
    edges: HashMap<&'static str, Vec<(Handle<Image>, f32)>>, // (image, width/height)
}

impl Art {
    pub fn load(assets: &AssetServer, images: &mut Assets<Image>) -> Self {
        let mut art = Self {
            shadow: images.add(soft_shadow_image(0)),
            cloud: images.add(soft_shadow_image(255)),
            ..Self::default()
        };

        let manifest: HashMap<String, TerrainEntry> =
            serde_json::from_str(include_str!("../assets/terrain/terrain.json"))
                .expect("terrain.json");
        for (name, entry) in manifest {
            let key: &'static str = Box::leak(name.clone().into_boxed_str());
            let handles = (1..=entry.variants)
                .map(|n| assets.load::<Image>(format!("terrain/{name}_{n}.webp")))
                .collect();
            art.terrain.insert(key, (handles, entry.rotate));
        }

        let edge_manifest: HashMap<String, serde_json::Value> =
            serde_json::from_str(include_str!("../assets/edges/edges.json")).expect("edges.json");
        for (family, entry) in edge_manifest {
            let variants = entry["variants"].as_u64().unwrap_or(1) as usize;
            let height = entry["height"].as_f64().unwrap_or(64.0) as f32;
            let key: &'static str = Box::leak(family.clone().into_boxed_str());
            let list = (1..=variants)
                .map(|n| {
                    (
                        assets.load::<Image>(format!("edges/{family}_{n}.webp")),
                        512.0 / height,
                    )
                })
                .collect();
            art.edges.insert(key, list);
        }

        for (sheet, json) in [
            ("trees", include_str!("../assets/props/trees.json")),
            ("rocks", include_str!("../assets/props/rocks.json")),
            ("plants", include_str!("../assets/props/plants.json")),
            ("rural", include_str!("../assets/props/rural.json")),
            ("animals", include_str!("../assets/props/animals.json")),
        ] {
            let meta: AtlasMeta = serde_json::from_str(json).expect("atlas json");
            let image: Handle<Image> = assets.load(format!("props/{sheet}.webp"));
            for (name, s) in meta.sprites {
                art.sprites.insert(
                    format!("{sheet}/{name}"),
                    AtlasSprite {
                        image: image.clone(),
                        rect: Rect::new(
                            s.x as f32,
                            s.y as f32,
                            (s.x + s.w) as f32,
                            (s.y + s.h) as f32,
                        ),
                        anchor: Vec2::new(s.anchor_x as f32, s.anchor_y as f32),
                    },
                );
            }
        }

        let manifest: BuildingManifest =
            serde_json::from_str(include_str!("../assets/buildings/buildings.json"))
                .expect("buildings.json");
        art.building_px_per_m = manifest.px_per_m;
        art.building_kinds = manifest.kinds;
        art.building_states = manifest.states;
        for (name, meta) in manifest.buildings {
            let layer = |l: &str| assets.load::<Image>(format!("buildings/{name}_{l}.webp"));
            art.buildings.insert(
                name.clone(),
                BuildingArt {
                    base: layer("base"),
                    team: layer("team"),
                    logo: layer("logo"),
                    fire: layer("fire"),
                    meta,
                },
            );
        }

        let index: ClipIndex =
            serde_json::from_str(include_str!("../assets/anim/index.json")).expect("anim index");
        for (kind, units) in [("walk", index.walk), ("attack", index.attack)] {
            for (unit, facings) in units {
                for (facing, meta) in facings {
                    let image = assets.load(format!("anim/{}", meta.file));
                    art.clips
                        .insert((unit.clone(), kind, facing), Clip { image, meta });
                }
            }
        }
        art
    }

    pub fn sprite(&self, name: &str) -> Option<&AtlasSprite> {
        self.sprites.get(name)
    }

    pub fn clip(&self, unit: &str, kind: &'static str, facing: &str) -> Option<&Clip> {
        self.clips
            .get(&(unit.to_string(), kind, facing.to_string()))
    }
}

/// A 64x64 black disc whose alpha falls off smoothly (gaussian-like) from the middle.
fn soft_shadow_image(rgb: u8) -> Image {
    const N: usize = 64;
    let mut data = vec![0u8; N * N * 4];
    for y in 0..N {
        for x in 0..N {
            let (dx, dy) = (
                (x as f32 + 0.5) / N as f32 * 2.0 - 1.0,
                (y as f32 + 0.5) / N as f32 * 2.0 - 1.0,
            );
            let d = (dx * dx + dy * dy).sqrt().min(1.0);
            let falloff = (1.0 - d * d).powi(2); // 1 in the middle, 0 at the rim, smooth
            let o = (y * N + x) * 4;
            data[o..o + 3].fill(rgb);
            data[o + 3] = (falloff * 255.0) as u8;
        }
    }
    Image::new(
        Extent3d {
            width: N as u32,
            height: N as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    )
}

/// Texture name for a terrain (water terrains share one texture).
fn texture_of(terrain: TerrainType) -> &'static str {
    match terrain {
        TerrainType::Plains => "grass",
        TerrainType::Forest => "forest",
        TerrainType::Mountains => "mountain",
        TerrainType::Hills => "hills",
        TerrainType::Desert => "desert",
        TerrainType::River | TerrainType::Lake => "water",
        TerrainType::Swamp => "swamp",
        TerrainType::FertileLand => "farmland",
        TerrainType::CoastalLand => "beach",
    }
}

/// Props that suit a terrain (atlas "sheet/name"), and the expected number per tile.
fn props_of(terrain: TerrainType) -> (&'static [&'static str], f32) {
    match terrain {
        TerrainType::Plains => (
            &[
                "trees/oak",
                "trees/birch",
                "trees/apple_tree",
                "plants/bush",
                "plants/tall_grass",
                "plants/wildflowers",
                "plants/flowering_bush",
            ],
            0.55,
        ),
        TerrainType::Forest => (
            &[
                "trees/oak",
                "trees/broadleaf",
                "trees/pine",
                "trees/birch",
                "trees/maple_autumn",
                "trees/cypress",
            ],
            2.2,
        ),
        TerrainType::Mountains => (
            &[
                "rocks/granite_boulder",
                "rocks/standing_stone",
                "rocks/slab",
                "rocks/rock_pile",
                "rocks/mossy_boulder",
                "rocks/iron_ore",
                "trees/pine",
            ],
            1.3,
        ),
        TerrainType::Hills => (
            &[
                "plants/bush",
                "plants/tall_grass",
                "rocks/mossy_boulder",
                "rocks/pebbles",
                "trees/sapling",
            ],
            1.0,
        ),
        TerrainType::Desert => (
            &["plants/cactus", "plants/desert_shrub", "rocks/sandstone"],
            0.6,
        ),
        TerrainType::River | TerrainType::Lake => (&["plants/reeds", "plants/lily_pads"], 0.3),
        TerrainType::Swamp => (
            &[
                "trees/willow",
                "trees/dead_tree",
                "plants/reeds",
                "plants/mushrooms",
            ],
            1.2,
        ),
        TerrainType::FertileLand => (
            &["plants/wheat_sheaf", "rural/haystack", "rural/fence"],
            0.8,
        ),
        TerrainType::CoastalLand => (&["rocks/pebbles", "trees/palm", "plants/tall_grass"], 0.5),
    }
}

fn prop_scale(name: &str) -> f32 {
    WORLD_SCALE
        * match name.split('/').next() {
            Some("trees") => 0.21,
            Some("rocks") => 0.18,
            Some("plants") => 0.17,
            _ => 0.17,
        }
}

/// One depth order for everything that stands on the map: the lower a thing's base is on screen, the
/// nearer to the camera it is, so units walk in front of or behind trees and buildings correctly.
/// Terrain is at z = 0 and tile overlays at z = 1.
pub fn depth(base_y: f32) -> f32 {
    // The whole map is ~11000 units tall; keep every depth between 4.5 and 10 (above terrain and overlays).
    10.0 - base_y * 0.0005
}

/// Every entity that belongs to a streamed map tile carries this, so the tile can be dropped as a whole.
#[derive(Component)]
pub struct TileOf(pub (i32, i32));

/// Marks a prop with the tile it stands on, so a building can clear its tile.
#[derive(Component)]
pub struct Prop {
    /// Where its base stands and how far its footprint reaches (its collision zone).
    pub pos: Vec2,
    pub radius: f32,
}

/// What to draw for one map tile.
#[derive(Clone)]
pub struct TileSpec {
    pub seed: i64,
    pub q: i32,
    pub r: i32,
    pub terrain: TerrainType,
    /// Where the tile sits in the world.
    pub centre: Vec2,
    /// The six neighbours (axial coordinates, world centre, terrain), so borders can blend.
    pub neighbours: [((i32, i32), Vec2, TerrainType, bool); 6],
}

/// Tiles waiting for their terrain textures to finish loading, then baked into images.
#[derive(Resource, Default)]
pub struct PendingTiles(pub Vec<TileSpec>);

/// Footprint (collision radius) of a building, a little inside its drawn footprint.
pub fn building_radius(art: &Art, kind: i16) -> f32 {
    usize::try_from(kind)
        .ok()
        .and_then(|k| art.building_kinds.get(k))
        .and_then(|name| art.buildings.get(name))
        .map_or(30.0, |b| {
            b.meta.footprint_m * BUILDING_UNITS_PER_METRE * 0.4
        })
}

/// Footprint of a standing or walking unit.
pub const UNIT_RADIUS: f32 = 9.0;

/// Props never stand this close to the middle of their tile, which is where units and buildings go.
const KEEP_OUT: f32 = 0.45 * HEX_SIZE;

/// Place the props of a tile once its ground is there. A prop is skipped when its footprint would touch
/// a building, a unit, the middle of the tile or another prop (collision zones).
fn spawn_props(commands: &mut Commands, art: &Art, tile: &TileSpec, blockers: &mut Blockers) {
    let at = (tile.q, tile.r);
    let (candidates, density) = props_of(tile.terrain);
    for p in visual::props_for_tile(tile.seed, tile.q, tile.r, candidates.len(), density, 3) {
        let key = candidates[p.choice];
        let Some(atlas) = art.sprite(key) else {
            continue;
        };
        let pos = tile.centre + Vec2::new(p.dx, p.dy) * HEX_SIZE;
        let scale = prop_scale(key) * p.scale;
        let radius = atlas.rect.width() * scale * 0.16;
        if pos.distance(tile.centre) < KEEP_OUT || blockers.hits(at, pos, radius) {
            continue;
        }
        blockers.add_prop(at, pos, radius);
        let entity =
            spawn_atlas_sprite(commands, art, atlas, pos, scale, p.mirror, prop_shadow(key));
        let delay = 0.35
            + visual::unit(visual::tile_hash(
                tile.seed,
                tile.q,
                tile.r,
                0xFADE + p.choice as u64,
            )) * 0.6;
        commands
            .entity(entity)
            .insert((Prop { pos, radius }, TileOf(at), Fade::after(delay)));
    }
}

/// Smooth appearance: the thing starts invisible, waits `delay` seconds, then fades in over `FADE_SECS`.
#[derive(Component)]
pub struct Fade {
    age: f32,
}

const FADE_SECS: f32 = 1.1;

impl Fade {
    pub fn after(delay: f32) -> Self {
        Self { age: -delay }
    }
}

/// A shadow follows its owner's fade, scaled to its own strength.
#[derive(Component)]
pub struct ShadowStrength(f32);

/// A drifting patch of mist over freshly revealed land; it thins out and floats away.
#[derive(Component)]
pub struct Cloud {
    age: f32,
    size: f32,
}

const CLOUD_SECS: f32 = 2.6;

type FadeRoot = (
    Entity,
    &'static mut Fade,
    Option<&'static mut Sprite>,
    Option<&'static MeshMaterial2d<ColorMaterial>>,
    Option<&'static Children>,
);

pub fn fade_in(
    time: Res<Time>,
    mut commands: Commands,
    mut roots: Query<FadeRoot, Without<ShadowStrength>>,
    mut shadows: Query<(&ShadowStrength, &mut Sprite)>,
    mut materials: ResMut<Assets<ColorMaterial>>,
) {
    let dt = time.delta_secs();
    for (entity, mut fade, sprite, material, children) in &mut roots {
        fade.age += dt;
        let t = (fade.age / FADE_SECS).clamp(0.0, 1.0);
        let k = t * t * (3.0 - 2.0 * t);
        if let Some(mut sprite) = sprite {
            sprite.color = sprite.color.with_alpha(k);
        }
        if let Some(mut material) = material.and_then(|m| materials.get_mut(&m.0)) {
            material.color = material.color.with_alpha(k);
        }
        for child in children.into_iter().flatten() {
            if let Ok((strength, mut sprite)) = shadows.get_mut(*child) {
                sprite.color = sprite.color.with_alpha(strength.0 * k);
            }
        }
        if t >= 1.0 {
            commands.entity(entity).remove::<Fade>();
        }
    }
}

pub fn drift_clouds(
    time: Res<Time>,
    mut commands: Commands,
    mut clouds: Query<(Entity, &mut Cloud, &mut Sprite, &mut Transform)>,
) {
    let dt = time.delta_secs();
    for (entity, mut cloud, mut sprite, mut transform) in &mut clouds {
        cloud.age += dt;
        let t = (cloud.age / CLOUD_SECS).clamp(0.0, 1.0);
        let k = t * t * (3.0 - 2.0 * t);
        sprite.color = sprite.color.with_alpha(0.92 * (1.0 - k));
        sprite.custom_size = Some(Vec2::splat(cloud.size * (1.0 + 0.45 * k)));
        transform.translation.x += 9.0 * dt;
        transform.translation.y += 4.0 * dt;
        if t >= 1.0 {
            commands.entity(entity).despawn();
        }
    }
}

/// A decoded terrain texture (RGBA8).
struct Tex {
    w: usize,
    h: usize,
    rgba: Vec<u8>,
}

impl Tex {
    fn from_image(image: &Image) -> Option<Self> {
        let size = image.texture_descriptor.size;
        let data = image.data.as_ref()?;
        (data.len() == (size.width * size.height * 4) as usize).then(|| Self {
            w: size.width as usize,
            h: size.height as usize,
            rgba: data.clone(),
        })
    }

    /// Bilinear sample with wrap-around; `u`, `v` in texture widths.
    fn sample(&self, u: f32, v: f32) -> [f32; 3] {
        let x = u.rem_euclid(1.0) * self.w as f32 - 0.5;
        let y = v.rem_euclid(1.0) * self.h as f32 - 0.5;
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let at = |ix: f32, iy: f32| {
            let px = (ix as i64).rem_euclid(self.w as i64) as usize;
            let py = (iy as i64).rem_euclid(self.h as i64) as usize;
            let i = (py * self.w + px) * 4;
            [
                self.rgba[i] as f32,
                self.rgba[i + 1] as f32,
                self.rgba[i + 2] as f32,
            ]
        };
        let (a, b, c, d) = (
            at(x0, y0),
            at(x0 + 1.0, y0),
            at(x0, y0 + 1.0),
            at(x0 + 1.0, y0 + 1.0),
        );
        let mut out = [0.0; 3];
        for k in 0..3 {
            let top = a[k] * (1.0 - fx) + b[k] * fx;
            let bottom = c[k] * (1.0 - fx) + d[k] * fx;
            out[k] = top * (1.0 - fy) + bottom * fy;
        }
        out
    }
}

/// One terrain's colour at a world point. Sampled in WORLD space, so the same terrain is seamless across
/// tile borders, and two variants are mixed by slow noise so it does not visibly repeat.
fn terrain_colour(variants: &[Tex], seed: i64, wx: f32, wy: f32) -> [f32; 3] {
    let (u, v) = (wx / TEXTURE_SPAN, wy / TEXTURE_SPAN);
    let first = variants[0].sample(u, v);
    if variants.len() < 2 {
        return first;
    }
    let second = variants[1].sample(u + 0.37, v + 0.21);
    let t = 0.5
        + 0.5 * visual::value_noise(seed ^ 0x7A11, wx / (3.0 * HEX_SIZE), wy / (3.0 * HEX_SIZE));
    [
        first[0] * (1.0 - t) + second[0] * t,
        first[1] * (1.0 - t) + second[1] * t,
        first[2] * (1.0 - t) + second[2] * t,
    ]
}

fn edge_family(terrain: TerrainType) -> Option<&'static str> {
    match terrain {
        TerrainType::Plains
        | TerrainType::Forest
        | TerrainType::Hills
        | TerrainType::Swamp
        | TerrainType::FertileLand => Some("earth"),
        TerrainType::Desert | TerrainType::CoastalLand => Some("sand"),
        TerrainType::Mountains => Some("rock"),
        TerrainType::River | TerrainType::Lake => None, // water has no slab
    }
}

/// The visible slab side of a land tile: wherever a lower edge (one facing the viewer) borders water or
/// empty space, a strip of the material is skewed along that edge and dropped downward.
fn spawn_slab_edges(
    commands: &mut Commands,
    art: &Art,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<ColorMaterial>,
    tile: &TileSpec,
) {
    let Some(list) = edge_family(tile.terrain).and_then(|f| art.edges.get(f)) else {
        return;
    };
    let thickness = HEX_SIZE * 0.95;
    for (index, (_, centre, _, rendered)) in tile.neighbours.iter().enumerate() {
        let open = !rendered;
        let direction = *centre - tile.centre;
        if !open || direction.y / direction.length().max(1e-3) > -0.3 {
            continue; // not open, or the edge faces away from the viewer
        }
        let angle = direction.y.atan2(direction.x);
        let corner = |a: f32| Vec2::new(a.cos(), a.sin()) * HEX_SIZE;
        let (mut a, mut b) = (
            corner(angle - std::f32::consts::FRAC_PI_6),
            corner(angle + std::f32::consts::FRAC_PI_6),
        );
        if a.x > b.x {
            std::mem::swap(&mut a, &mut b);
        }
        let hash = visual::tile_hash(tile.seed, tile.q, tile.r, 0xED6E + index as u64);
        let (handle, aspect) = &list[(hash % list.len() as u64) as usize];
        let u_span = ((a - b).length() / (thickness * aspect)).min(1.0);
        let u0 = visual::unit(hash >> 7) * (1.0 - u_span);
        let down = Vec2::new(0.0, -thickness);
        let positions = [a, b, b + down, a + down].map(|p| [p.x, p.y, 0.0]);
        let mut mesh = Mesh::new(
            bevy::mesh::PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions.to_vec());
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 0.0, 1.0]; 4]);
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_UV_0,
            vec![[u0, 0.0], [u0 + u_span, 0.0], [u0 + u_span, 1.0], [u0, 1.0]],
        );
        mesh.insert_indices(bevy::mesh::Indices::U32(vec![0, 2, 1, 0, 3, 2]));
        commands.spawn((
            Mesh2d(meshes.add(mesh)),
            MeshMaterial2d(materials.add(ColorMaterial {
                texture: Some(handle.clone()),
                color: Color::srgba(1.0, 1.0, 1.0, 0.0),
                ..default()
            })),
            Transform::from_xyz(tile.centre.x, tile.centre.y, 0.5),
            TileOf((tile.q, tile.r)),
            Fade::after(0.25),
        ));
    }
}

/// Bake every pending tile into its own image once all terrain textures are loaded. Each pixel mixes the
/// tile's own terrain with its neighbours' by a noise-perturbed softmax of distance to the tile centres, so
/// borders fade organically; the same noise is used by both tiles of a border, so there is no seam.
pub fn bake_tiles(
    mut commands: Commands,
    art: Res<Art>,
    mut pending: ResMut<PendingTiles>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
    mut blockers: ResMut<Blockers>,
) {
    if pending.0.is_empty() {
        return;
    }
    let mut textures: HashMap<&'static str, Vec<Tex>> = HashMap::new();
    for (name, (handles, _)) in &art.terrain {
        let decoded: Option<Vec<Tex>> = handles
            .iter()
            .map(|h| images.get(h).and_then(Tex::from_image))
            .collect();
        match decoded {
            Some(list) if !list.is_empty() => {
                textures.insert(*name, list);
            }
            _ => return, // not loaded yet: try again next frame
        }
    }

    let root3 = 3.0_f32.sqrt();
    let radius = HEX_SIZE + 1.5; // overscan: neighbours overlap by a hair, colours match, so no gaps
    let (width, height) = (
        ((root3 * radius + 2.0) * TEXELS_PER_UNIT).ceil() as usize,
        ((2.0 * radius + 2.0) * TEXELS_PER_UNIT).ceil() as usize,
    );
    // A few tiles per frame, so streaming never stalls the game.
    let started = std::time::Instant::now();
    let mut take = 0;
    while !pending.0.is_empty() && (take == 0 || started.elapsed() < BAKE_BUDGET) {
        take += 1;
        let tile = pending.0.remove(0);
        let mut candidates: Vec<((i32, i32), Vec2, &'static str)> =
            vec![((tile.q, tile.r), tile.centre, texture_of(tile.terrain))];
        candidates.extend(
            tile.neighbours
                .iter()
                .map(|(rq, centre, terrain, _)| (*rq, *centre, texture_of(*terrain))),
        );
        let mut data = vec![0u8; width * height * 4];
        for j in 0..height {
            for i in 0..width {
                let lx =
                    (i as f32 + 0.5) / TEXELS_PER_UNIT - width as f32 / (2.0 * TEXELS_PER_UNIT);
                let ly =
                    height as f32 / (2.0 * TEXELS_PER_UNIT) - (j as f32 + 0.5) / TEXELS_PER_UNIT;
                let (ax, ay) = (lx.abs(), ly.abs());
                // Outside the hex stays transparent but keeps the real colour, so GPU filtering across the
                // alpha edge fades the colour instead of darkening it (that showed as thin seams).
                let inside = ax <= radius * root3 / 2.0 && ay + ax / root3 <= radius;
                let (wx, wy) = (tile.centre.x + lx, tile.centre.y + ly);
                // Candidates clearly farther than the nearest centre get no weight, so skip their noise.
                let mut distances = [FAR; 7];
                let mut raw = [0.0_f32; 7];
                for (k, (_, centre, _)) in candidates.iter().enumerate() {
                    raw[k] = (wx - centre.x).hypot(wy - centre.y);
                }
                let nearest = raw.iter().copied().fold(f32::MAX, f32::min);
                for (k, ((cq, cr), _, _)) in candidates.iter().enumerate() {
                    if raw[k] > nearest + CUTOFF {
                        continue;
                    }
                    let wobble = visual::value_noise(
                        tile.seed ^ visual::tile_hash(tile.seed, *cq, *cr, 0xB1E4) as i64,
                        wx / (1.3 * HEX_SIZE),
                        wy / (1.3 * HEX_SIZE),
                    );
                    distances[k] = raw[k] + wobble * 0.32 * HEX_SIZE;
                }
                let weights = visual::blend_weights(distances, 0.20 * HEX_SIZE);
                let mut colour = [0.0_f32; 3];
                let mut used = 0.0;
                for (k, w) in weights.iter().enumerate() {
                    if *w < 0.01 {
                        continue;
                    }
                    let c = terrain_colour(&textures[candidates[k].2], tile.seed, wx, wy);
                    for ch in 0..3 {
                        colour[ch] += c[ch] * w;
                    }
                    used += w;
                }
                let o = (j * width + i) * 4;
                for ch in 0..3 {
                    data[o + ch] = (colour[ch] / used).round().clamp(0.0, 255.0) as u8;
                }
                data[o + 3] = if inside { 255 } else { 0 };
            }
        }
        let image = Image::new(
            Extent3d {
                width: width as u32,
                height: height as u32,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            data,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::RENDER_WORLD,
        );
        let mut sprite = Sprite::from_image(images.add(image));
        sprite.custom_size = Some(Vec2::new(width as f32, height as f32) / TEXELS_PER_UNIT);
        sprite.color = sprite.color.with_alpha(0.0);
        commands.spawn((
            sprite,
            Transform::from_xyz(tile.centre.x, tile.centre.y, 0.0),
            TileOf((tile.q, tile.r)),
            Fade::after(0.25),
        ));
        // Mist lying over the new land; it drifts off while the land fades in beneath it.
        let mut mist = Sprite::from_image(art.cloud.clone());
        let size = HEX_SIZE * 3.6;
        mist.custom_size = Some(Vec2::splat(size));
        mist.color = Color::srgba(0.86, 0.90, 0.95, 0.92);
        commands.spawn((
            mist,
            Cloud { age: 0.0, size },
            Transform::from_xyz(tile.centre.x, tile.centre.y, 60.0),
            TileOf((tile.q, tile.r)),
        ));
        spawn_props(&mut commands, &art, &tile, &mut blockers);
        spawn_slab_edges(&mut commands, &art, &mut meshes, &mut materials, &tile);
    }
    if std::env::var_os("TOL_PROFILE").is_some() {
        eprintln!("bake {take} tiles: {:?}", started.elapsed());
    }
}

/// Depth (z) of the shadow layer: above the ground, below every standing object.
const SHADOW_Z: f32 = 6.0;

/// A soft shadow under an object whose base is at `pos`, `width` world units wide, cast toward the lower
/// right (light from the upper left). Child of the object so it follows it.
fn add_shadow(
    commands: &mut Commands,
    art: &Art,
    owner: Entity,
    pos: Vec2,
    width: f32,
    strength: f32,
) {
    let mut sprite = Sprite::from_image(art.shadow.clone());
    sprite.custom_size = Some(Vec2::new(width, width * 0.42));
    sprite.color = Color::srgba(0.02, 0.03, 0.04, 0.0);
    let shadow = commands
        .spawn((
            sprite,
            ShadowStrength(strength),
            Transform::from_xyz(width * 0.10, -width * 0.03, SHADOW_Z - depth(pos.y)),
        ))
        .id();
    commands.entity(owner).add_child(shadow);
}

/// Place an atlas sprite so its anchor (base point) sits at `pos`; lower-on-screen draws in front.
pub fn spawn_atlas_sprite(
    commands: &mut Commands,
    art: &Art,
    atlas: &AtlasSprite,
    pos: Vec2,
    scale: f32,
    mirror: bool,
    shadow: Shadow,
) -> Entity {
    let size = atlas.rect.size();
    let mut sprite = Sprite::from_image(atlas.image.clone());
    sprite.rect = Some(atlas.rect);
    sprite.custom_size = Some(size * scale);
    sprite.flip_x = mirror;
    sprite.color = sprite.color.with_alpha(0.0);
    // The anchor is measured from the top-left in sprite px. Bevy's Anchor is the point of the sprite that sits at the
    // entity's position, as -0.5..0.5 from the sprite's centre with y up (the sprite is drawn at -anchor * size).
    let ax = if mirror {
        size.x - atlas.anchor.x
    } else {
        atlas.anchor.x
    };
    let offset = Vec2::new(ax / size.x - 0.5, 0.5 - atlas.anchor.y / size.y);
    let entity = commands
        .spawn((
            sprite,
            bevy::sprite::Anchor(offset),
            Transform::from_xyz(pos.x, pos.y, depth(pos.y)),
            Fade::after(0.0),
        ))
        .id();
    add_shadow(
        commands,
        art,
        entity,
        pos,
        size.x * scale * shadow.width,
        shadow.strength,
    );
    entity
}

/// How big and how dark an object's shadow is: width as a fraction of the sprite's drawn width.
#[derive(Clone, Copy)]
pub struct Shadow {
    pub width: f32,
    pub strength: f32,
}

impl Shadow {
    pub const TREE: Self = Self {
        width: 0.55,
        strength: 0.42,
    };
    pub const ROCK: Self = Self {
        width: 0.85,
        strength: 0.40,
    };
    pub const PLANT: Self = Self {
        width: 0.70,
        strength: 0.30,
    };
}

fn prop_shadow(key: &str) -> Shadow {
    match key.split('/').next() {
        Some("trees") => Shadow::TREE,
        Some("rocks") => Shadow::ROCK,
        _ => Shadow::PLANT,
    }
}

/// Present on an animated sprite that should hold its first frame (an army standing still).
#[derive(Component)]
pub struct Paused;

/// A looping strip animation.
#[derive(Component)]
pub struct Anim {
    pub clip: Clip,
    pub time: f32,
}

pub fn spawn_unit(
    commands: &mut Commands,
    art: &Art,
    unit: &str,
    kind: &'static str,
    facing: &str,
    pos: Vec2,
) -> Option<Entity> {
    let (mirror, facing) = match facing {
        "front_left" => (true, "front"),
        "back_left" => (true, "back"),
        other => (false, other),
    };
    let clip = art.clip(unit, kind, facing)?.clone();
    let m = clip.meta.clone();
    let mut sprite = Sprite::from_image(clip.image.clone());
    sprite.rect = Some(Rect::new(0.0, 0.0, m.frame_w as f32, m.frame_h as f32));
    sprite.custom_size = Some(Vec2::new(m.frame_w as f32, m.frame_h as f32) * UNIT_SCALE);
    sprite.flip_x = mirror;
    sprite.color = sprite.color.with_alpha(0.0);
    let ax = if mirror {
        m.frame_w - m.anchor[0]
    } else {
        m.anchor[0]
    };
    let anchor = bevy::sprite::Anchor(Vec2::new(
        ax as f32 / m.frame_w as f32 - 0.5,
        0.5 - m.anchor[1] as f32 / m.frame_h as f32,
    ));
    let entity = commands
        .spawn((
            sprite,
            anchor,
            Anim { clip, time: 0.0 },
            Transform::from_xyz(pos.x, pos.y, depth(pos.y)),
            Fade::after(0.0),
        ))
        .id();
    add_shadow(
        commands,
        art,
        entity,
        pos,
        m.frame_w as f32 * UNIT_SCALE * 1.1,
        0.75,
    );
    Some(entity)
}

/// The colour a team layer is multiplied by: the layer is shaded grey (about 0.8), so brighten to keep the colour true.
fn team_tint(c: Color) -> Color {
    let l = c.to_linear();
    Color::linear_rgb(l.red * 1.25, l.green * 1.25, l.blue * 1.25)
}

/// One of the player colours (index wraps).
pub fn team_colour(index: usize) -> Color {
    let (r, g, b) = TEAM_PALETTE[index % TEAM_PALETTE.len()];
    Color::srgb(r, g, b)
}

/// Draw a building of `kind` in `state` (foundation, building, built, fire, broken, burnt) standing at `centre`.
/// Layers: the building with its cast shadow, the team layer tinted with `team`, the logo slot, and for a
/// burning building the looping flame, smoke and spark overlay.
pub fn spawn_building(
    commands: &mut Commands,
    art: &Art,
    kind: i16,
    state: &str,
    team: Color,
    centre: Vec2,
) -> Option<Entity> {
    let name = art.building_kinds.get(usize::try_from(kind).ok()?)?;
    let b = art.buildings.get(name)?;
    let row = art
        .building_states
        .iter()
        .position(|s| s == state)
        .or_else(|| art.building_states.iter().position(|s| s == "built"))?;
    let (cw, ch) = (b.meta.cell[0], b.meta.cell[1]);
    let scale = BUILDING_UNITS_PER_METRE / art.building_px_per_m;
    let rect = Rect::new(0.0, row as f32 * ch, cw, (row + 1) as f32 * ch);
    let layer = |image: &Handle<Image>, color: Color| {
        let mut sprite = Sprite::from_image(image.clone());
        sprite.rect = Some(rect);
        sprite.custom_size = Some(Vec2::new(cw, ch) * scale);
        sprite.color = color.with_alpha(0.0);
        sprite
    };
    let anchor = bevy::sprite::Anchor(Vec2::new(
        b.meta.anchor[0] / cw - 0.5,
        0.5 - b.meta.anchor[1] / ch,
    ));
    let root = commands
        .spawn((
            layer(&b.base, Color::WHITE),
            anchor,
            Transform::from_xyz(centre.x, centre.y, depth(centre.y)),
            Fade::after(0.0),
        ))
        .id();
    let team_layer = commands
        .spawn((
            layer(&b.team, team_tint(team)),
            anchor,
            Transform::from_xyz(0.0, 0.0, 0.001),
            Fade::after(0.0),
        ))
        .id();
    let logo_layer = commands
        .spawn((
            layer(&b.logo, team_tint(team)),
            anchor,
            Transform::from_xyz(0.0, 0.0, 0.002),
            Fade::after(0.0),
        ))
        .id();
    commands
        .entity(root)
        .add_children(&[team_layer, logo_layer]);
    if state == "fire" {
        let f = &b.meta.fire;
        let mut sprite = Sprite::from_image(b.fire.clone());
        sprite.rect = Some(Rect::new(0.0, 0.0, f.frame_w as f32, f.frame_h as f32));
        sprite.custom_size = Some(Vec2::new(f.frame_w as f32, f.frame_h as f32) * scale);
        sprite.color = Color::WHITE.with_alpha(0.0);
        // The strip frame sits at `offset` inside the cell; place its middle relative to the building's centre.
        let at = Vec2::new(
            (f.offset[0] + f.frame_w as f32 / 2.0 - b.meta.anchor[0]) * scale,
            -(f.offset[1] + f.frame_h as f32 / 2.0 - b.meta.anchor[1]) * scale,
        );
        let fx = commands
            .spawn((
                sprite,
                Anim {
                    clip: Clip {
                        image: b.fire.clone(),
                        meta: ClipMeta {
                            frames: f.frames,
                            frame_w: f.frame_w,
                            frame_h: f.frame_h,
                            fps: f.fps,
                            anchor: [0, 0],
                            file: String::new(),
                        },
                    },
                    time: 0.0,
                },
                Transform::from_xyz(at.x, at.y, 0.003),
                Fade::after(0.0),
            ))
            .id();
        commands.entity(root).add_child(fx);
    }
    Some(root)
}

/// Advance every strip animation.
pub fn animate(time: Res<Time>, mut query: Query<(&mut Anim, &mut Sprite, Option<&Paused>)>) {
    for (mut anim, mut sprite, paused) in &mut query {
        if paused.is_some() {
            continue;
        }
        anim.time += time.delta_secs();
        let m = &anim.clip.meta;
        let frame = ((anim.time * m.fps) as u32) % m.frames.max(1);
        let x = (frame * m.frame_w) as f32;
        sprite.rect = Some(Rect::new(x, 0.0, x + m.frame_w as f32, m.frame_h as f32));
    }
}
