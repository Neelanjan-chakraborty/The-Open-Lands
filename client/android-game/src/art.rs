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
/// The ground is seen at a slant: tile positions and the terrain are squashed to this fraction vertically, while
/// standing things (buildings, props, units) keep their painted proportions.
pub const GROUND_Y: f32 = 0.72;
/// Sprite scales below were tuned at a hex radius of 18; scale them with the hex.
const WORLD_SCALE: f32 = HEX_SIZE / 18.0;
const UNIT_SCALE: f32 = 0.12 * WORLD_SCALE;
/// World units per metre of a building's footprint (a hex is about 3.2 m across at this scale, a house about 1.5 hexes).
const BUILDING_UNITS_PER_METRE: f32 = 7.5;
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

#[derive(Deserialize)]
struct WorkerActionMeta {
    frames: u32,
    frame_w: u32,
    frame_h: u32,
    fps: f32,
    anchor: [u32; 2],
}

/// How much bigger than a normal building the town hall is drawn.
pub const TOWNHALL_SCALE: f32 = 1.15;
/// Its collision circle, like `building_radius` for the others.
pub const TOWNHALL_RADIUS: f32 = 26.0;

/// One action of the worker (idle, building, food, woodcutting, mining, fighting, hunting, walk) in one facing, as three
/// layers: the base (the costume's cyan turned neutral), the player-colour layer and the logo slot.
pub struct WorkerClip {
    base: Handle<Image>,
    team: Handle<Image>,
    logo: Handle<Image>,
    /// A thin ring around the silhouette, drawn above everything when the builder is selected.
    outline: Handle<Image>,
    pub meta: ClipMeta,
}

/// The settlement's town hall: one standing sprite (no states), made like the other buildings.
#[derive(Deserialize)]
struct TownhallMeta {
    cell: [f32; 2],
    anchor: [f32; 2],
}

struct TownhallArt {
    base: Handle<Image>,
    team: Handle<Image>,
    logo: Handle<Image>,
    meta: TownhallMeta,
}

#[derive(Clone)]
/// The packed art of one building: six states stacked in each layer atlas, plus the burning loop.
struct BuildingArt {
    base: Handle<Image>,
    team: Handle<Image>,
    logo: Handle<Image>,
    /// The solid silhouette without its shadow, for the selection outline.
    mask: Handle<Image>,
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
    buildings: HashMap<String, BuildingArt>,
    townhall: Option<TownhallArt>,
    worker: HashMap<(String, String), WorkerClip>, // (action, front|back)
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
                    mask: layer("mask"),
                    fire: layer("fire"),
                    meta,
                },
            );
        }
        // The training buildings (codes 7-9) borrow another building's art until their own is modelled.
        for (name, like) in [
            ("barracks", "outpost"),
            ("archery_range", "storehouse"),
            ("stable", "lumberyard"),
        ] {
            if art.building_kinds.iter().any(|k| k == name) {
                continue;
            }
            art.building_kinds.push(name.to_string());
            if let Some(b) = art.buildings.get(like).cloned() {
                art.buildings.insert(name.to_string(), b);
            }
        }

        // The worker's actions (see tools/art/build_worker_actions.py): each is three strips and a meta entry.
        let actions: HashMap<String, WorkerActionMeta> =
            serde_json::from_str(include_str!("../assets/anim/worker_actions.json"))
                .expect("worker_actions.json");
        for (stem, m) in actions {
            let mut parts = stem.trim_start_matches("worker_").rsplitn(2, '_');
            let (Some(facing), Some(action)) = (parts.next(), parts.next()) else {
                continue;
            };
            let layer = |suffix: &str| assets.load::<Image>(format!("anim/{stem}{suffix}.webp"));
            art.worker.insert(
                (action.to_string(), facing.to_string()),
                WorkerClip {
                    base: layer(""),
                    team: layer("_team"),
                    logo: layer("_logo"),
                    outline: layer("_outline"),
                    meta: ClipMeta {
                        frames: m.frames,
                        frame_w: m.frame_w,
                        frame_h: m.frame_h,
                        fps: m.fps,
                        anchor: m.anchor,
                        file: String::new(),
                    },
                },
            );
        }

        art.townhall = Some(TownhallArt {
            base: assets.load("buildings/townhall_base.webp"),
            team: assets.load("buildings/townhall_team.webp"),
            logo: assets.load("buildings/townhall_logo.webp"),
            meta: serde_json::from_str(include_str!("../assets/buildings/townhall.json"))
                .expect("townhall.json"),
        });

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

    /// The terrain texture handles by name.
    pub fn terrain_handles(&self) -> impl Iterator<Item = (&'static str, &Vec<Handle<Image>>)> {
        self.terrain
            .iter()
            .map(|(name, (handles, _))| (*name, handles))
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
pub(crate) fn texture_of(terrain: TerrainType) -> &'static str {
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
    /// Which prop of which tile it is (the server names harvests this way), and what it is.
    pub tile: (i32, i32),
    pub index: u8,
    pub def: &'static tol_core::props::PropDef,
    /// Drawn height in world units (for tap hit tests on the crown).
    pub height: f32,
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
    /// What stands on it (the shared, deterministic prop model).
    pub props: Vec<tol_core::props::PlacedProp>,
    /// The six neighbours (axial coordinates, world centre, terrain), so borders can blend.
    pub neighbours: [((i32, i32), Vec2, TerrainType, bool); 6],
}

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
pub(crate) fn spawn_props(
    commands: &mut Commands,
    art: &Art,
    tile: &TileSpec,
    blockers: &mut Blockers,
    instant: bool,
) {
    let at = (tile.q, tile.r);
    for p in &tile.props {
        let key = p.def.key;
        let Some(atlas) = art.sprite(key) else {
            continue;
        };
        let pos = tile.centre + Vec2::new(p.dx, p.dy * GROUND_Y) * HEX_SIZE;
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
                0xFADE + u64::from(p.index),
            )) * 0.6;
        commands.entity(entity).try_insert((
            Prop {
                pos,
                radius,
                tile: at,
                index: p.index,
                def: p.def,
                height: atlas.rect.height() * scale,
            },
            TileOf(at),
            if instant {
                Fade::instant()
            } else {
                Fade::after(delay)
            },
        ));
    }
}

/// Smooth appearance: the thing starts invisible, waits `delay` seconds, then fades in over `FADE_SECS`.
#[derive(Component)]
pub struct Fade {
    age: f32,
}

pub(crate) const FADE_SECS: f32 = 1.1;

impl Fade {
    pub fn after(delay: f32) -> Self {
        Self { age: -delay }
    }

    /// Already fully visible after the next update (used for things that were on the map before).
    pub fn instant() -> Self {
        Self { age: FADE_SECS }
    }
}

/// A shadow follows its owner's fade, scaled to its own strength.
#[derive(Component)]
pub struct ShadowStrength(f32);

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
            commands.entity(entity).try_remove::<Fade>();
        }
    }
}

/// A decoded terrain texture (RGBA8).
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
pub(crate) fn spawn_slab_edges(
    commands: &mut Commands,
    art: &Art,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<ColorMaterial>,
    tile: &TileSpec,
    instant: bool,
) {
    let Some(list) = edge_family(tile.terrain).and_then(|f| art.edges.get(f)) else {
        return;
    };
    let thickness = HEX_SIZE * 0.95;
    for (index, (_, centre, _, rendered)) in tile.neighbours.iter().enumerate() {
        let open = !rendered;
        // Work in flat ground space (the edge geometry is a flat hex edge), then squash the result.
        let direction = (*centre - tile.centre) / Vec2::new(1.0, GROUND_Y);
        if !open || direction.y / direction.length().max(1e-3) > -0.3 {
            continue; // not open, or the edge faces away from the viewer
        }
        let angle = direction.y.atan2(direction.x);
        let corner = |a: f32| Vec2::new(a.cos(), a.sin() * GROUND_Y) * HEX_SIZE;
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
            if instant {
                Fade::instant()
            } else {
                Fade::after(0.25)
            },
        ));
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
    spawn_unit_tinted(commands, art, unit, kind, facing, pos, Color::WHITE)
}

/// [`spawn_unit`], with the sprite multiplied by `tint` (other players' troops are drawn reddish).
pub fn spawn_unit_tinted(
    commands: &mut Commands,
    art: &Art,
    unit: &str,
    kind: &'static str,
    facing: &str,
    pos: Vec2,
    tint: Color,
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
    sprite.color = tint.with_alpha(0.0);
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
pub(crate) fn team_tint(c: Color) -> Color {
    let l = c.to_linear();
    Color::linear_rgb(l.red * 1.25, l.green * 1.25, l.blue * 1.25)
}

/// One of the player colours (index wraps).
pub fn team_colour(index: usize) -> Color {
    let (r, g, b) = TEAM_PALETTE[index % TEAM_PALETTE.len()];
    Color::srgb(r, g, b)
}

/// Marks the sprite of a worker's current action (a child of the worker), so it can be swapped for another.
#[derive(Component)]
pub struct WorkerVisual;

impl Art {
    /// The finished building's picture for a shop card: the atlas image and the rectangle of its "built" cell.
    pub fn building_portrait(
        &self,
        kind: tol_model::BuildingKind,
    ) -> Option<(Handle<Image>, Rect)> {
        let b = self.buildings.get(kind.name())?;
        let row = self.building_states.iter().position(|s| s == "built")?;
        let (cw, ch) = (b.meta.cell[0], b.meta.cell[1]);
        Some((
            b.base.clone(),
            Rect::new(0.0, row as f32 * ch, cw, (row + 1) as f32 * ch),
        ))
    }

    /// A worker's portrait for the town hall's builder tiles: the idle frame's base and player-colour layers and the
    /// rectangle of the first frame.
    pub fn worker_portrait(&self) -> Option<(Handle<Image>, Handle<Image>, Rect)> {
        let clip = self
            .worker
            .get(&("idle".to_string(), "front".to_string()))?;
        let m = &clip.meta;
        Some((
            clip.base.clone(),
            clip.team.clone(),
            Rect::new(0.0, 0.0, m.frame_w as f32, m.frame_h as f32),
        ))
    }

    pub fn has_worker(&self, action: &str, facing: &str) -> bool {
        self.worker
            .contains_key(&(action.to_string(), facing.to_string()))
    }
}

/// Give `root` the visual of a worker doing `action` facing `front` or `back`: the base, the player-colour layer
/// (tinted with `team`) and the blank logo slot, all animated together. `mirror` flips it left-right. Returns false
/// if that clip does not exist. The first appearance fades in; swapping actions (`instant`) does not.
#[allow(clippy::too_many_arguments)]
pub fn attach_worker(
    commands: &mut Commands,
    art: &Art,
    root: Entity,
    action: &str,
    facing: &str,
    team: Color,
    mirror: bool,
    instant: bool,
    outline: bool,
) -> Option<Entity> {
    let clip = art.worker.get(&(action.to_string(), facing.to_string()))?;
    let m = clip.meta.clone();
    let (fw, fh) = (m.frame_w as f32, m.frame_h as f32);
    let size = Vec2::new(fw, fh) * UNIT_SCALE;
    let ax = if mirror {
        fw - m.anchor[0] as f32
    } else {
        m.anchor[0] as f32
    };
    let anchor = bevy::sprite::Anchor(Vec2::new(ax / fw - 0.5, 0.5 - m.anchor[1] as f32 / fh));
    let fade = || {
        if instant {
            Fade::instant()
        } else {
            Fade::after(0.0)
        }
    };
    let layer = |image: &Handle<Image>, color: Color, z: f32| {
        let mut sprite = Sprite::from_image(image.clone());
        sprite.rect = Some(Rect::new(0.0, 0.0, fw, fh));
        sprite.custom_size = Some(size);
        sprite.flip_x = mirror;
        sprite.color = if instant {
            color
        } else {
            color.with_alpha(0.0)
        };
        (
            sprite,
            anchor,
            Anim {
                clip: Clip {
                    image: image.clone(),
                    meta: m.clone(),
                },
                time: 0.0,
            },
            Transform::from_xyz(0.0, 0.0, z),
        )
    };
    let base = commands
        .spawn((
            layer(&clip.base, Color::WHITE, 0.0),
            fade(),
            WorkerVisual,
            ChildOf(root),
        ))
        .id();
    commands.spawn((
        layer(&clip.team, team_tint(team), 0.001),
        fade(),
        ChildOf(base),
    ));
    // the logo slot stays plain white: a blank patch now, a culture's emblem later
    commands.spawn((
        layer(&clip.logo, Color::WHITE, 0.002),
        fade(),
        ChildOf(base),
    ));
    if outline {
        // far above the props and buildings, so it shows through them
        commands.spawn((
            layer(&clip.outline, Color::srgb(1.0, 0.9, 0.35), 6.0),
            ChildOf(base),
        ));
    }
    add_shadow(
        commands,
        art,
        base,
        Vec2::ZERO,
        fw * UNIT_SCALE * 0.75,
        0.75,
    );
    Some(base)
}

/// Draw the settlement's town hall standing at `centre` (the capital tile), with the player's colour on the flag,
/// banner and trim and the blank logo slot on the banner.
pub fn spawn_townhall(
    commands: &mut Commands,
    art: &Art,
    team: Color,
    centre: Vec2,
) -> Option<Entity> {
    let t = art.townhall.as_ref()?;
    let [cw, ch] = t.meta.cell;
    // the town hall is drawn larger than any other building: it is the heart of the settlement
    let scale = TOWNHALL_SCALE * BUILDING_UNITS_PER_METRE / art.building_px_per_m;
    let layer = |image: &Handle<Image>, color: Color| {
        let mut sprite = Sprite::from_image(image.clone());
        sprite.custom_size = Some(Vec2::new(cw, ch) * scale);
        sprite.color = color.with_alpha(0.0);
        sprite
    };
    let anchor = bevy::sprite::Anchor(Vec2::new(
        t.meta.anchor[0] / cw - 0.5,
        0.5 - t.meta.anchor[1] / ch,
    ));
    let root = commands
        .spawn((
            layer(&t.base, Color::WHITE),
            anchor,
            Transform::from_xyz(centre.x, centre.y, depth(centre.y)),
            Fade::after(0.0),
        ))
        .id();
    let team_layer = commands
        .spawn((
            layer(&t.team, team_tint(team)),
            anchor,
            Transform::from_xyz(0.0, 0.0, 0.001),
            Fade::after(0.0),
        ))
        .id();
    let logo_layer = commands
        .spawn((
            layer(&t.logo, team_tint(team)),
            anchor,
            Transform::from_xyz(0.0, 0.0, 0.002),
            Fade::after(0.0),
        ))
        .id();
    commands
        .entity(root)
        .add_children(&[team_layer, logo_layer]);
    // Selection outline, like every other building: copies of the picture nudged around it, behind it.
    for k in 0..8 {
        let a = k as f32 * std::f32::consts::FRAC_PI_4;
        let mut sprite = layer(&t.base, Color::srgb(1.0, 0.93, 0.55));
        sprite.color = Color::srgb(1.0, 0.93, 0.55);
        let outline = commands
            .spawn((
                sprite,
                anchor,
                Transform::from_xyz(a.cos() * 1.3, a.sin() * 1.3, -0.0005),
                Visibility::Hidden,
                SelectOutline,
            ))
            .id();
        commands.entity(root).add_child(outline);
    }
    Some(root)
}

/// A translucent copy of a finished building standing at `centre`, tinted green or red: the preview shown while
/// a building is being placed. It is a single sprite (no team colour, fade or outline).
pub fn spawn_ghost(
    commands: &mut Commands,
    art: &Art,
    kind: i16,
    tint: Color,
    centre: Vec2,
) -> Option<Entity> {
    let name = art.building_kinds.get(usize::try_from(kind).ok()?)?;
    let b = art.buildings.get(name)?;
    let row = art.building_states.iter().position(|s| s == "built")?;
    let (cw, ch) = (b.meta.cell[0], b.meta.cell[1]);
    let scale = BUILDING_UNITS_PER_METRE / art.building_px_per_m;
    let mut sprite = Sprite::from_image(b.base.clone());
    sprite.rect = Some(Rect::new(0.0, row as f32 * ch, cw, (row + 1) as f32 * ch));
    sprite.custom_size = Some(Vec2::new(cw, ch) * scale);
    sprite.color = tint;
    let anchor = bevy::sprite::Anchor(Vec2::new(
        b.meta.anchor[0] / cw - 0.5,
        0.5 - b.meta.anchor[1] / ch,
    ));
    Some(
        commands
            .spawn((
                sprite,
                anchor,
                Transform::from_xyz(centre.x, centre.y, depth(centre.y) + 0.2),
            ))
            .id(),
    )
}

/// One of the silhouette copies that outline a selected building.
#[derive(Component)]
pub struct SelectOutline;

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
    // Selection outline: eight copies of the silhouette nudged around the building, behind it, hidden until the
    // building is selected (see `ui::outline_selected`).
    for k in 0..8 {
        let a = k as f32 * std::f32::consts::FRAC_PI_4;
        let mut sprite = layer(&b.mask, Color::srgb(1.0, 0.93, 0.55));
        sprite.color = Color::srgb(1.0, 0.93, 0.55);
        let outline = commands
            .spawn((
                sprite,
                anchor,
                Transform::from_xyz(a.cos() * 1.3, a.sin() * 1.3, -0.0005),
                Visibility::Hidden,
                SelectOutline,
            ))
            .id();
        commands.entity(root).add_child(outline);
    }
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
