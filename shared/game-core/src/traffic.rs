//! Desire paths: ground that many marches have crossed wears into a path.
//!
//! The server counts how often armies cross each tile (`tile_traffic`), the count decays with a half-life so unused
//! paths fade away, and a tile shows a path once its current wear passes `FAINT`, getting clearer up to `FULL`.

/// Seconds for a tile's wear to halve when nobody walks it.
pub const HALF_LIFE_SECS: f64 = 3.0 * 24.0 * 3600.0;
/// Wear below this shows nothing.
pub const FAINT: f64 = 2.0;
/// Wear at which a path is fully drawn.
pub const FULL: f64 = 16.0;

/// Wear after `elapsed` seconds without use.
#[must_use]
pub fn decayed(wear: f64, elapsed_secs: f64) -> f64 {
    wear * 0.5_f64.powf(elapsed_secs.max(0.0) / HALF_LIFE_SECS)
}

/// How clearly a path shows at this wear: 0 (nothing) to 1 (a clear worn track), rising smoothly.
#[must_use]
pub fn visibility(wear: f64) -> f32 {
    let t = ((wear - FAINT) / (FULL - FAINT)).clamp(0.0, 1.0);
    (t * t * (3.0 - 2.0 * t)) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wear_halves_and_paths_appear_gradually() {
        assert!((decayed(8.0, HALF_LIFE_SECS) - 4.0).abs() < 1e-9);
        assert_eq!(decayed(5.0, 0.0), 5.0);
        assert_eq!(visibility(1.0), 0.0);
        assert!(visibility(5.0) > 0.0 && visibility(5.0) < visibility(10.0));
        assert_eq!(visibility(FULL), 1.0);
        assert_eq!(visibility(100.0), 1.0);
    }
}
