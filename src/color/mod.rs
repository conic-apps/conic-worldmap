//! Color mapping tables.
//!
//! Parses MCA Selector style color mapping JSON (per Minecraft version) plus
//! the shared `color_properties.json`, and turns a block name + properties
//! into a renderable color with biome tint information.
//!
//! The reference data lives in `src/mapping/` and was generated from the
//! vanilla Minecraft client (average top-texture color per block state plus
//! biome temperature/downfall tint maps), see MCA Selector's mapping
//! generator for details.

mod base64;

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::error::WorldError;

/// Which biome tint should be multiplied into a block's base color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TintKind {
    None,
    Grass,
    Foliage,
    Water,
    DryFoliage,
}

/// A resolved, render-ready description of a single block state.
#[derive(Clone, Copy, Debug)]
pub struct BlockDef {
    /// Base color, `0xRRGGBB` (alpha applied separately during rendering).
    pub color: u32,
    /// Biome tint to apply on top of the base color.
    pub tint: TintKind,
    pub transparent: bool,
    pub water: bool,
    /// Foliage marker (used by the caves renderer in MCA Selector).
    pub foliage: bool,
}

/// Tint colors of a single biome.
#[derive(Clone, Copy, Debug, Default)]
pub struct BiomeDef {
    pub grass: u32,
    pub foliage: u32,
    pub water: u32,
    pub dry_foliage: u32,
}

/// Multiplies two colors channel-wise, the way vanilla tinting works:
/// `base * tint / 255` per channel.
pub fn apply_tint(base: u32, tint: u32) -> u32 {
    let r = ((tint >> 16 & 0xFF) * (base >> 16 & 0xFF)) >> 8;
    let g = ((tint >> 8 & 0xFF) * (base >> 8 & 0xFF)) >> 8;
    let b = ((tint & 0xFF) * (base & 0xFF)) >> 8;
    (r << 16) | (g << 8) | b
}

/// Biome index used to signal "unknown biome" in chunk palettes.
pub const UNKNOWN_BIOME: u16 = u16::MAX;

/// Default tints used when a biome is unknown (vanilla plains colors).
const DEFAULT_GRASS_TINT: u32 = 0x91bd59;
const DEFAULT_FOLIAGE_TINT: u32 = 0x77ab2f;
const DEFAULT_WATER_TINT: u32 = 0x3f76e4;

impl BiomeDef {
    /// Resolves the tint color for a tint kind, falling back to the foliage
    /// tint for dry foliage and the plains default when unset.
    pub fn tint(&self, kind: TintKind) -> u32 {
        match kind {
            TintKind::Grass => {
                if self.grass == 0 {
                    DEFAULT_GRASS_TINT
                } else {
                    self.grass
                }
            }
            TintKind::Foliage => {
                if self.foliage == 0 {
                    DEFAULT_FOLIAGE_TINT
                } else {
                    self.foliage
                }
            }
            TintKind::Water => {
                if self.water == 0 {
                    DEFAULT_WATER_TINT
                } else {
                    self.water
                }
            }
            TintKind::DryFoliage => {
                if self.dry_foliage != 0 {
                    self.dry_foliage
                } else {
                    self.tint(TintKind::Foliage)
                }
            }
            TintKind::None => 0xFFFFFF,
        }
    }
}

/// A parsed color mapping table for one Minecraft version.
#[derive(Debug)]
pub struct ColorTable {
    /// Block name -> per-state color definitions.
    blocks: HashMap<String, StateColors>,
    /// property -> value -> bit index, used to encode per-state colors.
    state_maps: HashMap<String, HashMap<String, u16>>,
    /// Transparent block names (runtime sets from color_properties.json).
    transparent: Vec<String>,
    water: Vec<String>,
    foliage: Vec<String>,
    /// Biome name -> tints, kept sorted so indices are stable & deterministic.
    biomes: Vec<(String, BiomeDef)>,
    /// Every block name the table can render without falling back to white:
    /// the color-map keys plus the runtime-only names from
    /// `color_properties.json` (air, water, leaves, ...).
    known: HashSet<String>,
    /// Tints keyed by numeric biome id (Minecraft 1.9-1.17 used integer biome
    /// ids instead of namespaced names). Indexed by biome id, `None` = no tint
    /// data for that id.
    legacy_biomes: Option<Vec<Option<BiomeDef>>>,
    /// Pre-flattening (1.9-1.12) block colors keyed by `(block_id << 4) | data`.
    legacy_blocks: Option<HashMap<u16, BlockDef>>,
}

#[derive(Debug)]
enum StateColors {
    /// A single color for all states of the block.
    Single(BlockDef),
    /// Per-property-state colors plus a fallback default.
    Multi {
        states: HashMap<Vec<u16>, BlockDef>,
        default: BlockDef,
    },
}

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

    /// Loads the pre-flattening block/bimoe CSVs (Minecraft 1.9-1.12).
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
        })
    }

    /// Whether the table can color a block without falling back to white.
    ///
    /// Unknown blocks are what [`crate::RenderResult::unknown_blocks`] reports:
    /// blocks added after the embedded table for the world's version, or a
    /// palette encoding this build does not understand (an empty name).
    pub fn is_known(&self, name: &str) -> bool {
        !name.is_empty() && self.known.contains(name)
    }

    /// Resolves a block (name + optional properties) into a render block.
    pub fn resolve_block(&self, name: &str, properties: &[(&str, &str)]) -> BlockDef {
        let def = match self.blocks.get(name) {
            Some(StateColors::Single(def)) => Some(*def),
            Some(StateColors::Multi { states, default }) => {
                let bits = state_bits(properties, &self.state_maps);
                match states.get(&bits) {
                    Some(def) => Some(*def),
                    None => Some(*default),
                }
            }
            None => None,
        };

        let mut def = def.unwrap_or(BlockDef {
            color: 0xFFFFFF,
            tint: TintKind::None,
            transparent: false,
            water: false,
            foliage: false,
        });

        // The runtime sets from color_properties.json take precedence.
        def.transparent = self.transparent.iter().any(|t| t == name);
        def.water = self.water.iter().any(|t| t == name);
        def.foliage = self.foliage.iter().any(|t| t == name);
        def
    }

    /// Resolves a biome name into an index usable with [`ColorTable::biome`].
    pub fn resolve_biome(&self, name: &str) -> u16 {
        self.biomes
            .binary_search_by(|(n, _)| n.as_str().cmp(name))
            .map(|i| i as u16)
            .unwrap_or(UNKNOWN_BIOME)
    }

    /// Returns the tint definition for a biome index.
    pub fn biome(&self, index: u16) -> BiomeDef {
        self.biomes
            .get(index as usize)
            .map(|(_, b)| *b)
            .unwrap_or_default()
    }

    /// Returns the tint definition for a numeric biome id (1.9-1.17 worlds).
    pub fn legacy_biome(&self, id: u8) -> BiomeDef {
        self.legacy_biomes
            .as_ref()
            .and_then(|biomes| biomes.get(id as usize))
            .and_then(|b| *b)
            .unwrap_or_default()
    }

    /// Resolves a pre-flattening block key `(block_id << 4) | data` into a
    /// render block (1.9-1.12 worlds). Unknown keys render opaque black,
    /// matching MCA Selector's fallback.
    pub fn resolve_legacy_block(&self, key: u16) -> BlockDef {
        match self.legacy_blocks.as_ref().and_then(|m| m.get(&key)) {
            Some(def) => *def,
            None => BlockDef {
                color: 0,
                tint: TintKind::None,
                transparent: false,
                water: false,
                foliage: false,
            },
        }
    }

    /// Number of registered biomes.
    pub fn biome_count(&self) -> usize {
        self.biomes.len()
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

/// Encodes a block's property list into the bit set used by per-state colors.
fn state_bits(
    properties: &[(&str, &str)],
    state_maps: &HashMap<String, HashMap<String, u16>>,
) -> Vec<u16> {
    let mut bits: Vec<u16> = Vec::new();
    for (key, value) in properties {
        if let Some(values) = state_maps.get(*key) {
            if let Some(bit) = values.get(*value) {
                bits.push(*bit);
            }
        }
    }
    bits.sort_unstable();
    bits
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
    fn apply_tint_matches_vanilla() {
        // vanilla uses (a*b)>>8 per channel: 255*255>>8 = 254
        assert_eq!(apply_tint(0xFFFFFF, 0xFFFFFF), 0xFEFEFE);
        // grass block grey (0x939393) * plains grass (0x91bd59)
        // r: 0x93*0x91>>8 = 0x53, g: 0x93*0xbd>>8 = 0x6c, b: 0x93*0x59>>8 = 0x33
        assert_eq!(apply_tint(0x939393, 0x91bd59), 0x536c33);
    }

    #[test]
    fn load_real_color_table() {
        let colors = include_str!("../mapping/java_1_18/colors_21w37a.json");
        let properties = include_str!("../mapping/color_properties.json");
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
        assert_ne!(plains, UNKNOWN_BIOME);
        assert_eq!(table.biome(plains).grass, 0x91bd59);
    }
}
