# Version support

conic-worldmap reads three independently versioned things. Keeping them apart
is what makes new Minecraft releases cheap to support:

| Layer | What changes | Where | Selection |
|---|---|---|---|
| Chunk encoding | container, section layout, palette encoding | `src/chunk.rs`, `src/region.rs` | structural detection |
| World layout | dimension directories | `src/lib.rs` (`resolve_region_dir`) | probe both layouts |
| Color mapping | block colors, biome tints | `data/mapping/`, embedded blob | `DataVersion` timeline |

The world's `DataVersion` is **only** used to pick a color mapping. Chunk and
layout parsing never branch on it, so a world saved by a version this crate
has never heard of still renders with the newest mapping it has.

## 1. Chunk encoding

Detected by shape (`Chunk::parse`):

| Era | Layout | Palette |
|---|---|---|
| 1.9–1.12 | `Level.Sections` | none: `Blocks[]` + `Data[]` byte arrays |
| 1.13–1.17 | `Level.Sections` | `Palette` + `BlockStates`, `{Name, Properties}` |
| 1.18–26.2 | root `sections[]` | `block_states.palette`, `{Name, Properties}` |
| 26.3 | root `sections[]` | `block_states.palette`, `{id, properties}`, plus default-state shorthands |
| 26.4+ | root `sections[]` | same block palette; biomes per block instead of per 4×4×4 cell |

Biomes have their own container per section: one entry per 4×4×4 cell (64
entries) up to 26.3, and one per block (4096 entries) from 26.4 on. The bit
width comes from the palette size and the packed length then identifies the
grid, so both layouts share one decode path (`Section::biome_palette_index`).

Palette entries are decoded in `BlockState::from_nbt` by testing the entry's
shape and a small alias list, not by version:

- name keys: `Name` (1.13–26.2), `id` (26.3+), `""` (26.3+ default state in a
  mixed-state palette),
- property keys: `Properties` (1.13–26.2), `properties` (26.3+),
- a bare string entry is a block in its default state and has no properties
  (26.3+).

This is deliberately tolerant: a future release that renames a key again
usually needs one entry in `PALETTE_NAME_KEYS` / `PALETTE_PROPERTY_KEYS`
rather than a new parser or a new `ChunkFormat`.

The renderer itself never branches on the storage era: `Chunk::block_ref` and
`Chunk::biome_ref` turn either storage into a small reference enum
(`Palette`/`Legacy`), so a new era only touches `chunk`. `column::scan` is the
single top-down column walk both the renderer and the column API use, and it
reports era-specific identities as-is: `biome` (namespaced, 1.18+) or
`legacy_biome` (numeric id, 1.9-1.17), `block` (palette entry, 1.13+) or
`legacy_block` (`(block_id << 4) | data`, 1.9-1.12).

Anything the decoder still cannot resolve is *reported*, never silently
treated as white terrain:

- `RenderResult::unknown_blocks` lists block names the color table does not
  know (white fallback), and `UNPARSED_PALETTE_ENTRY` when a palette entry had
  no recognizable block id at all.
- `examples/diagnose` prints `unknown=[...]` and `unparsed-palette-entry` per
  chunk.

Caveat: 26.3 default-state shorthands omit properties. State-level colors
(blocks such as beds, candles, crops) then fall back to the mapping's
`default` color. Embedding per-version default block states (like
Overviewer's `generateBlockstateDefaults.py`) would be needed for exact
parity; the map difference is small and currently accepted.

## 2. World layout

`resolve_region_dir` probes:

- `<world>/region` — legacy overworld (up to 1.21.5), and
- `<world>/dimensions/<namespace>/<name>/region` — 1.21.6+ (all dimensions,
  including the overworld).

No version check: whichever directory exists wins. A future layout needs a
new probe here plus an entry in `available_dimensions`.

## 3. Color mappings

The crate embeds one compressed blob generated from `data/mapping/versions/`
(see [`mapping-data.md`](mapping-data.md) for the model and
[`../data/mapping/README.md`](../data/mapping/README.md) for regeneration):

- canonical per-version deltas with semantic state keys
  (`facing=north,part=foot`), not positional Java `BitSet`s;
- interned leaf definitions, layouts and biome tints;
- one version timeline per block/biome, so unchanged definitions are stored
  once;
- `color_properties.json` and the 1.9–1.12 CSVs as part of the same blob.

Selection takes the newest timeline entry whose `min_data_version` is not above
the world's; the table is materialized once and cached. A world newer than
every entry falls back to the newest one, and blocks it cannot color show up
in `RenderResult::unknown_blocks`.

## Adding a Minecraft version

1. **Generate the raw mapping** with MCA Selector's mapping generator (or any
   producer of the same JSON shape) into a directory laid out like the old
   `src/mapping/`: `java_1_13/colors_17w47a.json`, …,
   `java_26/colors_26.3-snapshot-1.json`.
2. **Import it**: add one `VersionSpec` entry to
   `tools/mapping-gen/src/main.rs` and run
   `cargo run -p mapping-gen -- --import --raw <raw-dir> --data data/mapping`.
   This writes a small canonical delta; do not edit older deltas.
3. **Compile the blob**:
   `cargo run -p mapping-gen -- --compile --data data/mapping --blob src/mapping/mapping.bin.zlib`
   and verify with `--check` (also what CI should run).
4. **Check the chunk encoding** against a world saved by the new version
   (`examples/diagnose`). If the palette encoding changed, extend
   `BlockState::from_nbt` (alias list or a new entry shape) and add the shape
   to `tests/palette_formats.rs`; do not add a `DataVersion` branch. Also check
   the biome container's cell size: a change there is a new grid in
   `Section::biome_palette_index`, not a new parser.
5. **Check the world layout** — if dimension directories moved, extend
   `resolve_region_dir` and `available_dimensions`.
6. **Run the tests**:
   - `cargo test --workspace` — the synthetic-palette regression tests
     (`tests/palette_formats.rs`) and the compiled-mapping tests
     (`src/mapping/embedded.rs`),
   - `cargo run --release --example diagnose -- <world> 0 0 2` — the
     `unknown=[...]` column must be empty for vanilla blocks,
   - `cargo run --release --example probe -- <world> <x> <z> <size>` — sanity
     check colors.
7. **Update `README.md`** (supported versions), `data/mapping/README.md` if the
   file layout changed, and this document if the encoding changed.

### What to watch upstream

A new Minecraft release is only a *parsing* problem when:
`block_states.palette` entry shapes change, section/container keys change, or
region compression gains a new id (`region::Compression::from_byte`). Watched
sources: MCA Selector releases (its `ChunkRenderer_*` versions encode the
format history), PrismarineJS `prismarine-provider-anvil` (has version
fixtures), and the Minecraft Wiki chunk-format page.

The cheapest automated canary is already in place: any world opened from an
unknown version either renders correctly or produces a non-empty
`unknown_blocks` list. A launcher can treat that list as a warning instead of
shipping a white preview.
