//! A lightweight Minecraft world map renderer.
//!
//! Reads a world save's region files, decodes chunks (sections, block
//! palettes, biomes) and renders a top-down RGBA bitmap using MCA Selector's
//! color mapping data. 1 world block = 1 pixel.
//!
//! ```no_run
//! use conic_worldmap::{WorldMap, RenderRequest, RenderOptions};
//!
//! let mut world = WorldMap::open("world").unwrap();
//! let (sx, sz) = world.spawn();
//! let result = world
//!     .render(&RenderRequest::new(sx, sz, 512, 512), &RenderOptions::default())
//!     .unwrap();
//! assert_eq!(result.pixels.len(), 512 * 512 * 4);
//! ```

mod cache;
mod chunk;
mod color;
mod error;
mod level;
mod nbt;
mod region;
mod render;

pub use cache::RegionCache;
pub use chunk::Chunk;
pub use color::{BiomeDef, BlockDef, ColorTable, TintKind, UNKNOWN_BIOME};
pub use error::WorldError;
pub use level::LevelInfo;
pub use render::{RenderOptions, RenderRequest, RenderResult};

use std::path::{Path, PathBuf};

/// The overworld dimension id in both legacy and `dimensions/` world layouts.
const OVERWORLD_DIMENSION: &str = "minecraft:overworld";

/// Color mapping JSON per Minecraft version, keyed by minimum DataVersion.
const COLORS_1_13: &str = include_str!("mapping/java_1_13/colors_17w47a.json");
const COLORS_1_14: &str = include_str!("mapping/java_1_14/colors_18w43a.json");
const COLORS_1_15: &str = include_str!("mapping/java_1_15/colors_19w34a.json");
const COLORS_1_16: &str = include_str!("mapping/java_1_16/colors_20w06a.json");
const COLORS_1_17: &str = include_str!("mapping/java_1_17/colors_20w45a.json");
const COLORS_1_18: &str = include_str!("mapping/java_1_18/colors_21w37a.json");
const COLORS_1_19: &str = include_str!("mapping/java_1_19/colors_22w11a.json");
const COLORS_1_20: &str = include_str!("mapping/java_1_20/colors_23w12a.json");
const COLORS_1_21: &str = include_str!("mapping/java_1_21/colors_24w18a.json");
const COLORS_1_21_5: &str = include_str!("mapping/java_1_21/colors_25w32a.json");
const COLORS_26_1: &str = include_str!("mapping/java_26/colors_26.1-snapshot-1.json");
const COLORS_26_2: &str = include_str!("mapping/java_26/colors_26.2-snapshot-1.json");
const COLORS_26_3: &str = include_str!("mapping/java_26/colors_26.3-snapshot-1.json");
const COLORS_1_9: &str = include_str!("mapping/java_1_9/colors.csv");
const BIOMES_1_9: &str = include_str!("mapping/java_1_9/biome_colors.csv");
const COLOR_PROPERTIES: &str = include_str!("mapping/color_properties.json");

/// Modern tables (1.18+, namespaced biome tints), ordered ascending.
const MODERN_TABLES: &[(i32, &str)] = &[
    (2834, COLORS_1_18),
    (3080, COLORS_1_19),
    (3207, COLORS_1_20),
    (3940, COLORS_1_21),
    (4536, COLORS_1_21_5),
    (4764, COLORS_26_1),
    (4883, COLORS_26_2),
    (4998, COLORS_26_3),
];

/// Legacy tables (1.13-1.17, integer biome tints), ordered ascending.
const LEGACY_TABLES: &[(i32, &str)] = &[
    (1451, COLORS_1_13),
    (1901, COLORS_1_14),
    (2200, COLORS_1_15),
    (2504, COLORS_1_16),
    (2681, COLORS_1_17),
];

/// The color data source for a world's data version.
enum ColorSource {
    /// 1.18+: namespaced biome tints in the color JSON.
    Json(&'static str),
    /// 1.13-1.17: integer biome tints in the color JSON.
    LegacyJson(&'static str),
    /// 1.9-1.12: pre-flattening CSV data (embedded).
    PreFlattening,
}

/// An open world: metadata + the data needed to render tiles.
#[derive(Debug)]
pub struct WorldMap {
    world_dir: PathBuf,
    dimension: String,
    level: LevelInfo,
    color_table: ColorTable,
    cache: RegionCache,
}

impl WorldMap {
    /// Opens a world directory's overworld, loading level.dat and selecting
    /// the color mapping matching the world's data version.
    pub fn open(world_dir: impl AsRef<Path>) -> Result<WorldMap, WorldError> {
        WorldMap::open_dimension(world_dir, OVERWORLD_DIMENSION)
    }

    /// Opens a specific dimension of a world. `dimension` is a namespaced id
    /// such as `"minecraft:overworld"`, `"minecraft:the_nether"` or
    /// `"minecraft:the_end"`.
    pub fn open_dimension(
        world_dir: impl AsRef<Path>,
        dimension: &str,
    ) -> Result<WorldMap, WorldError> {
        let world_dir = world_dir.as_ref().to_path_buf();
        cache::ensure_world_dir(&world_dir)?;

        let region_dir = resolve_region_dir(&world_dir, dimension)?;
        let level = LevelInfo::load(&world_dir)?;

        let color_table = match select_colors(level.data_version)? {
            ColorSource::Json(json) => ColorTable::load(json, COLOR_PROPERTIES)?,
            ColorSource::LegacyJson(json) => ColorTable::load_legacy(json, COLOR_PROPERTIES)?,
            ColorSource::PreFlattening => ColorTable::load_pre_flattening(COLORS_1_9, BIOMES_1_9)?,
        };

        Ok(WorldMap {
            cache: RegionCache::new(region_dir),
            color_table,
            dimension: dimension.to_string(),
            level,
            world_dir,
        })
    }

    /// World metadata from level.dat.
    pub fn level(&self) -> &LevelInfo {
        &self.level
    }

    /// The world directory this map was opened from.
    pub fn world_dir(&self) -> &Path {
        &self.world_dir
    }

    /// The dimension this map was opened for, e.g. `"minecraft:overworld"`.
    pub fn dimension(&self) -> &str {
        &self.dimension
    }

    /// Namespaced ids of all dimensions that have region data in this world.
    pub fn available_dimensions(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.world_dir.join("region").is_dir() {
            out.push(OVERWORLD_DIMENSION.to_string());
        }
        let dims_root = self.world_dir.join("dimensions");
        if dims_root.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&dims_root) {
                for namespace in entries.flatten() {
                    if !namespace.path().is_dir() {
                        continue;
                    }
                    let ns = match namespace.file_name().into_string() {
                        Ok(ns) => ns,
                        Err(_) => continue,
                    };
                    if let Ok(inner) = std::fs::read_dir(namespace.path()) {
                        for dimension in inner.flatten() {
                            if !dimension.path().join("region").is_dir() {
                                continue;
                            }
                            let name = match dimension.file_name().into_string() {
                                Ok(name) => name,
                                Err(_) => continue,
                            };
                            out.push(format!("{ns}:{name}"));
                        }
                    }
                }
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// The spawn point in world block coordinates.
    pub fn spawn(&self) -> (i32, i32) {
        (self.level.spawn_x, self.level.spawn_z)
    }

    /// Renders the requested rectangle into an RGBA buffer.
    ///
    /// Thread-safe: multiple renders can run concurrently on the same world.
    pub fn render(
        &self,
        request: &RenderRequest,
        options: &RenderOptions,
    ) -> Result<RenderResult, WorldError> {
        render::render(&self.cache, &self.color_table, request, options)
    }
}

/// Resolves the directory holding `r.*.*.mca` files for a dimension.
///
/// Worlds up to 1.21.5 store the overworld in `<world>/region`; 1.21.6+
/// store every dimension under `<world>/dimensions/<namespace>/<name>/region`.
fn resolve_region_dir(world_dir: &Path, dimension: &str) -> Result<PathBuf, WorldError> {
    let legacy = world_dir.join("region");
    if legacy.is_dir() {
        if dimension == OVERWORLD_DIMENSION {
            return Ok(legacy);
        }
        return Err(WorldError::Unsupported(format!(
            "dimension {dimension}: this world uses the legacy layout and only has an overworld"
        )));
    }
    let dir = world_dir
        .join("dimensions")
        .join(dimension.replace(':', "/"))
        .join("region");
    if dir.is_dir() {
        Ok(dir)
    } else {
        Err(WorldError::Unsupported(format!(
            "dimension {dimension} not found in world"
        )))
    }
}

/// Picks the color mapping for a data version, falling back to the oldest
/// supported table when no exact match exists.
fn select_colors(data_version: i32) -> Result<ColorSource, WorldError> {
    if data_version < 1451 {
        return Ok(ColorSource::PreFlattening);
    }
    if data_version < 2834 {
        return Ok(ColorSource::LegacyJson(
            LEGACY_TABLES
                .iter()
                .rev()
                .find(|(min, _)| *min <= data_version)
                .map(|(_, json)| *json)
                .unwrap_or(COLORS_1_13),
        ));
    }
    Ok(ColorSource::Json(
        MODERN_TABLES
            .iter()
            .rev()
            .find(|(min, _)| *min <= data_version)
            .map(|(_, json)| *json)
            .unwrap_or(COLORS_1_18),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_color_table_by_data_version() {
        let json = |src: &ColorSource| match src {
            ColorSource::Json(j) | ColorSource::LegacyJson(j) => Some(*j),
            ColorSource::PreFlattening => None,
        };
        let pre = |src: &ColorSource| json(src).is_none();
        let expect = |src: &ColorSource, expected: &'static str| json(src) == Some(expected);

        assert!(pre(&select_colors(0).unwrap()));
        assert!(pre(&select_colors(1440).unwrap()));
        assert!(expect(&select_colors(1451).unwrap(), COLORS_1_13));
        assert!(expect(&select_colors(1901).unwrap(), COLORS_1_14));
        assert!(expect(&select_colors(2200).unwrap(), COLORS_1_15));
        assert!(expect(&select_colors(2504).unwrap(), COLORS_1_16));
        assert!(expect(&select_colors(2681).unwrap(), COLORS_1_17));
        assert!(expect(&select_colors(2834).unwrap(), COLORS_1_18));
        assert!(expect(&select_colors(2975).unwrap(), COLORS_1_18));
        assert!(expect(&select_colors(3080).unwrap(), COLORS_1_19));
        assert!(expect(&select_colors(3207).unwrap(), COLORS_1_20));
        assert!(expect(&select_colors(3940).unwrap(), COLORS_1_21));
        assert!(expect(&select_colors(4536).unwrap(), COLORS_1_21_5));
        assert!(expect(&select_colors(4764).unwrap(), COLORS_26_1));
        assert!(expect(&select_colors(4883).unwrap(), COLORS_26_2));
        assert!(expect(&select_colors(4903).unwrap(), COLORS_26_2));
        assert!(expect(&select_colors(4998).unwrap(), COLORS_26_3));
        assert!(expect(&select_colors(6000).unwrap(), COLORS_26_3));
    }

    #[test]
    fn loads_all_color_tables() {
        for json in [
            COLORS_1_18,
            COLORS_1_19,
            COLORS_1_20,
            COLORS_1_21,
            COLORS_1_21_5,
            COLORS_26_1,
            COLORS_26_2,
            COLORS_26_3,
        ] {
            let table = ColorTable::load(json, COLOR_PROPERTIES)
                .unwrap_or_else(|e| panic!("failed to load color table: {e}"));
            assert!(table.biome_count() > 0);
        }

        // Legacy tables have integer biome tints, no namespaced biome list.
        for json in [
            COLORS_1_13,
            COLORS_1_14,
            COLORS_1_15,
            COLORS_1_16,
            COLORS_1_17,
        ] {
            let table = ColorTable::load_legacy(json, COLOR_PROPERTIES)
                .unwrap_or_else(|e| panic!("failed to load legacy color table: {e}"));
            // Biome tints are keyed by numeric id.
            assert_ne!(table.legacy_biome(1).grass, 0);
            // Block colors are resolved by namespaced name.
            assert_ne!(
                table.resolve_block("minecraft:grass_block", &[]).color,
                0xFFFFFF
            );
        }

        let table = ColorTable::load_pre_flattening(COLORS_1_9, BIOMES_1_9)
            .unwrap_or_else(|e| panic!("failed to load pre-flattening table: {e}"));
        // grass block (id 2, data 0) is grass-tinted and opaque.
        let grass = table.resolve_legacy_block(2 << 4);
        assert_eq!(grass.tint, TintKind::Grass);
        assert!(!grass.transparent);
        // water (id 9) is water and opaque.
        let water = table.resolve_legacy_block(9 << 4);
        assert!(water.water);
        // air (id 0) is transparent.
        assert!(table.resolve_legacy_block(0).transparent);
        assert_ne!(table.legacy_biome(1).grass, 0);
    }

    #[test]
    fn newer_tables_color_new_blocks() {
        let old = ColorTable::load(COLORS_1_18, COLOR_PROPERTIES).unwrap();
        let new = ColorTable::load(COLORS_26_2, COLOR_PROPERTIES).unwrap();

        // `creaking_heart` (added in 1.21.5) is unknown to the 1.18 table and
        // falls back to white, but has a real color in the 26.2 table.
        let old_def = old.resolve_block("minecraft:creaking_heart", &[]);
        assert_eq!(old_def.color, 0xFFFFFF);

        let new_def = new.resolve_block("minecraft:creaking_heart", &[]);
        assert_ne!(new_def.color, 0xFFFFFF);
    }
}
