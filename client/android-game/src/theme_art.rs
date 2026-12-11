//! Procedural plates for the interface: worn leather, soft grunge, a polished gold bevel and brass studs, all
//! drawn in code into a handful of textures. The client slices them as 9-slice plates (see `theme.rs`), so one
//! small image dresses every button, panel and card at any size with real texture instead of flat gradients.
//!
//! Everything is deterministic and seamless where it has to be: a plate's *edges* only depend on the distance to
//! the nearest side (so a tiled edge never shows a seam) and the leather centre samples a *periodic* noise field
//! that repeats exactly at the 9-slice centre, so a large card is crisp detail rather than a stretched blur.

use bevy::{
    asset::RenderAssetUsages,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};

/// The card's showpiece plate: a thick gold frame with brass studs around a dark leather field.
pub const CARD_SIZE: u32 = 320;
pub const CARD_BORDER: f32 = 20.0;
pub const CARD_RADIUS: f32 = 20.0;

/// Thin leather side panels (the build panel, the sidebar rail).
pub const PANEL_SIZE: u32 = 128;
pub const PANEL_BORDER: f32 = 6.0;
pub const PANEL_RADIUS: f32 = 8.0;

/// Brass-trimmed buttons.
pub const BUTTON_W: u32 = 96;
pub const BUTTON_H: u32 = 48;
pub const BUTTON_BORDER: f32 = 5.0;
pub const BUTTON_RADIUS: f32 = 6.0;

/// Handles for the generated textures, made once at start-up.
pub struct UiArt {
    pub card: Handle<Image>,
    pub panel: Handle<Image>,
    pub button: Handle<Image>,
    pub shine: Handle<Image>,
}

impl UiArt {
    pub fn generate(images: &mut Assets<Image>) -> Self {
        Self {
            card: images.add(make_plate(&PlateSpec {
                w: CARD_SIZE,
                h: CARD_SIZE,
                border: CARD_BORDER,
                radius: CARD_RADIUS,
                studs: true,
                button: false,
            })),
            panel: images.add(make_plate(&PlateSpec {
                w: PANEL_SIZE,
                h: PANEL_SIZE,
                border: PANEL_BORDER,
                radius: PANEL_RADIUS,
                studs: false,
                button: false,
            })),
            button: images.add(make_plate(&PlateSpec {
                w: BUTTON_W,
                h: BUTTON_H,
                border: BUTTON_BORDER,
                radius: BUTTON_RADIUS,
                studs: false,
                button: true,
            })),
            shine: images.add(make_shine()),
        }
    }
}

struct PlateSpec {
    w: u32,
    h: u32,
    border: f32,
    radius: f32,
    studs: bool,
    button: bool,
}

/// A seamless diagonal glint swept across a card (see `theme::animate_shine`).
pub const SHINE_W: u32 = 256;
pub const SHINE_H: u32 = 128;

// -------------------------------------------------------------------------------------------------------------
// Noise and small maths
// -------------------------------------------------------------------------------------------------------------

fn hash2(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x27d4_eb2d)
        ^ (y as u32).wrapping_mul(0x1656_67b1)
        ^ seed.wrapping_mul(0x9e37_79b9);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a_2d39);
    h ^= h >> 15;
    (h & 0x00ff_ffff) as f32 / 16_777_215.0
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Value noise on a lattice that wraps every `cells` steps, so it tiles seamlessly over a unit square.
fn periodic_value(u: f32, v: f32, cells: i32, seed: u32) -> f32 {
    let x = u * cells as f32;
    let y = v * cells as f32;
    let xi = x.floor();
    let yi = y.floor();
    let xf = smooth(x - xi);
    let yf = smooth(y - yi);
    let wrap = |i: i32| i.rem_euclid(cells);
    let sample = |ix: i32, iy: i32| hash2(wrap(ix), wrap(iy), seed);
    let (ix, iy) = (xi as i32, yi as i32);
    let a = sample(ix, iy);
    let b = sample(ix + 1, iy);
    let c = sample(ix, iy + 1);
    let d = sample(ix + 1, iy + 1);
    lerp(lerp(a, b, xf), lerp(c, d, xf), yf)
}

/// Fractal sum of [`periodic_value`] over `octaves` (each doubling the cell count). Period 1 in `u`, `v`.
fn fbm(u: f32, v: f32, cells: i32, seed: u32, octaves: u32) -> f32 {
    let mut sum = 0.0;
    let mut amp = 0.5;
    let mut norm = 0.0;
    let mut c = cells;
    for o in 0..octaves {
        sum += amp * periodic_value(u, v, c, seed.wrapping_add(o.wrapping_mul(97)));
        norm += amp;
        amp *= 0.5;
        c *= 2;
    }
    sum / norm
}

fn value_1d(x: f32, seed: u32) -> f32 {
    let xi = x.floor();
    let xf = smooth(x - xi);
    lerp(hash2(xi as i32, 0, seed), hash2(xi as i32 + 1, 0, seed), xf)
}

fn smoothstep(a: f32, b: f32, t: f32) -> f32 {
    let t = ((t - a) / (b - a)).clamp(0.0, 1.0);
    smooth(t)
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
    ]
}

fn mul3(a: [f32; 3], k: f32) -> [f32; 3] {
    [a[0] * k, a[1] * k, a[2] * k]
}

fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// Signed distance to a rounded rectangle centred on the origin (negative inside).
fn rounded_rect_sdf(x: f32, y: f32, half_w: f32, half_h: f32, radius: f32) -> f32 {
    let dx = x.abs() - (half_w - radius);
    let dy = y.abs() - (half_h - radius);
    let outside = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt();
    outside + dx.max(dy).min(0.0) - radius
}

// -------------------------------------------------------------------------------------------------------------
// Pixel buffer
// -------------------------------------------------------------------------------------------------------------

struct Buf {
    w: u32,
    h: u32,
    px: Vec<u8>,
}

impl Buf {
    fn new(w: u32, h: u32) -> Self {
        Self {
            w,
            h,
            px: vec![0; (w * h * 4) as usize],
        }
    }

    fn put(&mut self, x: u32, y: u32, c: [f32; 3], a: f32) {
        let o = ((y * self.w + x) * 4) as usize;
        self.px[o] = (c[0].clamp(0.0, 1.0) * 255.0).round() as u8;
        self.px[o + 1] = (c[1].clamp(0.0, 1.0) * 255.0).round() as u8;
        self.px[o + 2] = (c[2].clamp(0.0, 1.0) * 255.0).round() as u8;
        self.px[o + 3] = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
    }

    /// Source-over blend of `c` at `a` onto the current pixel (straight alpha).
    fn blend(&mut self, x: u32, y: u32, c: [f32; 3], a: f32) {
        if a <= 0.0 {
            return;
        }
        let o = ((y * self.w + x) * 4) as usize;
        let da = f32::from(self.px[o + 3]) / 255.0;
        let out_a = a + da * (1.0 - a);
        if out_a <= 0.0 {
            return;
        }
        for (k, channel) in c.iter().enumerate() {
            let dst = f32::from(self.px[o + k]) / 255.0;
            let out = (channel * a + dst * da * (1.0 - a)) / out_a;
            self.px[o + k] = (out.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
        self.px[o + 3] = (out_a * 255.0).round() as u8;
    }

    fn into_image(self) -> Image {
        Image::new(
            Extent3d {
                width: self.w,
                height: self.h,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            self.px,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        )
    }
}

// -------------------------------------------------------------------------------------------------------------
// Plates
// -------------------------------------------------------------------------------------------------------------

fn make_plate(spec: &PlateSpec) -> Image {
    let mut buf = Buf::new(spec.w, spec.h);
    let (fw, fh) = (spec.w as f32, spec.h as f32);
    let (half_w, half_h) = (fw * 0.5, fh * 0.5);
    for y in 0..spec.h {
        for x in 0..spec.w {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let sdf = rounded_rect_sdf(px - half_w, py - half_h, half_w, half_h, spec.radius);
            let alpha = (-sdf + 0.5).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            let inward = px.min(fw - px).min(py).min(fh - py);
            let colour = if inward < spec.border {
                frame_colour(
                    inward,
                    spec.border,
                    side_light(px, py, fw, fh, spec.border),
                    value_1d(inward * 0.5, 0x51ed_1a3b),
                )
            } else {
                let u = (px - spec.border) / (fw - 2.0 * spec.border);
                let v = (py - spec.border) / (fh - 2.0 * spec.border);
                leather_colour(u, v, spec.button)
            };
            buf.put(x, y, colour, alpha);
        }
    }
    if spec.studs {
        for (cx, cy) in stud_centres(fw, fh, spec.border) {
            let radius = (spec.border * 0.36).clamp(4.0, 9.0);
            draw_stud(&mut buf, cx, cy, radius);
        }
    }
    buf.into_image()
}

/// Directional light per frame side, so the gold reads as a lit moulding rather than a flat ring. Each edge slice
/// is uniform along the direction it tiles, which keeps tiled edges seamless.
fn side_light(x: f32, y: f32, w: f32, h: f32, border: f32) -> f32 {
    let in_x = x >= border && x <= w - border;
    let in_y = y >= border && y <= h - border;
    if in_y && !in_x {
        if x < w * 0.5 {
            1.04 // left edge
        } else {
            0.93 // right edge
        }
    } else if in_x && !in_y {
        if y < h * 0.5 {
            1.11 // top edge
        } else {
            0.85 // bottom edge
        }
    } else {
        // corners are never tiled: blend the two nearest sides
        let vertical = if y < h * 0.5 { 1.11 } else { 0.85 };
        let horizontal = if x < w * 0.5 { 1.04 } else { 0.93 };
        0.5 * (vertical + horizontal)
    }
}

fn frame_colour(inward: f32, border: f32, light: f32, patina: f32) -> [f32; 3] {
    let t = (inward / border).clamp(0.0, 1.0);
    let gold_hi = [0.93, 0.78, 0.42];
    let gold = [0.70, 0.51, 0.21];
    let gold_dark = [0.35, 0.23, 0.09];
    let rim = [0.09, 0.065, 0.035];
    let leather_lip = [0.11, 0.075, 0.05];
    let base = if t < 0.07 {
        rim
    } else if t < 0.26 {
        // the bright outer bevel, peaking early then falling into shadow
        let peak = 1.0 - ((t - 0.13) / 0.13).abs();
        mix3(gold_dark, gold_hi, peak.clamp(0.0, 1.0))
    } else if t < 0.34 {
        gold_dark
    } else if t < 0.72 {
        mix3(gold, gold_hi, 0.20 + 0.24 * patina)
    } else if t < 0.86 {
        mix3(gold_hi, [0.98, 0.90, 0.62], 0.42)
    } else {
        mix3(gold_dark, leather_lip, (t - 0.86) / 0.14)
    };
    mul3(base, light * (0.90 + 0.16 * patina))
}

/// Worn leather: broad mottling, fine grain, thin creases and a little pore darkening. All periodic, so the
/// 9-slice centre tiles without a seam.
fn leather_colour(u: f32, v: f32, button: bool) -> [f32; 3] {
    let mottle = fbm(u, v, 3, 0x1234_5678, 4);
    let grain = fbm(u, v, 48, 0x9e37_79b9, 2);
    let crease = 1.0 - (2.0 * fbm(u, v, 7, 0x0bad_f00d, 3) - 1.0).abs();
    let pore = fbm(u, v, 96, 0x00c0_ffee, 1);

    let dark = [0.15, 0.10, 0.07];
    let mid = [0.28, 0.19, 0.125];
    let h = (mottle * 0.66 + grain * 0.34).clamp(0.0, 1.0);
    let mut c = mix3(dark, mid, h);

    let sheen = mottle.powf(2.5) * 0.11;
    c = add3(c, [sheen, sheen * 0.7, sheen * 0.4]);
    let speck = (grain - 0.5) * 0.12;
    c = add3(c, [speck, speck * 0.9, speck * 0.8]);
    c = mul3(c, 1.0 - smoothstep(0.72, 1.0, crease) * 0.32);
    c = mul3(c, 1.0 - (pore - 0.5) * 0.10);

    if button {
        c = mix3(c, [0.44, 0.29, 0.15], 0.38);
        let gloss = (1.0 - v).powf(2.0) * 0.16;
        c = add3(c, [gloss, gloss * 0.85, gloss * 0.55]);
    }
    c
}

fn stud_centres(w: f32, h: f32, border: f32) -> [(f32, f32); 8] {
    let i = border * 0.5;
    [
        (i, i),
        (w - i, i),
        (i, h - i),
        (w - i, h - i),
        // one stud centred in each edge slice: it repeats evenly as the edge tiles
        (w * 0.5, i),
        (w * 0.5, h - i),
        (i, h * 0.5),
        (w - i, h * 0.5),
    ]
}

/// A brass dome: warm base, a highlight up and left, a dark rim.
fn draw_stud(buf: &mut Buf, cx: f32, cy: f32, radius: f32) {
    let x0 = (cx - radius - 1.0).max(0.0) as u32;
    let y0 = (cy - radius - 1.0).max(0.0) as u32;
    let x1 = ((cx + radius + 1.0).ceil() as i32).min(buf.w as i32) as u32;
    let y1 = ((cy + radius + 1.0).ceil() as i32).min(buf.h as i32) as u32;
    for y in y0..y1 {
        for x in x0..x1 {
            let dx = (x as f32 + 0.5 - cx) / radius;
            let dy = (y as f32 + 0.5 - cy) / radius;
            let d2 = dx * dx + dy * dy;
            if d2 > 1.0 {
                continue;
            }
            let d = d2.sqrt();
            let nz = (1.0 - d2).max(0.0).sqrt();
            let alpha = (radius * (1.0 - d) + 0.5).clamp(0.0, 1.0);
            let light = (nz * 0.85 - dx * 0.45 - dy * 0.55).max(0.0);
            let base = mix3(
                [0.30, 0.19, 0.07],
                [0.95, 0.78, 0.42],
                (0.35 + 0.65 * nz).clamp(0.0, 1.0),
            );
            let mut c = mul3(base, 0.55 + 0.6 * light);
            c = add3(
                c,
                [
                    light * light * 0.35,
                    light * light * 0.27,
                    light * light * 0.13,
                ],
            );
            c = mul3(c, 1.0 - smoothstep(0.78, 1.0, d) * 0.7);
            buf.blend(x, y, c, alpha);
        }
    }
}

fn make_shine() -> Image {
    let mut buf = Buf::new(SHINE_W, SHINE_H);
    let w = SHINE_W as f32;
    let h = SHINE_H as f32;
    for y in 0..SHINE_H {
        for x in 0..SHINE_W {
            let u = (x as f32 + 0.5) / w;
            let v = (y as f32 + 0.5) / h;
            // a soft round glow: stretched along a thin frame strip it becomes a long thin gleam
            let du = (u - 0.5) / 0.085;
            let dv = (v - 0.5) / 0.085;
            let a = (-(du * du + dv * dv)).exp();
            let warm = mix3([1.0, 0.86, 0.56], [1.0, 0.98, 0.90], a);
            buf.put(x, y, warm, a);
        }
    }
    buf.into_image()
}
