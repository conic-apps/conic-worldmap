//! Error type for world map operations.

use std::fmt;

/// Errors that can occur while opening a world or rendering a map.
#[derive(Debug)]
pub enum WorldError {
    /// Underlying I/O failure (missing file, unreadable file, ...).
    Io(std::io::Error),
    /// Invalid or malformed NBT data.
    Nbt(String),
    /// A region / chunk could not be parsed.
    Region(String),
    /// The world version is not supported by this build.
    Unsupported(String),
    /// Color mapping data is missing or malformed.
    Color(String),
    /// Invalid arguments to a public API call.
    InvalidArgument(String),
}

impl fmt::Display for WorldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WorldError::Io(e) => write!(f, "i/o error: {e}"),
            WorldError::Nbt(msg) => write!(f, "invalid NBT data: {msg}"),
            WorldError::Region(msg) => write!(f, "region parse error: {msg}"),
            WorldError::Unsupported(msg) => write!(f, "unsupported: {msg}"),
            WorldError::Color(msg) => write!(f, "color mapping error: {msg}"),
            WorldError::InvalidArgument(msg) => write!(f, "invalid argument: {msg}"),
        }
    }
}

impl std::error::Error for WorldError {}

impl From<std::io::Error> for WorldError {
    fn from(e: std::io::Error) -> Self {
        WorldError::Io(e)
    }
}
