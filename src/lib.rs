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
pub use chunk::{Chunk, ChunkFormat};
pub use color::{BiomeDef, BlockDef, ColorTable, TintKind, UNKNOWN_BIOME};
pub use error::WorldError;
pub use level::LevelInfo;
pub use render::{RenderOptions, RenderRequest, RenderResult, UNPARSED_PALETTE_ENTRY};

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

/// The color data source for a world's data version.
#[derive(Debug)]
enum ColorSource {
    /// 1.18+: namespaced biome tints in the color JSON.
    Json(&'static str),
    /// 1.13-1.17: integer biome tints in the color JSON.
    LegacyJson(&'static str),
    /// 1.9-1.12: pre-flattening CSV data (embedded).
    PreFlattening,
}

/// One embedded color mapping, valid from `min_data_version` until the next
/// entry's `min_data_version`.
#[derive(Debug)]
struct ColorTableSpec {
    /// Lowest Minecraft DataVersion this mapping applies to.
    min_data_version: i32,
    /// Human-readable Minecraft version label, e.g. `"1.21.5"` or `"26.3"`.
    version: &'static str,
    source: ColorSource,
}

/// Every embedded color mapping, ordered by ascending `min_data_version`.
///
/// Adding support for a Minecraft version is one entry here plus its color
/// mapping JSON under `src/mapping/`; see `docs/version-support.md`.
const COLOR_TABLES: &[ColorTableSpec] = &[
    ColorTableSpec {
        min_data_version: 0,
        version: "1.9-1.12",
        source: ColorSource::PreFlattening,
    },
    ColorTableSpec {
        min_data_version: 1451,
        version: "1.13",
        source: ColorSource::LegacyJson(COLORS_1_13),
    },
    ColorTableSpec {
        min_data_version: 1901,
        version: "1.14",
        source: ColorSource::LegacyJson(COLORS_1_14),
    },
    ColorTableSpec {
        min_data_version: 2200,
        version: "1.15",
        source: ColorSource::LegacyJson(COLORS_1_15),
    },
    ColorTableSpec {
        min_data_version: 2504,
        version: "1.16",
        source: ColorSource::LegacyJson(COLORS_1_16),
    },
    ColorTableSpec {
        min_data_version: 2681,
        version: "1.17",
        source: ColorSource::LegacyJson(COLORS_1_17),
    },
    ColorTableSpec {
        min_data_version: 2834,
        version: "1.18",
        source: ColorSource::Json(COLORS_1_18),
    },
    ColorTableSpec {
        min_data_version: 3080,
        version: "1.19",
        source: ColorSource::Json(COLORS_1_19),
    },
    ColorTableSpec {
        min_data_version: 3207,
        version: "1.20",
        source: ColorSource::Json(COLORS_1_20),
    },
    ColorTableSpec {
        min_data_version: 3940,
        version: "1.21",
        source: ColorSource::Json(COLORS_1_21),
    },
    ColorTableSpec {
        min_data_version: 4536,
        version: "1.21.5",
        source: ColorSource::Json(COLORS_1_21_5),
    },
    ColorTableSpec {
        min_data_version: 4764,
        version: "26.1",
        source: ColorSource::Json(COLORS_26_1),
    },
    ColorTableSpec {
        min_data_version: 4883,
        version: "26.2",
        source: ColorSource::Json(COLORS_26_2),
    },
    ColorTableSpec {
        min_data_version: 4998,
        version: "26.3",
        source: ColorSource::Json(COLORS_26_3),
    },
];

/// An open world: metadata + the data needed to render tiles.
#[derive(Debug)]
pub struct WorldMap {
    world_dir: PathBuf,
    dimension: String,
    level: LevelInfo,
    mapping: &'static ColorTableSpec,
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

        let mapping = select_colors(level.data_version);
        let color_table = match mapping.source {
            ColorSource::Json(json) => ColorTable::load(json, COLOR_PROPERTIES)?,
            ColorSource::LegacyJson(json) => ColorTable::load_legacy(json, COLOR_PROPERTIES)?,
            ColorSource::PreFlattening => ColorTable::load_pre_flattening(COLORS_1_9, BIOMES_1_9)?,
        };

        Ok(WorldMap {
            cache: RegionCache::new(region_dir),
            color_table,
            mapping,
            dimension: dimension.to_string(),
            level,
            world_dir,
        })
    }

    /// The Minecraft version label of the color mapping chosen for this
    /// world, e.g. `"26.3"` (see [`WorldMap::color_mapping_min_data_version`]).
    pub fn color_mapping_version(&self) -> &'static str {
        self.mapping.version
    }

    /// The lowest DataVersion the selected color mapping covers. A world saved
    /// by a newer Minecraft may still render, but any blocks added since this
    /// mapping will show up in [`RenderResult::unknown_blocks`].
    pub fn color_mapping_min_data_version(&self) -> i32 {
        self.mapping.min_data_version
    }

    /// The active color mapping table.
    pub fn color_table(&self) -> &ColorTable {
        &self.color_table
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

/// Picks the color mapping for a data version: the newest table whose
/// `min_data_version` is not above the world's. Worlds newer than every
/// embedded mapping fall back to the newest one, and any block it cannot
/// resolve is reported through [`RenderResult::unknown_blocks`].
fn select_colors(data_version: i32) -> &'static ColorTableSpec {
    COLOR_TABLES
        .iter()
        .rev()
        .find(|spec| spec.min_data_version <= data_version)
        .unwrap_or(&COLOR_TABLES[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_color_table_by_data_version() {
        let expect = |data_version: i32, expected: &'static str| {
            let spec = select_colors(data_version);
            assert_eq!(
                spec.version, expected,
                "data version {data_version} selected {}",
                spec.version
            );
        };

        expect(0, "1.9-1.12");
        expect(1440, "1.9-1.12");
        expect(1451, "1.13");
        expect(1901, "1.14");
        expect(2200, "1.15");
        expect(2504, "1.16");
        expect(2681, "1.17");
        expect(2834, "1.18");
        expect(2975, "1.18");
        expect(3080, "1.19");
        expect(3207, "1.20");
        expect(3940, "1.21");
        expect(4536, "1.21.5");
        expect(4764, "26.1");
        expect(4883, "26.2");
        expect(4903, "26.2");
        expect(4998, "26.3");
        expect(5023, "26.3");
        // A world from a future Minecraft falls back to the newest table; its
        // new blocks surface in `RenderResult::unknown_blocks`.
        expect(6000, "26.3");
    }

    #[test]
    fn color_tables_are_ordered_and_start_at_zero() {
        assert_eq!(COLOR_TABLES[0].min_data_version, 0);
        assert!(COLOR_TABLES
            .windows(2)
            .all(|w| w[0].min_data_version < w[1].min_data_version));
        // 26.3 is the newest embedded mapping (26.3 snapshot 1 = 4998, the
        // 26.3 release is 5023).
        let newest = COLOR_TABLES.last().unwrap();
        assert_eq!(newest.version, "26.3");
        assert!(newest.min_data_version <= 5023);
    }

    #[test]
    fn loads_all_color_tables() {
        for spec in COLOR_TABLES {
            let table = match spec.source {
                ColorSource::Json(json) => ColorTable::load(json, COLOR_PROPERTIES)
                    .unwrap_or_else(|e| panic!("failed to load {} table: {e}", spec.version)),
                ColorSource::LegacyJson(json) => ColorTable::load_legacy(json, COLOR_PROPERTIES)
                    .unwrap_or_else(|e| {
                        panic!("failed to load legacy {} table: {e}", spec.version)
                    }),
                ColorSource::PreFlattening => {
                    ColorTable::load_pre_flattening(COLORS_1_9, BIOMES_1_9)
                        .unwrap_or_else(|e| panic!("failed to load CSV table: {e}"))
                }
            };
            match spec.source {
                ColorSource::Json(_) => assert!(table.biome_count() > 0, "{}", spec.version),
                ColorSource::LegacyJson(_) => {
                    // Biome tints are keyed by numeric id.
                    assert_ne!(table.legacy_biome(1).grass, 0, "{}", spec.version);
                    assert!(table.is_known("minecraft:grass_block"), "{}", spec.version);
                }
                ColorSource::PreFlattening => {
                    assert!(!table.is_known("minecraft:grass_block"));
                }
            }
        }

        // Pre-flattening (1.9-1.12) blocks are keyed by numeric id, not name.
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
    fn knows_air_and_reports_unknown_blocks() {
        let table = ColorTable::load(COLORS_26_3, COLOR_PROPERTIES).unwrap();
        // Air has no entry in the color map but is described by
        // color_properties.json, so it must not be reported as unknown.
        assert!(table.is_known("minecraft:air"));
        assert!(table.is_known("minecraft:stone"));
        assert!(!table.is_known("minecraft:not_a_real_block"));
        assert!(!table.is_known(""));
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
