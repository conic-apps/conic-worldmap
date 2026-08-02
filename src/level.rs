//! level.dat parsing.
//!
//! `level.dat` is a gzip-compressed NBT file whose root compound holds a
//! `Data` compound with world metadata (DataVersion, spawn point, name, ...).

use std::io::Read;
use std::path::Path;

use crate::error::WorldError;
use crate::nbt::{self, Nbt};

/// World metadata extracted from level.dat.
#[derive(Debug, Clone)]
pub struct LevelInfo {
    /// Minecraft data version of the world.
    pub data_version: i32,
    pub spawn_x: i32,
    pub spawn_z: i32,
    pub level_name: Option<String>,
    pub game_type: i32,
    pub version_name: Option<String>,
}

impl LevelInfo {
    /// Parses the raw, gzip-compressed level.dat bytes.
    pub fn parse(data: &[u8]) -> Result<LevelInfo, WorldError> {
        let mut decoder = flate2::read::GzDecoder::new(data);
        let mut raw = Vec::new();
        decoder
            .read_to_end(&mut raw)
            .map_err(|e| WorldError::Region(format!("failed to decompress level.dat: {e}")))?;
        let (_, root) = nbt::read(&raw).map_err(WorldError::Nbt)?;
        LevelInfo::from_nbt(&root)
    }

    /// Loads and parses `world_dir/level.dat`.
    pub fn load(world_dir: &Path) -> Result<LevelInfo, WorldError> {
        let path = world_dir.join("level.dat");
        let data = std::fs::read(&path).map_err(WorldError::Io)?;
        LevelInfo::parse(&data)
    }

    fn from_nbt(root: &Nbt) -> Result<LevelInfo, WorldError> {
        let data = root
            .get("Data")
            .ok_or_else(|| WorldError::Nbt("level.dat missing Data compound".to_string()))?;

        let data_version = data
            .get("DataVersion")
            .and_then(|n| n.as_i32())
            .ok_or_else(|| WorldError::Nbt("level.dat missing DataVersion".to_string()))?;
        let spawn_x = data
            .get("SpawnX")
            .and_then(|n| n.as_i32())
            .or_else(|| spawn_axis(data, 0))
            .unwrap_or(0);
        let spawn_z = data
            .get("SpawnZ")
            .and_then(|n| n.as_i32())
            .or_else(|| spawn_axis(data, 2))
            .unwrap_or(0);
        let level_name = data
            .get("LevelName")
            .and_then(|n| n.as_str())
            .map(|s| s.to_string());
        let game_type = data.get("GameType").and_then(|n| n.as_i32()).unwrap_or(0);
        let version_name = data
            .get("Version")
            .and_then(|v| v.get("Name"))
            .and_then(|n| n.as_str())
            .map(|s| s.to_string());

        Ok(LevelInfo {
            data_version,
            spawn_x,
            spawn_z,
            level_name,
            game_type,
            version_name,
        })
    }
}

/// Reads one axis from the new-style `spawn.pos` list introduced in 26.x
/// (coordinates may be stored as ints or floats).
fn spawn_axis(data: &Nbt, index: usize) -> Option<i32> {
    let pos = data.get("spawn")?.get("pos")?.as_list()?;
    let value = pos.get(index)?;
    value.as_i32().or_else(|| value.as_f64().map(|v| v as i32))
}
