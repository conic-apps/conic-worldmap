//! Decodes the base64-encoded Java `BitSet`s used as keys in the
//! per-state color entries of the mapping JSON files.
//!
//! Java's `BitSet.toByteArray()` writes bits little-endian: bit `i` lives in
//! byte `i / 8` at bit position `i % 8`. The decoded bytes are then base64
//! encoded. Here we reconstruct the list of set bit indices, which is the
//! "state bits" set used to look up a block state's color.

use crate::error::WorldError;

pub fn decode_bit_set(encoded: &str) -> Result<Vec<u16>, WorldError> {
    let bytes = base64_decode(encoded)?;
    let mut bits = Vec::new();
    for (byte_index, byte) in bytes.iter().enumerate() {
        for bit in 0..8 {
            if byte & (1 << bit) != 0 {
                bits.push((byte_index * 8 + bit) as u16);
            }
        }
    }
    Ok(bits)
}

fn base64_decode(encoded: &str) -> Result<Vec<u8>, WorldError> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(encoded.len() / 4 * 3);
    let bytes = encoded.as_bytes();
    let mut buf: u32 = 0;
    let mut nbits = 0u32;
    for &c in bytes {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return Err(WorldError::Color(format!("invalid base64 character: {c}"))),
        };
        buf = (buf << 6) | value as u32;
        nbits += 6;
        if nbits >= 8 {
            nbits -= 8;
            out.push((buf >> nbits) as u8);
        }
    }
    debug_assert!(ALPHABET.len() == 64, "invalid base64 alphabet length");
    let _ = ALPHABET;
    Ok(out)
}
