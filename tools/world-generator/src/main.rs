use std::collections::BTreeMap;

use anyhow::{Context, bail};
use clap::{Parser, Subcommand, ValueEnum};
use tol_config::WorldConfig;
use tol_core::{
    hex,
    worldgen::{self, TileGeneration},
};
use tol_model::{AxialCoord, ChunkCoord};

#[derive(Debug, Parser)]
#[command(
    name = "tol-worldgen",
    about = "Inspect The Open Lands deterministic world generation"
)]
struct Cli {
    #[arg(long, global = true, default_value_t = 42)]
    seed: i64,
    #[arg(long, global = true, default_value_t = 256)]
    width: i32,
    #[arg(long, global = true, default_value_t = 256)]
    height: i32,
    #[arg(long, global = true, default_value_t = 16)]
    chunk_size: i32,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Print the generated world configuration.
    Info,
    /// Print the default economy balance as JSON (for ECONOMY_CONFIG_PATH).
    Economy,
    /// Print one generated chunk as ASCII or JSON.
    Chunk {
        #[arg(allow_hyphen_values = true)]
        cx: i32,
        #[arg(allow_hyphen_values = true)]
        cy: i32,
        #[arg(long, value_enum, default_value_t = OutputFormat::Ascii)]
        format: OutputFormat,
    },
    /// Print one generated tile as JSON.
    Tile {
        #[arg(allow_hyphen_values = true)]
        q: i32,
        #[arg(allow_hyphen_values = true)]
        r: i32,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum OutputFormat {
    Ascii,
    Json,
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let config = WorldConfig {
        seed: cli.seed,
        width: cli.width,
        height: cli.height,
        chunk_size: cli.chunk_size,
    };
    config.validate().context("invalid world configuration")?;

    match cli.command {
        Command::Info => print_info(&config),
        Command::Economy => println!(
            "{}",
            serde_json::to_string_pretty(&tol_config::EconomyConfig::default())?
        ),
        Command::Chunk { cx, cy, format } => print_chunk(&config, cx, cy, format)?,
        Command::Tile { q, r } => print_tile(&config, AxialCoord::new(q, r))?,
    }

    Ok(())
}

fn print_info(config: &WorldConfig) {
    println!("seed:        {}", config.seed);
    println!("size:        {} x {} tiles", config.width, config.height);
    println!("chunk size:  {}", config.chunk_size);
    let (min_cx, max_cx) = config.chunk_x_bounds();
    let (min_cy, max_cy) = config.chunk_y_bounds();
    println!("chunks:      x {min_cx}..={max_cx}, y {min_cy}..={max_cy}");
    println!(
        "tiles:       {} logical, {} materialized per chunk",
        i64::from(config.width) * i64::from(config.height),
        i64::from(config.chunk_size) * i64::from(config.chunk_size)
    );
}

fn print_chunk(config: &WorldConfig, cx: i32, cy: i32, format: OutputFormat) -> anyhow::Result<()> {
    let (min_cx, max_cx) = config.chunk_x_bounds();
    let (min_cy, max_cy) = config.chunk_y_bounds();
    if !(min_cx..=max_cx).contains(&cx) || !(min_cy..=max_cy).contains(&cy) {
        bail!(
            "chunk ({cx}, {cy}) is outside the world; valid range is x {min_cx}..={max_cx}, y {min_cy}..={max_cy}"
        );
    }

    let chunk = ChunkCoord::new(cx, cy);
    let tiles = worldgen::generate_chunk(config, chunk);

    match format {
        OutputFormat::Ascii => print_ascii(&tiles),
        OutputFormat::Json => {
            let payload = serde_json::json!({
                "seed": config.seed,
                "width": config.width,
                "height": config.height,
                "chunk_size": config.chunk_size,
                "chunk": { "x": cx, "y": cy },
                "tiles": tiles
                    .iter()
                    .map(|(coord, tile)| tile_json(*coord, *tile))
                    .collect::<Vec<_>>(),
            });
            println!("{}", serde_json::to_string_pretty(&payload)?);
        }
    }

    Ok(())
}

fn print_tile(config: &WorldConfig, coord: AxialCoord) -> anyhow::Result<()> {
    let tile = worldgen::generate_tile(config, coord)
        .with_context(|| format!("tile ({}, {}) is outside the world", coord.q, coord.r))?;
    println!("{}", serde_json::to_string_pretty(&tile_json(coord, tile))?);
    Ok(())
}

fn tile_json(coord: AxialCoord, tile: TileGeneration) -> serde_json::Value {
    let (col, row) = hex::to_offset(coord);
    serde_json::json!({
        "q": coord.q,
        "r": coord.r,
        "col": col,
        "row": row,
        "terrain": tile.terrain.name(),
        "resource": tile.resource.map(|resource| resource.name()),
        "richness": tile.richness,
        "glyph": tile.terrain.glyph().to_string(),
    })
}

fn print_ascii(tiles: &[(AxialCoord, TileGeneration)]) {
    let mut rows: BTreeMap<i32, BTreeMap<i32, char>> = BTreeMap::new();
    let mut counts: BTreeMap<char, usize> = BTreeMap::new();

    for (coord, tile) in tiles {
        let (col, row) = hex::to_offset(*coord);
        let glyph = tile.terrain.glyph();
        *counts.entry(glyph).or_default() += 1;
        rows.entry(row).or_default().insert(col, glyph);
    }

    let min_col = rows
        .values()
        .flat_map(|row| row.keys())
        .copied()
        .min()
        .unwrap_or(0);
    let max_col = rows
        .values()
        .flat_map(|row| row.keys())
        .copied()
        .max()
        .unwrap_or(0);

    for row in rows.values() {
        for col in min_col..=max_col {
            match row.get(&col) {
                Some(glyph) => print!("{glyph} "),
                None => print!("  "),
            }
        }
        println!();
    }

    println!();
    let mut legend = counts.into_iter().collect::<Vec<_>>();
    legend.sort_by_key(|(glyph, _)| *glyph);
    for (glyph, count) in legend {
        print!("{glyph}={count}  ");
    }
    println!();
}
