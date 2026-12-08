//! End-to-end regression tests for chunk palette encodings.
//!
//! Each test writes a tiny synthetic world save to a temp directory, so no
//! external fixtures are needed. They guard the palette decoding paths:
//!
//! - 1.13–26.2 `{Name, Properties}`,
//! - 26.3 string palettes (whole section in default state),
//! - 26.3 `{"": id}` default-state wrappers in a mixed palette,
//! - 26.3 `{id, properties}` entries with stored state,
//!
//! plus the unknown-block reporting that makes undecodable palettes visible
//! instead of silent white terrain.

use std::io::Write;
use std::path::{Path, PathBuf};

use conic_worldmap::{
    ColorTable, RegionCache, RenderOptions, RenderRequest, WorldMap, UNPARSED_PALETTE_ENTRY,
};

const TAG_BYTE: u8 = 1;
const TAG_INT: u8 = 3;
const TAG_STRING: u8 = 8;
const TAG_LIST: u8 = 9;
const TAG_COMPOUND: u8 = 10;

// --- minimal NBT writer (only the tags these fixtures need) ---------------

fn nbt_string(value: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + value.len());
    out.extend_from_slice(&(value.len() as u16).to_be_bytes());
    out.extend_from_slice(value.as_bytes());
    out
}

/// A named tag: `tag_id`, name, payload.
fn tag(tag_id: u8, name: &str, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![tag_id];
    out.extend_from_slice(&nbt_string(name));
    out.extend_from_slice(payload);
    out
}

/// Compound payload (list of named tags, terminated by `TAG_End`).
fn compound(fields: &[Vec<u8>]) -> Vec<u8> {
    let mut out: Vec<u8> = fields.concat();
    out.push(0);
    out
}

fn int_payload(value: i32) -> Vec<u8> {
    value.to_be_bytes().to_vec()
}

fn string_payload(value: &str) -> Vec<u8> {
    nbt_string(value)
}

/// List payload (element type, list of bare element payloads).
fn list_payload(element: u8, items: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![element];
    out.extend_from_slice(&(items.len() as i32).to_be_bytes());
    for item in items {
        out.extend_from_slice(item);
    }
    out
}

fn root(fields: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![TAG_COMPOUND];
    out.extend_from_slice(&nbt_string(""));
    out.extend_from_slice(&compound(fields));
    out
}

// --- synthetic world save -------------------------------------------------

/// A modern (1.18+) chunk with one all-stone section and a plains biome.
/// `palette` is the raw payload of `block_states.palette`.
fn stone_chunk(chunk_x: i32, chunk_z: i32, palette: Vec<u8>) -> Vec<u8> {
    let biomes = compound(&[tag(
        TAG_LIST,
        "palette",
        &list_payload(TAG_STRING, &[string_payload("minecraft:plains")]),
    )]);
    let section = compound(&[
        tag(TAG_BYTE, "Y", &[0]),
        tag(
            TAG_COMPOUND,
            "block_states",
            &compound(&[tag(TAG_LIST, "palette", &palette)]),
        ),
        tag(TAG_COMPOUND, "biomes", &biomes),
    ]);
    root(&[
        tag(TAG_INT, "xPos", &int_payload(chunk_x)),
        tag(TAG_INT, "zPos", &int_payload(chunk_z)),
        tag(TAG_INT, "yPos", &int_payload(0)),
        tag(TAG_STRING, "Status", &string_payload("terrain")),
        tag(
            TAG_LIST,
            "sections",
            &list_payload(TAG_COMPOUND, &[section]),
        ),
    ])
}

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// Writes `r.0.0.mca` with one zlib-compressed chunk per entry.
fn write_region(path: &Path, chunks: &[(i32, i32, Vec<u8>)]) {
    let mut header = vec![0u8; 8192];
    let mut body: Vec<u8> = Vec::new();
    let mut next_sector = 2usize; // sector 0-1 are the header
    for (chunk_x, chunk_z, nbt) in chunks {
        let compressed = zlib(nbt);
        let mut entry = Vec::with_capacity(compressed.len() + 5);
        entry.extend_from_slice(&((compressed.len() + 1) as u32).to_be_bytes());
        entry.push(2); // zlib
        entry.extend_from_slice(&compressed);
        entry.resize(entry.len().div_ceil(4096) * 4096, 0);

        let index = ((chunk_z & 31) * 32 + (chunk_x & 31)) as usize;
        let location = ((next_sector << 8) | (entry.len() / 4096)) as u32;
        header[index * 4..index * 4 + 4].copy_from_slice(&location.to_be_bytes());

        body.extend_from_slice(&entry);
        next_sector += entry.len() / 4096;
    }
    let mut file = header;
    file.extend_from_slice(&body);
    std::fs::write(path, file).unwrap();
}

fn write_level_dat(path: &Path, data_version: i32) {
    let data = root(&[tag(
        TAG_COMPOUND,
        "Data",
        &compound(&[
            tag(TAG_INT, "DataVersion", &int_payload(data_version)),
            tag(TAG_STRING, "LevelName", &string_payload("palette-fixtures")),
            // 26.x spawn format.
            tag(
                TAG_COMPOUND,
                "spawn",
                &compound(&[tag(
                    TAG_LIST,
                    "pos",
                    &list_payload(TAG_INT, &[int_payload(0), int_payload(64), int_payload(0)]),
                )]),
            ),
        ]),
    )]);
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&data).unwrap();
    std::fs::write(path, encoder.finish().unwrap()).unwrap();
}

/// A temp world directory that removes itself on drop.
struct TempWorld {
    dir: PathBuf,
}

impl TempWorld {
    fn new(name: &str) -> TempWorld {
        let dir =
            std::env::temp_dir().join(format!("conic-worldmap-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("region")).unwrap();
        write_level_dat(&dir.join("level.dat"), 5023); // 26.3 release
        TempWorld { dir }
    }

    fn with_chunks(name: &str, chunks: &[(i32, i32, Vec<u8>)]) -> TempWorld {
        let world = TempWorld::new(name);
        write_region(&world.dir.join("region").join("r.0.0.mca"), chunks);
        world
    }

    fn open(&self) -> WorldMap {
        WorldMap::open(&self.dir).expect("failed to open synthetic world")
    }
}

impl Drop for TempWorld {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// --- palette encodings ----------------------------------------------------

/// 1.13–26.2: `{"Name": id, "Properties": {...}}`.
fn palette_name_compound() -> Vec<u8> {
    list_payload(
        TAG_COMPOUND,
        &[compound(&[tag(
            TAG_STRING,
            "Name",
            &string_payload("minecraft:stone"),
        )])],
    )
}

/// 26.3: whole section in default state -> plain list of block ids.
fn palette_263_strings() -> Vec<u8> {
    list_payload(TAG_STRING, &[string_payload("minecraft:stone")])
}

/// 26.3: default state wrapped as `{"": id}` in a mixed-state palette.
fn palette_263_wrapped_default() -> Vec<u8> {
    list_payload(
        TAG_COMPOUND,
        &[
            compound(&[tag(TAG_STRING, "", &string_payload("minecraft:stone"))]),
            // Same block with an (empty) stored-state entry, so the list has
            // to be a compound list.
            compound(&[
                tag(TAG_STRING, "id", &string_payload("minecraft:stone")),
                tag(TAG_COMPOUND, "properties", &compound(&[])),
            ]),
        ],
    )
}

/// 26.3: stored state -> `{id, properties}`.
fn palette_263_id_properties() -> Vec<u8> {
    list_payload(
        TAG_COMPOUND,
        &[compound(&[
            tag(TAG_STRING, "id", &string_payload("minecraft:stone")),
            tag(TAG_COMPOUND, "properties", &compound(&[])),
        ])],
    )
}

#[test]
fn renders_all_palette_encodings_like_26_2() {
    let world = TempWorld::with_chunks(
        "palettes",
        &[
            (0, 0, stone_chunk(0, 0, palette_name_compound())),
            (1, 0, stone_chunk(1, 0, palette_263_strings())),
            (2, 0, stone_chunk(2, 0, palette_263_wrapped_default())),
            (3, 0, stone_chunk(3, 0, palette_263_id_properties())),
        ],
    );
    let world_map = world.open();
    assert_eq!(world_map.color_mapping_version(), "26.3");

    // 4 chunks side by side, one section of stone each.
    let result = world_map
        .render(
            &RenderRequest::new(32, 8, 64, 16),
            &RenderOptions::default(),
        )
        .expect("render failed");

    assert!(
        result.unknown_blocks.is_empty(),
        "unexpected unknown blocks: {:?}",
        result.unknown_blocks
    );

    let expected = &result.pixels[..4];
    assert_eq!(expected[3], 0xFF, "stone should be opaque");
    assert!(
        expected[0] < 200 && expected[1] < 200 && expected[2] < 200,
        "stone rendered as white: {expected:?}"
    );

    // Flat terrain at the same height renders identically in every chunk, so
    // all four palette encodings must produce the exact same pixels.
    for (i, px) in result.pixels.as_chunks::<4>().0.iter().enumerate() {
        assert_eq!(px[3], 0xFF, "pixel {i} is transparent");
        assert_eq!(px, expected, "pixel {i} differs between palette encodings");
    }
}

#[test]
fn reports_unknown_blocks_instead_of_silent_white() {
    let unknown = list_payload(TAG_STRING, &[string_payload("minecraft:not_a_real_block")]);
    let world = TempWorld::with_chunks("unknown", &[(0, 0, stone_chunk(0, 0, unknown))]);
    let result = world
        .open()
        .render(&RenderRequest::new(8, 8, 16, 16), &RenderOptions::default())
        .expect("render failed");

    assert_eq!(
        result.unknown_blocks,
        vec!["minecraft:not_a_real_block".to_string()]
    );
    // Unknown blocks still render (white) so the rest of the map is usable.
    let first = &result.pixels[..4];
    assert_eq!(first[3], 0xFF);
    assert!(
        first[0] >= 0xE0 && first[1] >= 0xE0 && first[2] >= 0xE0,
        "expected a white-ish fallback, got {first:?}"
    );
}

#[test]
fn reports_palette_entries_it_cannot_decode() {
    // A palette entry shape this build does not know: no `Name`, `id` or
    // empty-string key. It must be reported rather than silently white.
    let malformed = list_payload(
        TAG_COMPOUND,
        &[compound(&[tag(
            TAG_STRING,
            "some_future_key",
            &string_payload("minecraft:stone"),
        )])],
    );
    let world = TempWorld::with_chunks("malformed", &[(0, 0, stone_chunk(0, 0, malformed))]);
    let result = world
        .open()
        .render(&RenderRequest::new(8, 8, 16, 16), &RenderOptions::default())
        .expect("render failed");

    assert_eq!(
        result.unknown_blocks,
        vec![UNPARSED_PALETTE_ENTRY.to_string()]
    );
}

/// Minimal tables with different stone colors, for the cache-identity test.
fn test_table(stone: &str) -> ColorTable {
    let colors = format!(
        r#"{{"states":{{}},"colors":{{"minecraft:air":"000000","minecraft:stone":"{stone}"}},"tints":{{"minecraft:plains":["91bd59","77ab2f","3f76e4"]}}}}"#
    );
    let properties = r#"{"transparent":["minecraft:air"]}"#;
    ColorTable::load(&colors, properties).unwrap()
}

#[test]
fn chunk_cache_invalidates_when_the_color_table_changes() {
    let world = TempWorld::with_chunks(
        "cache-table",
        &[(0, 0, stone_chunk(0, 0, palette_263_strings()))],
    );
    let cache = RegionCache::new(world.dir.join("region"));
    let red = test_table("ff0000");
    let green = test_table("00ff00");

    let (_, defs) = cache.chunk_resolved(0, 0, &red).unwrap();
    assert_eq!(defs[0][0].color, 0xff0000);

    // Same cache, different table: the resolved colors must be recomputed.
    let (_, defs) = cache.chunk_resolved(0, 0, &green).unwrap();
    assert_eq!(defs[0][0].color, 0x00ff00);
}
