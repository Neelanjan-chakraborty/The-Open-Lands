//! Pure game rules and simulation.
//!
//! This crate must remain independent of Bevy, Tokio, SQLx, and any platform
//! APIs so the same code runs inside the Android client, the server, and the
//! development tools.

pub mod combat;
pub mod dm;
pub mod economy;
pub mod hex;
pub mod names;
pub mod pathfinding;
pub mod placement;
pub mod policy;
pub mod props;
pub mod province;
pub mod realtime;
pub mod rules;
pub mod territory;
pub mod training;
pub mod traffic;
pub mod visual;
pub mod worldgen;

pub use hex::{chunk_of, chunk_tiles, distance, from_offset, neighbors, to_offset};
pub use worldgen::{TileGeneration, generate_chunk, generate_tile};
