//! Embedded color mappings and version selection.
//!
//! A world's `DataVersion` only selects *which* color data to use; chunk and
//! world-layout parsing never depend on it. A world newer than every embedded
//! mapping falls back to the newest one, and blocks it cannot resolve are
//! reported through [`crate::RenderResult::unknown_blocks`].

use crate::color::ColorTable;
use crate::error::WorldError;

const COLORS_1_9: &str = include_str!("java_1_9/colors.csv");
const BIOMES_1_9: &str = include_str!("java_1_9/biome_colors.csv");
const COLOR_PROPERTIES: &str = include_str!("color_properties.json");

const COLORS_1_13: &str = include_str!("java_1_13/colors_17w47a.json");
const COLORS_1_14: &str = include_str!("java_1_14/colors_18w43a.json");
const COLORS_1_15: &str = include_str!("java_1_15/colors_19w34a.json");
const COLORS_1_16: &str = include_str!("java_1_16/colors_20w06a.json");
const COLORS_1_17: &str = include_str!("java_1_17/colors_20w45a.json");
const COLORS_1_18: &str = include_str!("java_1_18/colors_21w37a.json");
const COLORS_1_19: &str = include_str!("java_1_19/colors_22w11a.json");
const COLORS_1_20: &str = include_str!("java_1_20/colors_23w12a.json");
const COLORS_1_21: &str = include_str!("java_1_21/colors_24w18a.json");
const COLORS_1_21_5: &str = include_str!("java_1_21/colors_25w32a.json");
const COLORS_26_1: &str = include_str!("java_26/colors_26.1-snapshot-1.json");
const COLORS_26_2: &str = include_str!("java_26/colors_26.2-snapshot-1.json");
const COLORS_26_3: &str = include_str!("java_26/colors_26.3-snapshot-1.json");

/// The color data source for a world's data version.
#[derive(Debug)]
pub(crate) enum ColorSource {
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
pub(crate) struct ColorTableSpec {
    /// Lowest Minecraft DataVersion this mapping applies to.
    pub(crate) min_data_version: i32,
    /// Human-readable Minecraft version label, e.g. `"1.21.5"` or `"26.3"`.
    pub(crate) version: &'static str,
    pub(crate) source: ColorSource,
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

/// A color table together with the version information it was selected for.
#[derive(Debug)]
pub(crate) struct LoadedMapping {
    pub(crate) table: ColorTable,
    pub(crate) version: &'static str,
    pub(crate) min_data_version: i32,
}

/// Loads the embedded mapping for a world's `DataVersion`.
pub(crate) fn load(data_version: i32) -> Result<LoadedMapping, WorldError> {
    let spec = select_colors(data_version);
    let table = match spec.source {
        ColorSource::Json(json) => ColorTable::load(json, COLOR_PROPERTIES)?,
        ColorSource::LegacyJson(json) => ColorTable::load_legacy(json, COLOR_PROPERTIES)?,
        ColorSource::PreFlattening => ColorTable::load_pre_flattening(COLORS_1_9, BIOMES_1_9)?,
    };
    Ok(LoadedMapping {
        table,
        version: spec.version,
        min_data_version: spec.min_data_version,
    })
}

/// Picks the color mapping for a data version: the newest table whose
/// `min_data_version` is not above the world's. Worlds newer than every
/// embedded mapping fall back to the newest one, and any block it cannot
/// resolve is reported through [`crate::RenderResult::unknown_blocks`].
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
    use crate::color::TintKind;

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

    #[test]
    fn loads_mapping_with_version_metadata() {
        let mapping = load(5023).unwrap();
        assert_eq!(mapping.version, "26.3");
        assert_eq!(mapping.min_data_version, 4998);
        assert!(mapping.table.is_known("minecraft:stone"));
    }
}
