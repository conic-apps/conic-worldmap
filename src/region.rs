//! MCA region file reading.
//!
//! A region file covers a 32x32 chunk area. Its 8192-byte header holds 1024
//! chunk offsets (24-bit sector offset + 8-bit sector count) followed by 1024
//! timestamps. Chunk payloads are length-prefixed and compressed.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use crate::error::WorldError;

/// Size of a region file header in bytes (1024 offsets + 1024 timestamps).
const HEADER_SIZE: usize = 8192;
/// Sector size in bytes.
const SECTOR_SIZE: usize = 4096;

/// Region coordinate pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RegionPos {
    pub x: i32,
    pub z: i32,
}

impl RegionPos {
    pub fn from_block(block_x: i32, block_z: i32) -> RegionPos {
        RegionPos {
            x: block_x >> 9,
            z: block_z >> 9,
        }
    }

    pub fn region_path(&self, region_dir: &Path) -> std::path::PathBuf {
        region_dir.join(format!("r.{}.{}.mca", self.x, self.z))
    }

    /// Index of a chunk (absolute coords) within this region.
    pub fn chunk_index(&self, chunk_x: i32, chunk_z: i32) -> usize {
        ((chunk_z & 31) * 32 + (chunk_x & 31)) as usize
    }
}

/// Compression used for a chunk payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    Gzip,
    Zlib,
    Uncompressed,
    Lz4,
}

impl Compression {
    fn from_byte(byte: u8) -> Option<Compression> {
        match byte {
            1 => Some(Compression::Gzip),
            2 => Some(Compression::Zlib),
            3 => Some(Compression::Uncompressed),
            4 => Some(Compression::Lz4),
            _ => None,
        }
    }
}

/// Reads a single chunk's NBT bytes out of a region file.
///
/// Returns `Ok(None)` when the chunk is not present in the file.
pub fn read_chunk_nbt(
    region_dir: &Path,
    chunk_x: i32,
    chunk_z: i32,
) -> Result<Option<Vec<u8>>, WorldError> {
    let region = RegionPos::from_block(chunk_x << 4, chunk_z << 4);
    let path = region.region_path(region_dir);
    let mut file = match File::open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(WorldError::Io(e)),
    };

    let file_len = file.metadata().map_err(WorldError::Io)?.len() as usize;
    if file_len < HEADER_SIZE {
        return Ok(None);
    }

    let index = region.chunk_index(chunk_x, chunk_z);
    let header_offset = index * 4;

    let mut header = [0u8; 8];
    file.seek(SeekFrom::Start(header_offset as u64))
        .map_err(WorldError::Io)?;
    file.read_exact(&mut header).map_err(WorldError::Io)?;

    let offset = (header[0] as usize) << 16 | (header[1] as usize) << 8 | header[2] as usize;
    if offset == 0 {
        return Ok(None);
    }

    let sector = offset * SECTOR_SIZE;
    if sector + 5 > file_len {
        return Err(WorldError::Region(format!(
            "chunk {chunk_x},{chunk_z} offset out of bounds"
        )));
    }

    let mut length_buf = [0u8; 5];
    file.seek(SeekFrom::Start(sector as u64))
        .map_err(WorldError::Io)?;
    file.read_exact(&mut length_buf).map_err(WorldError::Io)?;

    let length =
        u32::from_be_bytes([length_buf[0], length_buf[1], length_buf[2], length_buf[3]]) as usize;
    let compression = Compression::from_byte(length_buf[4])
        .ok_or_else(|| WorldError::Region(format!("unknown compression type {}", length_buf[4])))?;

    if length > 4096 * 255 || length == 0 {
        return Err(WorldError::Region(format!(
            "chunk {chunk_x},{chunk_z} has invalid length {length}"
        )));
    }

    let mut compressed = vec![0u8; length - 1];
    file.read_exact(&mut compressed).map_err(WorldError::Io)?;

    decompress(compression, &compressed).map(Some)
}

fn decompress(compression: Compression, data: &[u8]) -> Result<Vec<u8>, WorldError> {
    match compression {
        Compression::Gzip => {
            let mut decoder = flate2::read::GzDecoder::new(data);
            let mut out = Vec::with_capacity(data.len() * 4);
            decoder
                .read_to_end(&mut out)
                .map_err(|e| WorldError::Region(format!("gzip decompression failed: {e}")))?;
            Ok(out)
        }
        Compression::Zlib => {
            let mut decoder = flate2::read::ZlibDecoder::new(data);
            let mut out = Vec::with_capacity(data.len() * 4);
            decoder
                .read_to_end(&mut out)
                .map_err(|e| WorldError::Region(format!("zlib decompression failed: {e}")))?;
            Ok(out)
        }
        Compression::Uncompressed => Ok(data.to_vec()),
        Compression::Lz4 => {
            // jpountz LZ4 block stream: magic(4) + token(1) + descriptor(1) +
            // compressionLevel(1), then (compressedSize:4, uncompressedSize:4,
            // data) blocks, terminated by compressedSize == 0.
            if data.len() < 7
                || u32::from_be_bytes([data[0], data[1], data[2], data[3]]) != 0x184D2204
            {
                return Err(WorldError::Region("lz4: not a block stream".to_string()));
            }
            let mut out = Vec::new();
            let mut pos = 7;
            while pos + 8 <= data.len() {
                let compressed_size =
                    u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]])
                        as usize;
                pos += 4;
                let uncompressed_size =
                    u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]])
                        as usize;
                pos += 4;
                if compressed_size == 0 {
                    break;
                }
                if pos + compressed_size > data.len() {
                    return Err(WorldError::Region("lz4: truncated block".to_string()));
                }
                let block = &data[pos..pos + compressed_size];
                pos += compressed_size;
                let block_out = lz4_flex::block::decompress(block, uncompressed_size)
                    .map_err(|e| WorldError::Region(format!("lz4 decompression failed: {e}")))?;
                out.extend_from_slice(&block_out);
            }
            Ok(out)
        }
    }
}
