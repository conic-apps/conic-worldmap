//! Prints the per-column data of a world rectangle: surface heights, water
//! depth, biomes and surface blocks, plus one single-position query.
//!
//! Usage: `cargo run --release --example columns -- [world_dir] [center_x] [center_z] [size]`
//! Defaults to `../world`, the world spawn and 256 blocks.

use std::cmp::Reverse;
use std::collections::HashMap;

use conic_worldmap::{RenderOptions, RenderRequest, WorldMap};

/// Biome label of a column: the namespaced id, or the numeric id for worlds
/// old enough to store ids (1.9-1.17).
fn biome_label(biome: Option<&str>, legacy_biome: Option<u8>) -> Option<String> {
    biome
        .map(str::to_string)
        .or_else(|| legacy_biome.map(|id| format!("biome #{id}")))
}

fn arg(index: usize) -> Option<String> {
    std::env::args().nth(index)
}

fn main() {
    let world_dir = arg(1).unwrap_or_else(|| "../world".to_string());
    let world = WorldMap::open(&world_dir).expect("failed to open world");
    let level = world.level();
    let (sx, sz) = world.spawn();
    let center_x = arg(2).and_then(|v| v.parse().ok()).unwrap_or(sx);
    let center_z = arg(3).and_then(|v| v.parse().ok()).unwrap_or(sz);
    let size = arg(4).and_then(|v| v.parse().ok()).unwrap_or(256);

    println!(
        "opened {} [{}] (DataVersion {}), spawn ({sx}, {sz})",
        level.level_name.as_deref().unwrap_or("(unnamed)"),
        world.dimension(),
        level.data_version,
    );

    let request = RenderRequest::new(center_x, center_z, size, size);
    let options = RenderOptions {
        columns: true,
        ..Default::default()
    };
    let result = world.render(&request, &options).expect("render failed");
    let columns = result.columns.as_ref().expect("columns were requested");

    let mut lowest = i32::MAX;
    let mut highest = i32::MIN;
    let mut water_columns = 0usize;
    let mut empty_columns = 0usize;
    let mut deepest_water = 0u16;
    let mut biome_area: HashMap<String, usize> = HashMap::new();
    let mut block_area: HashMap<&str, usize> = HashMap::new();

    for column in columns.columns() {
        match column.surface_y {
            Some(y) => {
                lowest = lowest.min(y);
                highest = highest.max(y);
            }
            None => empty_columns += 1,
        }
        if column.water {
            water_columns += 1;
            deepest_water = deepest_water.max(column.water_depth);
        }
        if let Some(biome) = biome_label(column.biome, column.legacy_biome) {
            *biome_area.entry(biome).or_default() += 1;
        }
        if let Some(block) = column.block {
            *block_area.entry(block.name.as_str()).or_default() += 1;
        }
    }

    let total = (columns.width() * columns.height()).max(1);
    println!(
        "{size}x{size} around ({center_x}, {center_z}): {total} columns, surface y {}..={}, \
         {water_columns} water columns (deepest {deepest_water}), {empty_columns} empty",
        if lowest == i32::MAX { 0 } else { lowest },
        if highest == i32::MIN { 0 } else { highest },
    );
    println!(
        "  distinct surface blocks: {} (first-seen order)",
        columns.blocks().len()
    );
    println!(
        "  distinct biome names: {:?} (1.9-1.17 worlds store numeric ids)",
        columns.biomes()
    );

    let mut biomes: Vec<_> = biome_area.into_iter().collect();
    biomes.sort_by_key(|(_, count)| Reverse(*count));
    for (biome, count) in biomes.iter().take(6) {
        println!("  {biome}: {:.1}%", 100.0 * *count as f64 / total as f64);
    }

    let mut blocks: Vec<_> = block_area.into_iter().collect();
    blocks.sort_by_key(|(_, count)| Reverse(*count));
    for (block, count) in blocks.iter().take(6) {
        println!("  {block}: {:.1}%", 100.0 * *count as f64 / total as f64);
    }

    // The same data is available for a single position, without rendering.
    match world.column(center_x, center_z) {
        Some(column) => println!(
            "center column: top y {:?}, surface y {:?}, floor y {:?}, water {:?} (depth {}), \
             biome {:?}, block {:?}",
            column.top_y,
            column.surface_y,
            column.floor_y,
            column.water,
            column.water_depth,
            biome_label(column.biome.as_deref(), column.legacy_biome),
            column
                .block
                .as_ref()
                .map(|state| format!("{} {:?}", state.name, state.properties)),
        ),
        None => println!("center column: no chunk generated at ({center_x}, {center_z})"),
    }
}
