//! Diagnostic: prints chunk format, section layout and non-air block content
//! for chunks around a world coordinate.
//!
//! Usage: `cargo run --release --example diagnose -- <world_dir> <center_x> <center_z> [radius]`

use std::collections::HashMap;
use std::path::PathBuf;

use conic_worldmap::{Chunk, ChunkFormat, RegionCache, WorldMap};

type BlockStats = (usize, HashMap<String, usize>, Vec<(String, i32, i32, i32)>);

fn region_dir(world: &WorldMap) -> PathBuf {
    let wd = world.world_dir();
    let legacy = wd.join("region");
    if legacy.is_dir() {
        return legacy;
    }
    wd.join("dimensions")
        .join(world.dimension().replace(':', "/"))
        .join("region")
}

fn count_blocks(chunk: &Chunk) -> BlockStats {
    let mut non_air = 0usize;
    let mut names: HashMap<String, usize> = HashMap::new();
    let mut positions: Vec<(String, i32, i32, i32)> = Vec::new();
    for section in &chunk.sections {
        if section.blocks.is_empty() {
            for x in 0..16usize {
                for z in 0..16usize {
                    for y in 0..16usize {
                        let Some(idx) = section.block_palette_index(x, y, z) else {
                            continue;
                        };
                        let name = section
                            .block_palette
                            .get(idx)
                            .map(|s| s.name.as_str())
                            .unwrap_or("");
                        if name != "minecraft:air" && !name.is_empty() {
                            non_air += 1;
                            *names.entry(name.to_string()).or_insert(0) += 1;
                            if positions.len() < 8 {
                                positions.push((
                                    name.to_string(),
                                    chunk.x * 16 + x as i32,
                                    section.y * 16 + y as i32,
                                    chunk.z * 16 + z as i32,
                                ));
                            }
                        }
                    }
                }
            }
        } else {
            for x in 0..16usize {
                for z in 0..16usize {
                    for y in 0..16usize {
                        let Some(key) = section.legacy_block_id(x, y, z) else {
                            continue;
                        };
                        let id = (key >> 4) as u8;
                        if id != 0 {
                            non_air += 1;
                            *names.entry(format!("id#{id}")).or_insert(0) += 1;
                            if positions.len() < 8 {
                                positions.push((
                                    format!("id#{id}"),
                                    chunk.x * 16 + x as i32,
                                    section.y * 16 + y as i32,
                                    chunk.z * 16 + z as i32,
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    (non_air, names, positions)
}

fn main() {
    let world_dir = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "../worlds/One Block 1.0".to_string());
    let cx: i32 = std::env::args()
        .nth(2)
        .unwrap_or_else(|| "6".to_string())
        .parse()
        .unwrap();
    let cz: i32 = std::env::args()
        .nth(3)
        .unwrap_or_else(|| "7".to_string())
        .parse()
        .unwrap();
    let radius: i32 = std::env::args()
        .nth(4)
        .unwrap_or_else(|| "2".to_string())
        .parse()
        .unwrap();

    let world = WorldMap::open(&world_dir).expect("failed to open world");
    let rd = region_dir(&world);
    println!(
        "world {} (dv {}), mapping {}, region dir {}",
        world_dir,
        world.level().data_version,
        world.color_mapping_version(),
        rd.display()
    );
    let table = world.color_table();
    let cache = RegionCache::new(&rd);
    let ccx = cx >> 4;
    let ccz = cz >> 4;

    let mut total_chunks = 0;
    let mut total_blocks = 0usize;
    for z in (ccz - radius)..=(ccz + radius) {
        for x in (ccx - radius)..=(ccx + radius) {
            let Some(chunk) = cache.chunk(x, z) else {
                continue;
            };
            total_chunks += 1;
            let (non_air, names, positions) = count_blocks(&chunk);
            total_blocks += non_air;
            let top: Vec<_> = names.iter().take(6).collect();
            let top_str = top
                .iter()
                .map(|(k, v)| format!("{k}x{v}"))
                .collect::<Vec<_>>()
                .join(", ");
            // Names the active color table cannot resolve render white; those
            // are the ones worth investigating on an unknown/new version.
            let unknown: Vec<&str> = if chunk.format == ChunkFormat::Legacy {
                Vec::new()
            } else {
                names
                    .keys()
                    .map(String::as_str)
                    .filter(|name| !table.is_known(name))
                    .collect()
            };
            let unparsed = chunk
                .sections
                .iter()
                .flat_map(|section| section.block_palette.iter())
                .any(|state| state.name.is_empty());
            println!(
                "chunk ({x},{z}) fmt={:?} ymin={} sections={} nonair={} unknown=[{}]{} blocks=[{}]",
                chunk.format,
                chunk.y_min,
                chunk.sections.len(),
                non_air,
                unknown.join(", "),
                if unparsed {
                    " unparsed-palette-entry"
                } else {
                    ""
                },
                top_str
            );
            for (name, bx, by, bz) in &positions {
                println!("    at ({bx}, {by}, {bz}) <- {name}");
            }
        }
    }
    println!("total chunks: {total_chunks}, total non-air blocks: {total_blocks}");
}
