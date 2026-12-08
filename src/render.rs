//! Top-down world rendering.
//!
//! Ports MCA Selector's chunk renderer (`ChunkRenderer_21w43a`) plus the
//! post-processing shading/water pass from `TileImage.shade`. For every block
//! column the renderer walks down from the top section to find the first
//! non-transparent block, resolves its block + biome color, tracks the water
//! surface, and finally blends/shades the full buffer.

use std::collections::BTreeSet;

use crate::chunk::{BlockState, Chunk, ChunkFormat, Section};
use crate::color::{apply_tint, BiomeDef, BlockDef, ColorTable, TintKind, UNKNOWN_BIOME};
use crate::error::WorldError;
use crate::RegionCache;

/// A render request: an axis-aligned rectangle of world blocks (1 block = 1
/// pixel), centered on `(center_x, center_z)`.
#[derive(Debug, Clone, Copy)]
pub struct RenderRequest {
    pub center_x: i32,
    pub center_z: i32,
    pub width: u32,
    pub height: u32,
}

impl RenderRequest {
    pub fn new(center_x: i32, center_z: i32, width: u32, height: u32) -> RenderRequest {
        RenderRequest {
            center_x,
            center_z,
            width: width.max(1),
            height: height.max(1),
        }
    }
}

/// Toggles for the renderer, mirroring MCA Selector's world settings.
#[derive(Debug, Clone, Copy)]
pub struct RenderOptions {
    /// Render water with its surface color (else blocks under water are
    /// hidden behind opaque blocks).
    pub water: bool,
    /// Slope + altitude shading of terrain.
    pub shading: bool,
    /// Part of shading: lighten terrain by altitude (0 at sea level).
    pub altitude_shading: bool,
}

impl Default for RenderOptions {
    fn default() -> RenderOptions {
        RenderOptions {
            water: true,
            shading: true,
            altitude_shading: true,
        }
    }
}

/// Rendering result: a RGBA pixel buffer, top-left = `(center - size/2)`.
pub struct RenderResult {
    pub pixels: Vec<u8>,
    pub width: usize,
    pub height: usize,
    /// Block names in the rendered area that the active color table cannot
    /// resolve, sorted and deduplicated. They render as white; an empty name
    /// is reported as `"<unparsed palette entry>"` and means the chunk palette
    /// used an encoding this build does not understand.
    pub unknown_blocks: Vec<String>,
}

/// Marker used in [`RenderResult::unknown_blocks`] for palette entries whose
/// block id could not be decoded at all.
pub const UNPARSED_PALETTE_ENTRY: &str = "<unparsed palette entry>";

/// Renders the world into an RGBA buffer.
///
/// Takes a shared cache reference so multiple render calls (e.g. tiles of one
/// world) can run concurrently; chunk access is serialized internally but the
/// per-pixel work runs outside the lock.
pub fn render(
    cache: &RegionCache,
    table: &ColorTable,
    request: &RenderRequest,
    options: &RenderOptions,
) -> Result<RenderResult, WorldError> {
    let w = request.width as usize;
    let h = request.height as usize;

    let min_x = request.center_x - (request.width as i32) / 2;
    let min_z = request.center_z - (request.height as i32) / 2;
    let max_x = min_x + request.width as i32;
    let max_z = min_z + request.height as i32;

    let mut surface = vec![0u32; w * h];
    let mut floor = vec![0u32; w * h];
    let mut terrain_h = vec![0i32; w * h];
    let mut water_h = vec![0i32; w * h];
    let mut unknown_blocks = BTreeSet::new();

    let min_cx = min_x >> 4;
    let min_cz = min_z >> 4;
    let max_cx = (max_x - 1) >> 4;
    let max_cz = (max_z - 1) >> 4;

    for chunk_z in min_cz..=max_cz {
        for chunk_x in min_cx..=max_cx {
            let Some((chunk, defs)) = cache.chunk_resolved(chunk_x, chunk_z, table) else {
                continue;
            };
            if chunk.sections.is_empty() {
                continue;
            }
            note_unknown_blocks(&chunk, table, &mut unknown_blocks);
            draw_chunk(
                &chunk,
                &defs,
                table,
                options,
                min_x,
                min_z,
                w,
                h,
                &mut surface,
                &mut floor,
                &mut terrain_h,
                &mut water_h,
            );
        }
    }

    shade_pass(&mut surface, &floor, &terrain_h, &water_h, w, h, options);

    let mut pixels = Vec::with_capacity(w * h * 4);
    for color in surface {
        if color == 0 {
            pixels.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            pixels.push(((color >> 16) & 0xFF) as u8);
            pixels.push(((color >> 8) & 0xFF) as u8);
            pixels.push((color & 0xFF) as u8);
            pixels.push(0xFF);
        }
    }

    Ok(RenderResult {
        pixels,
        width: w,
        height: h,
        unknown_blocks: unknown_blocks.into_iter().collect(),
    })
}

/// Collects the palette names of a chunk that the color table cannot resolve.
/// Palette entries are tiny (one per distinct block state in the chunk), so
/// this is a cheap pass compared to the per-pixel work.
fn note_unknown_blocks(chunk: &Chunk, table: &ColorTable, out: &mut BTreeSet<String>) {
    if chunk.format == ChunkFormat::Legacy {
        return;
    }
    for section in &chunk.sections {
        for state in &section.block_palette {
            if state.name.is_empty() {
                out.insert(UNPARSED_PALETTE_ENTRY.to_string());
            } else if !table.is_known(&state.name) {
                out.insert(state.name.clone());
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_chunk(
    chunk: &Chunk,
    defs: &[Vec<BlockDef>],
    table: &ColorTable,
    options: &RenderOptions,
    min_x: i32,
    min_z: i32,
    w: usize,
    h: usize,
    surface: &mut [u32],
    floor: &mut [u32],
    terrain_h: &mut [i32],
    water_h: &mut [i32],
) {
    let px0 = chunk.x * 16 - min_x;
    let pz0 = chunk.z * 16 - min_z;

    for bz in 0..16u32 {
        let pz = pz0 + bz as i32;
        if pz < 0 || pz >= h as i32 {
            continue;
        }
        let z = pz as usize;
        for bx in 0..16u32 {
            let px = px0 + bx as i32;
            if px < 0 || px >= w as i32 {
                continue;
            }
            let index = z * w + px as usize;
            scan_column(
                chunk,
                defs,
                table,
                options,
                bx as usize,
                bz as usize,
                surface,
                floor,
                terrain_h,
                water_h,
                index,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn scan_column(
    chunk: &Chunk,
    defs: &[Vec<BlockDef>],
    table: &ColorTable,
    options: &RenderOptions,
    bx: usize,
    bz: usize,
    surface: &mut [u32],
    floor: &mut [u32],
    terrain_h: &mut [i32],
    water_h: &mut [i32],
    index: usize,
) {
    let mut water_depth = false;
    'sections: for (si, section) in chunk.sections.iter().enumerate().rev() {
        if chunk.format == ChunkFormat::Legacy {
            if section.blocks.is_empty() {
                continue;
            }
        } else if section.block_palette.is_empty() {
            continue;
        }
        let section_defs = &defs[si];

        for cy in (0..16usize).rev() {
            let Some((block, state)) = block_at(chunk, section_defs, section, table, bx, cy, bz)
            else {
                continue;
            };
            if block.transparent {
                continue;
            }

            let height = section.y * 16 + cy as i32;
            let biome = biome_def(chunk, section, table, bx, cy, bz, height);
            let color = resolve_color(&block, biome);

            if options.water {
                if !water_depth {
                    surface[index] = color;
                    water_h[index] = height;
                }
                if block.water {
                    water_depth = true;
                    continue;
                } else if state.is_some_and(is_waterlogged) {
                    surface[index] = water_color(table, biome);
                    floor[index] = color;
                    water_h[index] = height;
                    terrain_h[index] = height - 1;
                    break 'sections;
                } else {
                    floor[index] = color;
                }
            } else {
                surface[index] = color;
            }
            terrain_h[index] = height;
            break 'sections;
        }
    }
}

/// Resolves the block at a local position, using the palette for the modern
/// formats and the numeric id table for pre-flattening chunks. Also returns
/// the palette entry (for waterlogged detection) where available.
#[allow(clippy::too_many_arguments)]
fn block_at<'a>(
    chunk: &Chunk,
    section_defs: &[BlockDef],
    section: &'a Section,
    table: &ColorTable,
    bx: usize,
    cy: usize,
    bz: usize,
) -> Option<(BlockDef, Option<&'a BlockState>)> {
    if chunk.format == ChunkFormat::Legacy {
        let key = section.legacy_block_id(bx, cy, bz)?;
        Some((table.resolve_legacy_block(key), None))
    } else {
        let idx = section.block_palette_index(bx, cy, bz)?;
        let block = *section_defs.get(idx)?;
        Some((block, section.block_palette.get(idx)))
    }
}

/// Resolves the tint definition for a block cell: by namespaced biome palette
/// (1.18+) or by chunk-level numeric biome id (1.9-1.17).
fn biome_def(
    chunk: &Chunk,
    section: &Section,
    table: &ColorTable,
    bx: usize,
    cy: usize,
    bz: usize,
    height: i32,
) -> BiomeDef {
    match chunk.format {
        ChunkFormat::Modern => match section.biome_palette_index(bx, cy, bz) {
            Some(i) => table.biome(table.resolve_biome(&section.biome_palette[i])),
            None => table.biome(UNKNOWN_BIOME),
        },
        _ => {
            let id = chunk
                .legacy_biomes
                .as_ref()
                .map(|biomes| biomes.biome_id(bx, bz, height))
                .unwrap_or(0);
            table.legacy_biome(id)
        }
    }
}

/// Final color of a block after biome tinting.
fn resolve_color(block: &BlockDef, biome: BiomeDef) -> u32 {
    let tint = biome.tint(block.tint);
    if block.tint == TintKind::None {
        block.color
    } else {
        apply_tint(block.color, tint)
    }
}

/// Color of the water surface for a given biome.
fn water_color(table: &ColorTable, biome: BiomeDef) -> u32 {
    let water = table.resolve_block("minecraft:water", &[]);
    resolve_color(&water, biome)
}

/// Whether a block state is waterlogged (`waterlogged=true` property).
fn is_waterlogged(state: &BlockState) -> bool {
    state
        .properties
        .iter()
        .any(|(k, v)| k == "waterlogged" && v == "true")
}

/// Blends water surface with the block below and applies slope/altitude
/// shading (port of `TileImage.shade`).
fn shade_pass(
    surface: &mut [u32],
    floor: &[u32],
    terrain_h: &[i32],
    water_h: &[i32],
    w: usize,
    h: usize,
    options: &RenderOptions,
) {
    if !options.water {
        return;
    }
    for z in 0..h {
        for x in 0..w {
            let index = z * w + x;
            if surface[index] == 0 {
                continue;
            }
            let th = terrain_h[index];
            let wh = water_h[index];

            if th != wh {
                // Underwater: blend surface water color toward the sea floor.
                let depth = (wh - th).max(1) as f32;
                let ratio = 0.5 - 0.5 / 40.0 * depth;
                surface[index] = blend(surface[index], floor[index], ratio);
            } else if options.shading {
                let z_shade = if z == 0 {
                    (water_h[index + w] - wh) as f32
                } else if z == h - 1 {
                    (wh - water_h[index - w]) as f32
                } else {
                    ((water_h[index + w] - water_h[index - w]) * 2) as f32
                };
                let x_shade = if x == 0 {
                    (water_h[index + 1] - wh) as f32
                } else if x == w - 1 {
                    (wh - water_h[index - 1]) as f32
                } else {
                    ((water_h[index + 1] - water_h[index - 1]) * 2) as f32
                };

                let mut shade = (x_shade + z_shade).clamp(-8.0, 8.0);
                if options.altitude_shading {
                    let altitude = ((wh - 64) as f32 * 12.0 / 256.0).clamp(-4.0, 12.0);
                    shade += altitude;
                }
                surface[index] = shade_color(surface[index], (shade * 8.0) as i32);
            }
        }
    }
}

/// Adds `amount` to each color channel (MCA Selector's `Color.shade`).
fn shade_color(color: u32, amount: i32) -> u32 {
    let r = ((color >> 16) & 0xFF) as i32 + amount;
    let g = ((color >> 8) & 0xFF) as i32 + amount;
    let b = (color & 0xFF) as i32 + amount;
    let clamp = |v: i32| v.clamp(0, 255) as u32;
    (clamp(r) << 16) | (clamp(g) << 8) | clamp(b)
}

/// Linear interpolation between two colors (`Color.blend`).
fn blend(a: u32, b: u32, ratio: f32) -> u32 {
    let ratio = ratio.clamp(0.0, 1.0);
    let i_ratio = 1.0 - ratio;
    let ar = ((a >> 16) & 0xFF) as f32;
    let ag = ((a >> 8) & 0xFF) as f32;
    let ab = (a & 0xFF) as f32;
    let br = ((b >> 16) & 0xFF) as f32;
    let bg = ((b >> 8) & 0xFF) as f32;
    let bb = (b & 0xFF) as f32;
    (((ar * i_ratio + br * ratio) as u32) << 16)
        | (((ag * i_ratio + bg * ratio) as u32) << 8)
        | ((ab * i_ratio + bb * ratio) as u32)
}
