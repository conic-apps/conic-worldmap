# Version support

conic-worldmap reads three independently versioned things. Keeping them apart
is what makes new Minecraft releases cheap to support:

| Layer | What changes | Where | Selection |
|---|---|---|---|
| Chunk encoding | container, section layout, palette encoding | `src/chunk.rs`, `src/region.rs` | structural detection |
| World layout | dimension directories | `src/lib.rs` (`resolve_region_dir`) | probe both layouts |
| Color mapping | block colors, biome tints | `src/mapping/`, `COLOR_TABLES` in `src/lib.rs` | `DataVersion` range |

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
| 26.3+ | root `sections[]` | `block_states.palette`, `{id, properties}`, plus default-state shorthands |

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

Anything the decoder still cannot resolve is *reported*, never silently
treated as white terrain:

- `RenderResult::unknown_blocks` lists block names the color table does not
  know (white fallback), and `UNPARSED_PALETTE_ENTRY` when a palette entry had
  no recognizable block id at all.
- `examples/diagnose` prints `unknown=[...]` and `unparsed-palette-entry` per
  chunk.

Caveat: 26.3 default-state shorthands omit properties. State-level colors
(`ColorTable` per-state masks, 112 blocks such as beds, candles, crops) then
fall back to the mapping's `default` color. Embedding per-version default
block states (like Overviewer's `generateBlockstateDefaults.py`) would be
needed for exact parity; the map difference is small and currently accepted.

## 2. World layout

`resolve_region_dir` probes:

- `<world>/region` — legacy overworld (up to 1.21.5), and
- `<world>/dimensions/<namespace>/<name>/region` — 1.21.6+ (all dimensions,
  including the overworld).

No version check: whichever directory exists wins. A future layout needs a
new probe here plus an entry in `available_dimensions`.

## 3. Color mappings

All embedded mappings live in one ordered table (`COLOR_TABLES` in
`src/lib.rs`). Each entry is:

```rust
ColorTableSpec {
    min_data_version: 4998,           // lowest DataVersion it covers
    version: "26.3",                  // label, exposed via
                                      // WorldMap::color_mapping_version()
    source: ColorSource::Json(COLORS_26_3),
}
```

Selection takes the newest entry whose `min_data_version` is not above the
world's. A world newer than every entry falls back to the newest one; blocks
it cannot color show up in `RenderResult::unknown_blocks`.

Mappings are generated from the vanilla client with MCA Selector's mapping
generator and stored under `src/mapping/java_<major>/`:

- `java_1_9/colors.csv`, `biome_colors.csv` — pre-flattening block ids
  (`source: PreFlattening`),
- 1.13–1.17 JSON — integer biome-id tints (`source: LegacyJson`),
- 1.18+ JSON — namespaced biome tints (`source: Json`).

## Adding a Minecraft version

1. **Generate the mapping** with MCA Selector's mapping generator for the new
   version and drop it into `src/mapping/java_<major>/colors_<version>.json`.
   Keep one file per registry generation; do not edit older files.
2. **Add one `COLOR_TABLES` entry** with the version's lowest DataVersion and
   a label. Keep the table ordered ascending.
3. **Check the chunk encoding** against a world saved by the new version
   (`examples/diagnose`). If the palette encoding changed, extend
   `BlockState::from_nbt` (alias list or a new entry shape) and add the shape
   to `tests/palette_formats.rs`; do not add a `DataVersion` branch.
4. **Check the world layout** — if dimension directories moved, extend
   `resolve_region_dir` and `available_dimensions`.
5. **Run the tests**:
   - `cargo test` — includes the synthetic-palette regression tests
     (`tests/palette_formats.rs`) and the table ordering/label tests,
   - `cargo run --release --example diagnose -- <world> 0 0 2` — the
     `unknown=[...]` column must be empty for vanilla blocks,
   - `cargo run --release --example probe -- <world> <x> <z> <size>` — sanity
     check colors.
6. **Update `README.md`** (supported versions, mapping list) and, if the
   encoding changed, this document.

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
