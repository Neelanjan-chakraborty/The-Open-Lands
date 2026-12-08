//! Chunked terrain baking, with a cloud layer that hides what is still loading.
//!
//! The map is drawn in chunks of 4x4 tiles. Each chunk's ground is one baked image: every pixel takes the
//! terrain of the hex it lies in and blends it with the six neighbouring hexes by a noise-perturbed softmax of
//! distance, sampled in world space so neighbouring chunks meet without seams. Baking is the expensive part of
//! drawing the map, so (the usual advice for mobile tilemaps: bake the blend into a cache rather than blending
//! per frame, and draw one mesh per chunk instead of one per tile):
//!
//! * chunks bake in parallel on Bevy's compute pool; the main thread only uploads the result,
//! * pixels whose hex is surrounded by its own terrain skip the blending (most of them),
//! * one sprite per chunk instead of one per tile (about 16x fewer draw calls and entities),
//! * finished chunks are remembered (LRU), so scrolling back to one costs nothing,
//! * while a chunk bakes, soft noise-masked cloud puffs cover it; when the ground is ready the clouds part and
//!   drift away. Chunks beyond the edge of the world keep their clouds, so the world ends in mist, not in a
//!   black void. The cloud art is generated here (fractal noise), so it costs no assets.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
};

use bevy::{
    asset::RenderAssetUsages,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
    tasks::{AsyncComputeTaskPool, Task, block_on, futures_lite::future},
};
use tol_config::WorldConfig;
use tol_core::{hex, visual, worldgen};
use tol_model::{AxialCoord, TerrainType};

use crate::{
    art::{self, Art, HEX_SIZE, TileOf, TileSpec},
    world::{self, Blockers, WorldMap},
};

/// Tiles along one side of a chunk.
pub const CHUNK: i32 = 4;
/// World units one terrain texture spans before it repeats.
const TEXTURE_SPAN: f32 = HEX_SIZE * 4.0;
/// Texels per world unit in the baked images (about 2 is sharp on a phone, 1.5 is a little soft).
const TEXELS_PER_UNIT: f32 = 1.75;
/// Chunk images extend this far past their hexes, so neighbouring chunks overlap by a hair and never show a seam.
const OVERSCAN: f32 = 2.0;
/// Distance stand-in for a candidate that cannot influence the blend.
const FAR: f32 = 1.0e6;
/// Beyond nearest + this (noise 2*0.32*HEX plus the softmax tail) a terrain's weight is under 1%.
const CUTOFF: f32 = 0.64 * HEX_SIZE + 0.20 * HEX_SIZE * 4.7;
/// Bake jobs running at once.
const MAX_IN_FLIGHT: usize = 12;
/// Main-thread time per frame for turning baked chunks into sprites (upload, props, edges); at least one chunk.
const FINISH_BUDGET: std::time::Duration = std::time::Duration::from_millis(5);
/// Baked chunks remembered (each is about 0.6 MB of GPU memory).
const CACHE_MAX: usize = 90;
/// Cloud puffs over a loading chunk, and their height above everything on the map.
const PUFFS_PER_CHUNK: usize = 7;
const CLOUD_Z: f32 = 20.0;
const CLOUD_ALPHA: f32 = 0.96;
/// How long clouds take to part once the ground under them is ready.
const PART_SECS: f32 = 1.7;
/// The colour of the haze behind the clouds (also the window's clear colour).
pub const MIST: Color = Color::srgb(0.66, 0.74, 0.80);

pub fn chunk_of(q: i32, r: i32) -> (i32, i32) {
    (q.div_euclid(CHUNK), r.div_euclid(CHUNK))
}

pub fn chunk_tiles(chunk: (i32, i32)) -> impl Iterator<Item = (i32, i32)> {
    (0..CHUNK)
        .flat_map(move |dq| (0..CHUNK).map(move |dr| (chunk.0 * CHUNK + dq, chunk.1 * CHUNK + dr)))
}

/// Where a chunk's image sits in the world.
#[derive(Clone, Copy)]
struct Geometry {
    x0: f32,
    x1: f32,
    y0: f32,
    y1: f32,
}

impl Geometry {
    fn of(chunk: (i32, i32)) -> Self {
        let (mut x0, mut x1, mut y0, mut y1) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for (q, r) in [
            (0, 0),
            (CHUNK - 1, 0),
            (0, CHUNK - 1),
            (CHUNK - 1, CHUNK - 1),
        ] {
            let (x, y) = hex::hex_to_pixel(
                AxialCoord::new(chunk.0 * CHUNK + q, chunk.1 * CHUNK + r),
                HEX_SIZE,
            );
            x0 = x0.min(x);
            x1 = x1.max(x);
            y0 = y0.min(y);
            y1 = y1.max(y);
        }
        let half_w = 3.0_f32.sqrt() / 2.0 * HEX_SIZE;
        Self {
            x0: x0 - half_w - OVERSCAN,
            x1: x1 + half_w + OVERSCAN,
            y0: y0 - HEX_SIZE - OVERSCAN,
            y1: y1 + HEX_SIZE + OVERSCAN,
        }
    }

    fn size(&self) -> Vec2 {
        Vec2::new(self.x1 - self.x0, self.y1 - self.y0)
    }

    fn centre(&self) -> Vec2 {
        Vec2::new((self.x0 + self.x1) / 2.0, (self.y0 + self.y1) / 2.0)
    }

    fn image_size(&self) -> (usize, usize) {
        (
            (self.size().x * TEXELS_PER_UNIT).ceil() as usize,
            (self.size().y * TEXELS_PER_UNIT).ceil() as usize,
        )
    }
}

#[derive(Clone)]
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

/// The decoded terrain textures, shared with the bake jobs.
struct Source {
    textures: HashMap<&'static str, Vec<Tex>>,
}

/// What the blend needs to know about one hex.
struct HexInfo {
    in_chunk: bool,
    own: &'static str,
    /// The hex itself and its six neighbours: centre, terrain texture, wobble-noise seed.
    candidates: [(Vec2, &'static str, i64); 7],
    uniform: bool,
}

/// Everything a finished bake hands to the main thread.
pub struct Baked {
    pixels: Vec<u8>,
    width: usize,
    height: usize,
    geometry: Geometry,
    pub tiles: Vec<TileSpec>,
}

/// The pure part: the ground of one chunk as RGBA bytes, plus the drawing specs of its tiles (props, edges).
fn bake_chunk(source: &Source, config: &WorldConfig, chunk: (i32, i32)) -> Baked {
    let g = Geometry::of(chunk);
    let (width, height) = g.image_size();
    let root3 = 3.0_f32.sqrt();

    // The block of hexes the image touches, plus a ring so every one has all its neighbours.
    let corner = |x: f32, y: f32| hex::pixel_to_hex(x, y, HEX_SIZE);
    let cs = [
        corner(g.x0, g.y0),
        corner(g.x1, g.y0),
        corner(g.x0, g.y1),
        corner(g.x1, g.y1),
    ];
    let q0 = cs.iter().map(|c| c.q).min().unwrap_or(0) - 2;
    let q1 = cs.iter().map(|c| c.q).max().unwrap_or(0) + 2;
    let r0 = cs.iter().map(|c| c.r).min().unwrap_or(0) - 2;
    let r1 = cs.iter().map(|c| c.r).max().unwrap_or(0) + 2;
    let (qn, rn) = ((q1 - q0 + 1) as usize, (r1 - r0 + 1) as usize);
    let at = |q: i32, r: i32| ((q - q0) as usize) * rn + (r - r0) as usize;

    let mut terrain: Vec<Option<TerrainType>> = vec![None; qn * rn];
    for q in q0..=q1 {
        for r in r0..=r1 {
            terrain[at(q, r)] =
                worldgen::generate_tile(config, AxialCoord::new(q, r)).map(|t| t.terrain);
        }
    }
    let mut infos: Vec<Option<HexInfo>> = (0..qn * rn).map(|_| None).collect();
    for q in (q0 + 1)..q1 {
        for r in (r0 + 1)..r1 {
            let Some(own_terrain) = terrain[at(q, r)] else {
                continue;
            };
            let own = art::texture_of(own_terrain);
            let here = AxialCoord::new(q, r);
            let mut candidates = [(Vec2::ZERO, own, 0_i64); 7];
            let mut uniform = true;
            for (k, c) in std::iter::once(here)
                .chain(hex::neighbors(here))
                .enumerate()
            {
                let (x, y) = hex::hex_to_pixel(c, HEX_SIZE);
                let name = terrain[at(c.q, c.r)].map_or(own, art::texture_of);
                uniform &= name == own;
                candidates[k] = (
                    Vec2::new(x, y),
                    name,
                    config.seed ^ visual::tile_hash(config.seed, c.q, c.r, 0xB1E4) as i64,
                );
            }
            infos[at(q, r)] = Some(HexInfo {
                in_chunk: chunk_of(q, r) == chunk,
                own,
                candidates,
                uniform,
            });
        }
    }
    let member = |q: i32, r: i32| {
        q >= q0
            && q <= q1
            && r >= r0
            && r <= r1
            && infos[at(q, r)].as_ref().is_some_and(|h| h.in_chunk)
    };

    let mut data = vec![0u8; width * height * 4];
    for j in 0..height {
        for i in 0..width {
            let wx = g.x0 + (i as f32 + 0.5) / TEXELS_PER_UNIT;
            let wy = g.y1 - (j as f32 + 0.5) / TEXELS_PER_UNIT;
            let h = hex::pixel_to_hex(wx, wy, HEX_SIZE);
            if h.q < q0 || h.q > q1 || h.r < r0 || h.r > r1 {
                continue;
            }
            let Some(info) = infos[at(h.q, h.r)].as_ref() else {
                continue; // outside the world
            };
            let o = (j * width + i) * 4;
            let colour = if info.uniform {
                terrain_colour(&source.textures[info.own], config.seed, wx, wy)
            } else {
                let mut distances = [FAR; 7];
                let mut raw = [0.0_f32; 7];
                for (k, (centre, _, _)) in info.candidates.iter().enumerate() {
                    raw[k] = (wx - centre.x).hypot(wy - centre.y);
                }
                let nearest = raw.iter().copied().fold(f32::MAX, f32::min);
                for (k, (_, _, noise_seed)) in info.candidates.iter().enumerate() {
                    if raw[k] > nearest + CUTOFF {
                        continue;
                    }
                    let wobble = visual::value_noise(
                        *noise_seed,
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
                    let c =
                        terrain_colour(&source.textures[info.candidates[k].1], config.seed, wx, wy);
                    for ch in 0..3 {
                        colour[ch] += c[ch] * w;
                    }
                    used += w;
                }
                [colour[0] / used, colour[1] / used, colour[2] / used]
            };
            for ch in 0..3 {
                data[o + ch] = colour[ch].round().clamp(0.0, 255.0) as u8;
            }
            // Opaque inside the chunk's hexes and a hair beyond them (overlap with the neighbours, no seams);
            // elsewhere transparent but with the real colour, so GPU filtering never darkens an edge.
            let near = |q: i32, r: i32| {
                member(q, r) && {
                    let c = hex::hex_to_pixel(AxialCoord::new(q, r), HEX_SIZE);
                    let radius = HEX_SIZE + OVERSCAN;
                    let (ax, ay) = ((wx - c.0).abs(), (wy - c.1).abs());
                    ax <= radius * root3 / 2.0 && ay + ax / root3 <= radius
                }
            };
            let opaque = near(h.q, h.r) || hex::neighbors(h).iter().any(|n| near(n.q, n.r));
            data[o + 3] = if opaque { 255 } else { 0 };
        }
    }

    let tiles = chunk_tiles(chunk)
        .filter_map(|(q, r)| world::tile_spec(config, AxialCoord::new(q, r)))
        .collect();
    Baked {
        pixels: data,
        width,
        height,
        geometry: g,
        tiles,
    }
}

// ---------------------------------------------------------------------------------------------- clouds

/// A soft, noise-masked cloud puff: a ragged elliptical body whose edge is eaten by fractal noise, lit from above
/// (bright top, blue-grey underside).
fn puff_image(seed: i64) -> Image {
    const W: usize = 192;
    const H: usize = 128;
    let fbm = |x: f32, y: f32, salt: i64| {
        let mut sum = 0.0;
        let mut amp = 0.5;
        let mut freq = 1.0;
        for o in 0..4 {
            sum += amp * visual::value_noise(seed + salt + o * 131, x * freq, y * freq);
            amp *= 0.5;
            freq *= 2.1;
        }
        sum
    };
    let mut data = vec![0u8; W * H * 4];
    for j in 0..H {
        for i in 0..W {
            let (u, v) = (
                (i as f32 + 0.5) / W as f32 * 2.0 - 1.0,
                (j as f32 + 0.5) / H as f32 * 2.0 - 1.0,
            );
            let r = (u * u * 0.95 + v * v * 1.4).sqrt();
            let n = fbm(u * 2.6, v * 2.6, 0);
            let edge = 1.0 - (r + 0.38 * n);
            let a = (edge / 0.6).clamp(0.0, 1.0);
            let a = a * a * (3.0 - 2.0 * a);
            let shade = 0.88 + 0.12 * (-v) + 0.07 * fbm(u * 4.0, v * 4.0, 77);
            let cool = (v * 0.55 + 0.35).clamp(0.0, 1.0);
            let (rr, gg, bb) = (
                0.97 * shade * (1.0 - cool) + 0.80 * cool,
                0.98 * shade * (1.0 - cool) + 0.86 * cool,
                1.00 * shade * (1.0 - cool) + 0.95 * cool,
            );
            let o = (j * W + i) * 4;
            data[o] = (rr.clamp(0.0, 1.0) * 255.0) as u8;
            data[o + 1] = (gg.clamp(0.0, 1.0) * 255.0) as u8;
            data[o + 2] = (bb.clamp(0.0, 1.0) * 255.0) as u8;
            data[o + 3] = (a * 255.0) as u8;
        }
    }
    Image::new(
        Extent3d {
            width: W as u32,
            height: H as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    )
}

/// One cloud puff. While covering it bobs in place; once the ground under it is ready (`Parting`) it drifts away
/// from the middle of its chunk, thins out and goes. A `persistent` puff (the world's edge) never parts.
#[derive(Component)]
pub struct Cloud {
    age: f32,
    phase: f32,
    home: Vec2,
    away: Vec2,
    size: Vec2,
    persistent: bool,
    parting: Option<f32>,
}

#[derive(Component)]
pub struct Parting;

fn spawn_clouds(
    commands: &mut Commands,
    bake: &Bake,
    chunk: (i32, i32),
    persistent: bool,
) -> Vec<Entity> {
    if bake.puffs.is_empty() {
        return Vec::new();
    }
    let g = Geometry::of(chunk);
    let centre = g.centre() * Vec2::new(1.0, art::GROUND_Y);
    let mut ids = Vec::with_capacity(PUFFS_PER_CHUNK);
    for k in 0..PUFFS_PER_CHUNK {
        let h = visual::tile_hash(7, chunk.0, chunk.1, 0xC10D + k as u64);
        let u = |s: u32| visual::unit(h.rotate_left(s));
        let home = Vec2::new(
            g.x0 + u(3) * g.size().x,
            (g.y0 + u(17) * g.size().y) * art::GROUND_Y,
        );
        let size = Vec2::new(150.0 + 90.0 * u(29), 104.0 + 60.0 * u(41));
        let mut sprite =
            Sprite::from_image(bake.puffs[(h >> 9) as usize % bake.puffs.len()].clone());
        sprite.custom_size = Some(size);
        sprite.color = Color::srgba(1.0, 1.0, 1.0, CLOUD_ALPHA);
        sprite.flip_x = (h >> 13) & 1 == 1;
        let away = (home - centre).try_normalize().unwrap_or(Vec2::X);
        ids.push(
            commands
                .spawn((
                    sprite,
                    Transform::from_xyz(home.x, home.y, CLOUD_Z + k as f32 * 0.01),
                    TileOf((chunk.0 * CHUNK, chunk.1 * CHUNK)),
                    Cloud {
                        age: 0.0,
                        phase: u(5) * std::f32::consts::TAU,
                        home,
                        away,
                        size,
                        persistent,
                        parting: None,
                    },
                ))
                .id(),
        );
    }
    ids
}

/// Clouds over an unexplored chunk: they stay until the chunk is explored and `Parting` is put on them.
pub fn spawn_fog(commands: &mut Commands, bake: &Bake, chunk: (i32, i32)) -> Vec<Entity> {
    spawn_clouds(commands, bake, chunk, false)
}

pub fn drift_clouds(
    time: Res<Time>,
    mut commands: Commands,
    mut clouds: Query<(
        Entity,
        &mut Cloud,
        &mut Sprite,
        &mut Transform,
        Has<Parting>,
    )>,
) {
    let dt = time.delta_secs();
    for (entity, mut c, mut sprite, mut transform, parting) in &mut clouds {
        c.age += dt;
        let bob = Vec2::new(
            (c.age * 0.35 + c.phase).sin() * 9.0,
            (c.age * 0.27 + c.phase).cos() * 4.5,
        );
        let mut pos = c.home + bob;
        let mut alpha = CLOUD_ALPHA;
        let mut scale = 1.0;
        if parting && !c.persistent {
            let t = (c.parting.unwrap_or(0.0) + dt).min(PART_SECS);
            c.parting = Some(t);
            let k = (t / PART_SECS).clamp(0.0, 1.0);
            let k = k * k * (3.0 - 2.0 * k);
            pos += c.away * 70.0 * k;
            alpha = CLOUD_ALPHA * (1.0 - k);
            scale = 1.0 + 0.35 * k;
            if t >= PART_SECS {
                commands.entity(entity).try_despawn();
                continue;
            }
        }
        transform.translation.x = pos.x;
        transform.translation.y = pos.y;
        sprite.custom_size = Some(c.size * scale);
        sprite.color = sprite.color.with_alpha(alpha);
    }
}

// ---------------------------------------------------------------------------------------------- baking

type BakeJob = Task<Baked>;

/// A baked chunk kept for re-use.
struct Cached {
    image: Handle<Image>,
    geometry: Geometry,
    tiles: Arc<Vec<TileSpec>>,
}

#[derive(Resource, Default)]
pub struct PendingChunks(pub Vec<(i32, i32)>);

#[derive(Resource, Default)]
pub struct Bake {
    source: Option<Arc<Source>>,
    puffs: Vec<Handle<Image>>,
    jobs: HashMap<(i32, i32), BakeJob>,
    /// Chunks whose ground is baked and only need to be put (back) on the map: (chunk, remembered).
    finished: VecDeque<((i32, i32), bool)>,
    cache: HashMap<(i32, i32), Cached>,
    order: VecDeque<(i32, i32)>,
}

impl Bake {
    /// True once the terrain textures are decoded and the map can be streamed.
    pub fn ready(&self) -> bool {
        self.source.is_some()
    }

    /// Anything still baking or waiting to be placed.
    pub fn busy(&self) -> bool {
        !self.jobs.is_empty() || !self.finished.is_empty()
    }

    pub fn is_cached(&self, chunk: (i32, i32)) -> bool {
        self.cache.contains_key(&chunk)
    }

    fn remember(&mut self, chunk: (i32, i32), cached: Cached) {
        if self.cache.insert(chunk, cached).is_none() {
            self.order.push_back(chunk);
        }
        while self.cache.len() > CACHE_MAX {
            if let Some(old) = self.order.pop_front() {
                self.cache.remove(&old);
            }
        }
    }
}

/// Decode the terrain textures once they have loaded, and make the cloud art.
pub fn prepare_source(art: Res<Art>, mut images: ResMut<Assets<Image>>, mut bake: ResMut<Bake>) {
    if bake.source.is_some() {
        return;
    }
    let mut textures: HashMap<&'static str, Vec<Tex>> = HashMap::new();
    for (name, handles) in art.terrain_handles() {
        let decoded: Option<Vec<Tex>> = handles
            .iter()
            .map(|h| images.get(h).and_then(Tex::from_image))
            .collect();
        match decoded {
            Some(list) if !list.is_empty() => {
                textures.insert(name, list);
            }
            _ => return, // not loaded yet: try again next frame
        }
    }
    bake.puffs = (0..4)
        .map(|k| images.add(puff_image(1000 + k * 7919)))
        .collect();
    bake.source = Some(Arc::new(Source { textures }));
}

/// Start baking the nearest pending chunks (or queue the ones already baked for re-use).
pub fn start_jobs(
    mut pending: ResMut<PendingChunks>,
    world: Res<WorldMap>,
    mut bake: ResMut<Bake>,
) {
    let Some(source) = bake.source.clone() else {
        return;
    };
    let pool = AsyncComputeTaskPool::get();
    while let Some(&chunk) = pending.0.first() {
        if bake.jobs.contains_key(&chunk) || bake.finished.iter().any(|f| f.0 == chunk) {
            pending.0.remove(0); // already on its way
            continue;
        }
        if bake.cache.contains_key(&chunk) {
            pending.0.remove(0);
            bake.finished.push_back((chunk, true));
            continue;
        }
        if bake.jobs.len() >= MAX_IN_FLIGHT {
            break;
        }
        pending.0.remove(0);
        let (source, config) = (source.clone(), world.config.clone());
        bake.jobs.insert(
            chunk,
            pool.spawn(async move { bake_chunk(&source, &config, chunk) }),
        );
    }
}

/// Put finished chunks on the map: the ground sprite, props and slab edges; and part the clouds over them.
#[allow(clippy::too_many_arguments)]
pub fn finish_jobs(
    mut commands: Commands,
    art: Res<Art>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
    mut blockers: ResMut<Blockers>,
    mut world: ResMut<WorldMap>,
    mut bake: ResMut<Bake>,
    pending: Res<PendingChunks>,
    time: Res<Time>,
    mut report: Local<(u32, u32, bool, f32)>,
) {
    // Collect what the workers finished (cheap), then spend a time budget turning chunks into sprites.
    let keys: Vec<(i32, i32)> = bake.jobs.keys().copied().collect();
    for key in keys {
        let done = bake
            .jobs
            .get_mut(&key)
            .and_then(|task| block_on(future::poll_once(task)));
        if let Some(baked) = done {
            bake.jobs.remove(&key);
            let image = Image::new(
                Extent3d {
                    width: baked.width as u32,
                    height: baked.height as u32,
                    depth_or_array_layers: 1,
                },
                TextureDimension::D2,
                baked.pixels,
                TextureFormat::Rgba8UnormSrgb,
                RenderAssetUsages::RENDER_WORLD,
            );
            let cached = Cached {
                image: images.add(image),
                geometry: baked.geometry,
                tiles: Arc::new(baked.tiles),
            };
            bake.remember(key, cached);
            bake.finished.push_back((key, false));
        }
    }

    let started = std::time::Instant::now();
    while let Some((chunk, remembered)) = bake.finished.pop_front() {
        if started.elapsed() > FINISH_BUDGET {
            bake.finished.push_front((chunk, remembered));
            break;
        }
        report.0 += u32::from(!remembered);
        report.1 += u32::from(remembered);
        if !world.spawned.contains(&chunk) {
            continue; // scrolled away while it baked; the ground stays remembered for next time
        }
        let Some(cached) = bake.cache.get(&chunk) else {
            continue;
        };
        let (image, g, tiles) = (cached.image.clone(), cached.geometry, cached.tiles.clone());
        let mut sprite = Sprite::from_image(image);
        sprite.custom_size = Some(g.size());
        commands.spawn((
            sprite,
            Transform::from_xyz(g.centre().x, g.centre().y * art::GROUND_Y, 0.0)
                .with_scale(Vec3::new(1.0, art::GROUND_Y, 1.0)),
            TileOf((chunk.0 * CHUNK, chunk.1 * CHUNK)),
        ));
        for tile in tiles.iter() {
            art::spawn_props(&mut commands, &art, tile, &mut blockers, remembered);
            art::spawn_slab_edges(
                &mut commands,
                &art,
                &mut meshes,
                &mut materials,
                tile,
                remembered,
            );
        }
        for cloud in world.clouds.remove(&chunk).unwrap_or_default() {
            if remembered {
                commands.entity(cloud).try_despawn();
            } else {
                commands.entity(cloud).try_insert(Parting);
            }
        }
    }

    // How long each fill of the screen takes (the first one, and after every pan), in the log.
    if report.2 && (!pending.0.is_empty() || bake.busy()) {
        *report = (0, 0, false, time.elapsed_secs());
    }
    if !report.2 && report.0 + report.1 > 0 && pending.0.is_empty() && !bake.busy() {
        report.2 = true;
        info!(
            "map filled in {:.2}s: {} chunks baked, {} reused, {} chunks cached",
            time.elapsed_secs() - report.3,
            report.0,
            report.1,
            bake.cache.len()
        );
    }
}

/// Spawn what a chunk needs to start loading: clouds over it (none if it is already baked); chunks that lie
/// wholly outside the world just get permanent mist. Returns true if the chunk needs a bake.
pub fn begin_chunk(
    commands: &mut Commands,
    bake: &Bake,
    world: &mut WorldMap,
    chunk: (i32, i32),
) -> bool {
    let inside = chunk_tiles(chunk)
        .any(|(q, r)| worldgen::generate_tile(&world.config, AxialCoord::new(q, r)).is_some());
    if !inside {
        let ids = spawn_clouds(commands, bake, chunk, true);
        world.clouds.insert(chunk, ids);
        return false;
    }
    if !bake.is_cached(chunk) {
        let ids = spawn_clouds(commands, bake, chunk, false);
        world.clouds.insert(chunk, ids);
    }
    true
}

/// The tiles of a set of chunks, for the prop collision bookkeeping.
pub fn tiles_of(chunks: &HashSet<(i32, i32)>) -> HashSet<(i32, i32)> {
    chunks.iter().flat_map(|c| chunk_tiles(*c)).collect()
}
