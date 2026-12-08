//! Decoder for the per-version color mapping JSON.
//!
//! This is an adapter: it knows the MCA Selector JSON layout (base64 Java
//! `BitSet` state keys, property tint bitmasks, numeric or namespaced biome
//! tints) and turns it into the dependency-free [`ColorTable`] model.
//!
//! The `ColorTable::load*` constructors live here as well, so the inner color
//! model stays free of `serde_json` and base64 decoding.

mod base64;

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::color::{BiomeDef, BlockDef, ColorTable, StateColors, TintKind};
use crate::error::WorldError;

// BlockColor.properties bits (from the JSON).
const PROP_GRASS_TINT: u64 = 0x02;
const PROP_FOLIAGE_TINT: u64 = 0x04;
const PROP_WATER: u64 = 0x08;
const PROP_DRY_FOLIAGE_TINT: u64 = 0x80;

// Pre-flattening (1.9-1.12) block ids that receive a biome tint, from MCA
// Selector's ColorMapping_15w32a.
const LEGACY_GRASS_IDS: &[u16] = &[2, 31, 104, 105, 175];
const LEGACY_FOLIAGE_IDS: &[u16] = &[18, 106, 161];
const LEGACY_WATER_IDS: &[u16] = &[8, 9];
const LEGACY_TRANSPARENT_IDS: &[u16] = &[0, 166, 217];

impl ColorTable {
    /// Loads the color table from the raw JSON contents (1.18+, namespaced
    /// biome tints).
    pub fn load(colors_json: &str, properties_json: &str) -> Result<ColorTable, WorldError> {
        Self::load_json(colors_json, properties_json, false)
    }

    /// Loads a pre-flattening color table whose tints are keyed by numeric
    /// biome id (Minecraft 1.13-1.17).
    pub fn load_legacy(colors_json: &str, properties_json: &str) -> Result<ColorTable, WorldError> {
        Self::load_json(colors_json, properties_json, true)
    }

    /// Loads the pre-flattening block/biome CSVs (Minecraft 1.9-1.12).
    pub fn load_pre_flattening(
        colors_csv: &str,
        biome_csv: &str,
    ) -> Result<ColorTable, WorldError> {
        let mut legacy_blocks = HashMap::new();
        for (line_no, line) in colors_csv.lines().enumerate() {
            let mut fields = line.split(';');
            let id = parse_csv_u16(fields.next(), "block id", line_no)?;
            let data = parse_csv_u16(fields.next(), "block data", line_no)?;
            let hex = fields.next().ok_or_else(|| {
                WorldError::Color(format!("colors.csv line {} missing color", line_no))
            })?;
            let color = u32::from_str_radix(hex, 16).map_err(|_| {
                WorldError::Color(format!("colors.csv line {} invalid hex '{hex}'", line_no))
            })?;
            let tint = if LEGACY_GRASS_IDS.contains(&id) {
                TintKind::Grass
            } else if LEGACY_FOLIAGE_IDS.contains(&id) {
                TintKind::Foliage
            } else if LEGACY_WATER_IDS.contains(&id) {
                TintKind::Water
            } else {
                TintKind::None
            };
            let def = BlockDef {
                color,
                tint,
                transparent: LEGACY_TRANSPARENT_IDS.contains(&id),
                water: LEGACY_WATER_IDS.contains(&id),
                foliage: LEGACY_FOLIAGE_IDS.contains(&id),
            };
            legacy_blocks.insert((id << 4) | data, def);
        }

        let mut legacy_biomes: Vec<Option<BiomeDef>> = (0..256).map(|_| None).collect();
        for (line_no, line) in biome_csv.lines().enumerate() {
            let mut fields = line.split(';');
            let id = parse_csv_u16(fields.next(), "biome id", line_no)? as usize;
            let def = parse_biome_fields(&mut fields, line_no)?;
            if let Some(slot) = legacy_biomes.get_mut(id) {
                *slot = Some(def);
            }
        }

        Ok(ColorTable {
            blocks: HashMap::new(),
            state_maps: HashMap::new(),
            transparent: Vec::new(),
            water: Vec::new(),
            foliage: Vec::new(),
            biomes: Vec::new(),
            known: HashSet::new(),
            legacy_biomes: Some(legacy_biomes),
            legacy_blocks: Some(legacy_blocks),
            id: ColorTable::next_id(),
        })
    }

    fn load_json(
        colors_json: &str,
        properties_json: &str,
        legacy_tints: bool,
    ) -> Result<ColorTable, WorldError> {
        let colors: Value = serde_json::from_str(colors_json)
            .map_err(|e| WorldError::Color(format!("failed to parse colors json: {e}")))?;
        let properties: Value = serde_json::from_str(properties_json).map_err(|e| {
            WorldError::Color(format!("failed to parse color properties json: {e}"))
        })?;

        let state_maps = parse_states(colors.get("states"))?;
        let blocks = parse_block_states(colors.get("colors"))?;
        let (biomes, legacy_biomes) = if legacy_tints {
            (Vec::new(), Some(parse_legacy_biomes(colors.get("tints"))?))
        } else {
            let mut biomes = parse_biomes(colors.get("tints"))?;
            // Sort by name so indices are deterministic.
            biomes.sort_by(|a, b| a.0.cmp(&b.0));
            (biomes, None)
        };

        if !legacy_tints && !biomes.iter().any(|(n, _)| n == "minecraft:plains") {
            return Err(WorldError::Color(
                "missing minecraft:plains biome tint".to_string(),
            ));
        }

        let transparent = parse_string_list(properties.get("transparent"));
        let water = parse_string_list(properties.get("water"));
        let foliage = parse_string_list(properties.get("foliage"));

        // Air and a few special blocks have no entry in the color map; they
        // are described entirely by `color_properties.json` and must not be
        // reported as unknown.
        let mut known: HashSet<String> = blocks.keys().cloned().collect();
        known.extend(transparent.iter().cloned());
        known.extend(water.iter().cloned());
        known.extend(foliage.iter().cloned());

        Ok(ColorTable {
            blocks,
            state_maps,
            transparent,
            water,
            foliage,
            biomes,
            known,
            legacy_biomes,
            legacy_blocks: None,
            id: ColorTable::next_id(),
        })
    }
}

/// Parses a `u16` CSV field with an error message.
fn parse_csv_u16(field: Option<&str>, what: &str, line: usize) -> Result<u16, WorldError> {
    field
        .ok_or_else(|| WorldError::Color(format!("csv line {} missing {what}", line)))?
        .trim()
        .parse()
        .map_err(|_| WorldError::Color(format!("csv line {} invalid {what}", line)))
}

/// Parses the 3-4 tint colors that follow a biome id in `biome_colors.csv`.
fn parse_biome_fields(
    fields: &mut dyn Iterator<Item = &str>,
    line: usize,
) -> Result<BiomeDef, WorldError> {
    let mut parse = |what: &str| -> Result<u32, WorldError> {
        let hex = fields
            .next()
            .ok_or_else(|| {
                WorldError::Color(format!("biome_colors.csv line {line} missing {what}"))
            })?
            .trim();
        u32::from_str_radix(hex, 16).map_err(|_| {
            WorldError::Color(format!(
                "biome_colors.csv line {line} invalid {what} color '{hex}'"
            ))
        })
    };
    Ok(BiomeDef {
        grass: parse("grass")?,
        foliage: parse("foliage")?,
        water: parse("water")?,
        dry_foliage: 0,
    })
}

fn parse_states(
    value: Option<&Value>,
) -> Result<HashMap<String, HashMap<String, u16>>, WorldError> {
    let mut out = HashMap::new();
    let value =
        value.ok_or_else(|| WorldError::Color("colors json missing 'states'".to_string()))?;
    let obj = value
        .as_object()
        .ok_or_else(|| WorldError::Color("'states' is not an object".to_string()))?;
    for (property, values) in obj {
        let values = values
            .as_object()
            .ok_or_else(|| WorldError::Color(format!("state '{property}' is not an object")))?;
        let mut map = HashMap::new();
        for (value, bit) in values {
            let bit = bit
                .as_u64()
                .ok_or_else(|| WorldError::Color("state bit is not an integer".to_string()))?;
            map.insert(value.clone(), bit as u16);
        }
        out.insert(property.clone(), map);
    }
    Ok(out)
}

fn parse_block_states(value: Option<&Value>) -> Result<HashMap<String, StateColors>, WorldError> {
    let mut out = HashMap::new();
    let value =
        value.ok_or_else(|| WorldError::Color("colors json missing 'colors'".to_string()))?;
    let obj = value
        .as_object()
        .ok_or_else(|| WorldError::Color("'colors' is not an object".to_string()))?;
    for (name, entry) in obj {
        let def = if entry.is_string() {
            StateColors::Single(parse_block_def(entry)?)
        } else {
            let obj = entry
                .as_object()
                .ok_or_else(|| WorldError::Color(format!("block color '{name}' is invalid")))?;
            if let Some(states) = obj.get("states") {
                // Per-state colors: keys are base64-encoded Java BitSets.
                let states_obj = states.as_object().ok_or_else(|| {
                    WorldError::Color(format!("block color states '{name}' is invalid"))
                })?;
                let mut state_colors = HashMap::new();
                for (encoded, color) in states_obj {
                    let bits = base64::decode_bit_set(encoded)?;
                    state_colors.insert(bits, parse_block_def(color)?);
                }
                let default =
                    match obj.get("default") {
                        Some(d) => parse_block_def(d)?,
                        None => state_colors.values().next().copied().ok_or_else(|| {
                            WorldError::Color(format!("no color for block '{name}'"))
                        })?,
                    };
                StateColors::Multi {
                    states: state_colors,
                    default,
                }
            } else {
                StateColors::Single(parse_block_def(entry)?)
            }
        };
        out.insert(name.clone(), def);
    }
    Ok(out)
}

fn parse_block_def(value: &Value) -> Result<BlockDef, WorldError> {
    if value.is_string() {
        let color = parse_hex(value)?;
        Ok(BlockDef {
            color,
            tint: TintKind::None,
            transparent: false,
            water: false,
            foliage: false,
        })
    } else {
        let obj = value
            .as_object()
            .ok_or_else(|| WorldError::Color("invalid block color".to_string()))?;
        let color = match obj.get("color") {
            Some(c) => parse_hex(c)?,
            None => 0xFFFFFF,
        };
        let props = obj.get("properties").and_then(|p| p.as_u64()).unwrap_or(0);
        let tint = if props & PROP_GRASS_TINT != 0 {
            TintKind::Grass
        } else if props & PROP_FOLIAGE_TINT != 0 {
            TintKind::Foliage
        } else if props & PROP_WATER != 0 {
            TintKind::Water
        } else if props & PROP_DRY_FOLIAGE_TINT != 0 {
            TintKind::DryFoliage
        } else {
            TintKind::None
        };
        Ok(BlockDef {
            color,
            tint,
            transparent: false,
            water: false,
            foliage: false,
        })
    }
}

fn parse_biomes(value: Option<&Value>) -> Result<Vec<(String, BiomeDef)>, WorldError> {
    let mut out = Vec::new();
    let value =
        value.ok_or_else(|| WorldError::Color("colors json missing 'tints'".to_string()))?;
    let obj = value
        .as_object()
        .ok_or_else(|| WorldError::Color("'tints' is not an object".to_string()))?;
    for (name, tints) in obj {
        out.push((name.clone(), parse_biome_def(tints)?));
    }
    Ok(out)
}

/// Parses tints keyed by numeric biome id (1.13-1.17 color tables).
fn parse_legacy_biomes(value: Option<&Value>) -> Result<Vec<Option<BiomeDef>>, WorldError> {
    let mut out: Vec<Option<BiomeDef>> = (0..256).map(|_| None).collect();
    let value =
        value.ok_or_else(|| WorldError::Color("colors json missing 'tints'".to_string()))?;
    let obj = value
        .as_object()
        .ok_or_else(|| WorldError::Color("'tints' is not an object".to_string()))?;
    for (id, tints) in obj {
        let id = id
            .parse::<usize>()
            .map_err(|_| WorldError::Color(format!("invalid biome id '{id}'")))?;
        if let Some(slot) = out.get_mut(id) {
            *slot = Some(parse_biome_def(tints)?);
        }
    }
    Ok(out)
}

fn parse_biome_def(tints: &Value) -> Result<BiomeDef, WorldError> {
    let arr = tints
        .as_array()
        .ok_or_else(|| WorldError::Color("biome tints is not an array".to_string()))?;
    let mut def = BiomeDef::default();
    if let Some(v) = arr.first() {
        def.grass = parse_hex(v)?;
    }
    if let Some(v) = arr.get(1) {
        def.foliage = parse_hex(v)?;
    }
    if let Some(v) = arr.get(2) {
        def.water = parse_hex(v)?;
    }
    if let Some(v) = arr.get(3) {
        def.dry_foliage = parse_hex(v)?;
    }
    Ok(def)
}

fn parse_string_list(value: Option<&Value>) -> Vec<String> {
    match value.and_then(|v| v.as_array()) {
        Some(arr) => arr
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect(),
        None => Vec::new(),
    }
}

fn parse_hex(value: &Value) -> Result<u32, WorldError> {
    let s = value
        .as_str()
        .ok_or_else(|| WorldError::Color("color is not a hex string".to_string()))?;
    u32::from_str_radix(s, 16).map_err(|_| WorldError::Color(format!("invalid hex color '{s}'")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_bit_set_basic() {
        // Java BitSet with bits {0, 8} -> bytes [0x01, 0x01] -> base64 "AQE="
        let bits = base64::decode_bit_set("AQE=").unwrap();
        assert_eq!(bits, vec![0, 8]);
    }

    #[test]
    fn decode_bit_set_leaf_states() {
        // BitSet with bits {0, 16, 48} -> bytes 01 00 01 00 00 00 01 -> base64 "AQABAAAAAQ=="
        let bits = base64::decode_bit_set("AQABAAAAAQ==").unwrap();
        assert_eq!(bits, vec![0, 16, 48]);
    }

    #[test]
    fn decode_bit_set_from_real_mapping() {
        // A real per-state key from colors_21w37a.json.
        let bits = base64::decode_bit_set("AgAAAAACAAAAAAAQ").unwrap();
        assert!(!bits.is_empty());
        assert!(bits.windows(2).all(|w| w[0] < w[1]), "sorted set bits");
    }

    #[test]
    fn load_real_color_table() {
        let colors = include_str!("../java_1_18/colors_21w37a.json");
        let properties = include_str!("../color_properties.json");
        let table = ColorTable::load(colors, properties).unwrap();

        let grass = table.resolve_block("minecraft:grass_block", &[]);
        assert_eq!(grass.tint, TintKind::Grass);
        assert!(!grass.transparent);
        assert!(!grass.water);

        let water = table.resolve_block("minecraft:water", &[]);
        assert!(water.water);
        assert_eq!(water.tint, TintKind::Water);

        let air = table.resolve_block("minecraft:air", &[]);
        assert!(air.transparent);

        // oak leaves: foliage tint depends on biome
        let oak = table.resolve_block("minecraft:oak_leaves", &[]);
        assert_eq!(oak.tint, TintKind::Foliage);

        // birch leaves use a static color (no biome tint)
        let birch = table.resolve_block("minecraft:birch_leaves", &[]);
        assert_eq!(birch.tint, TintKind::None);

        let plains = table.resolve_biome("minecraft:plains");
        assert_ne!(plains, crate::color::UNKNOWN_BIOME);
        assert_eq!(table.biome(plains).grass, 0x91bd59);
    }
}
