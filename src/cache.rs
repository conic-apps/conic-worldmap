//! LRU cache over parsed chunks, keyed by region file.
//!
//! Rendering visits chunk data repeatedly (e.g. when panning), so region
//! files stay open in memory once loaded, evicted least-recently-used.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::chunk::Chunk;
use crate::error::WorldError;
use crate::nbt;
use crate::region::{self, RegionPos};

/// A lazily populated set of chunks belonging to one region file.
#[derive(Debug)]
struct RegionEntry {
    /// One slot per chunk index (z*32 + x), `None` = empty or failed.
    chunks: Vec<Option<Arc<Chunk>>>,
}

impl RegionEntry {
    fn new() -> RegionEntry {
        RegionEntry {
            chunks: (0..1024).map(|_| None).collect(),
        }
    }
}

/// LRU cache over [`Chunk`]s grouped by region.
#[derive(Debug)]
pub struct RegionCache {
    region_dir: PathBuf,
    capacity: usize,
    entries: HashMap<RegionPos, RegionEntry>,
    order: VecDeque<RegionPos>,
}

impl RegionCache {
    pub fn new(region_dir: impl Into<PathBuf>) -> RegionCache {
        RegionCache {
            region_dir: region_dir.into(),
            capacity: 320,
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// Returns the parsed chunk at absolute chunk coords, or `None` if the
    /// region/chunk is missing or unreadable.
    pub fn chunk(&mut self, chunk_x: i32, chunk_z: i32) -> Option<Arc<Chunk>> {
        let region = RegionPos::from_block(chunk_x << 4, chunk_z << 4);
        let index = region.chunk_index(chunk_x, chunk_z);

        let region_dir = self.region_dir.clone();

        if !self.entries.contains_key(&region) {
            self.evict();
            self.entries.insert(region, RegionEntry::new());
        }
        if let Some(pos) = self.order.iter().position(|r| *r == region) {
            self.order.remove(pos);
        }
        self.order.push_back(region);

        let entry = self.entries.get_mut(&region).unwrap();
        if entry.chunks[index].is_none() {
            entry.chunks[index] = load_chunk(&region_dir, chunk_x, chunk_z);
        }
        entry.chunks[index].clone()
    }

    fn evict(&mut self) {
        while self.entries.len() >= self.capacity {
            let oldest = match self.order.pop_front() {
                Some(region) => region,
                None => return,
            };
            self.entries.remove(&oldest);
        }
    }
}

fn load_chunk(region_dir: &Path, chunk_x: i32, chunk_z: i32) -> Option<Arc<Chunk>> {
    let raw = match region::read_chunk_nbt(region_dir, chunk_x, chunk_z) {
        Ok(Some(raw)) => raw,
        Ok(None) => return None,
        Err(_) => return None,
    };
    let (_, root) = match nbt::read(&raw) {
        Ok(root) => root,
        Err(_) => return None,
    };
    match Chunk::parse(&root) {
        Ok(chunk) => Some(Arc::new(chunk)),
        Err(_) => None,
    }
}

/// Returns a human-readable error for missing/unreadable worlds.
pub fn ensure_world_dir(path: &std::path::Path) -> Result<(), WorldError> {
    if !path.is_dir() {
        return Err(WorldError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("{} is not a directory", path.display()),
        )));
    }
    Ok(())
}
