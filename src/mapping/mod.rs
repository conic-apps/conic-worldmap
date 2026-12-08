//! Mapping adapters.
//!
//! The color model lives in [`crate::color`] and knows nothing about files or
//! serialization formats. This module contains the adapters that turn external
//! data into that model:
//!
//! - [`json`] parses the per-version MCA Selector color JSON (also used by the
//!   legacy `ColorTable::load*` constructors),
//! - [`csv`] parses the pre-flattening 1.9-1.12 block/biome CSVs,
//! - [`embedded`] selects the mapping for a world's `DataVersion`.
//!
//! Data format details (JSON, compression, version ranges) stay here so the
//! renderer and the color model do not depend on them.

pub(crate) mod csv;
pub(crate) mod embedded;
pub(crate) mod json;
