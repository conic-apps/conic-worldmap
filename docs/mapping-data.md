# Mapping data architecture

This document covers the color mapping layer: the in-memory model, the
adapters, the embedded data pipeline, and the (draft) contract for external
palettes such as mod or resource-pack overlays.

## Layers

```
color/                 model only: ColorTable, BlockDef, StateColors, BiomeDef
  resolve_block()      canonical property matching, no serde, no files
  resolve_biome()

mapping/
  json/                adapter: MCA Selector color JSON -> ColorTable
  csv/                 adapter: 1.9-1.12 block/biome CSVs -> ColorTable
  embedded.rs          adapter: embedded blob -> ColorTable + version select

render/                consumes the model; no format branches
world (lib.rs)         use case: open world, probe layout, ask for a mapping

tools/mapping-gen/     maintainer tool: import, compile, --check (not shipped)

data/mapping/          canonical deltas + properties + CSVs (source of truth)
src/mapping/mapping.bin.zlib   compiled artifact embedded by the crate
```

The dependency direction is `adapter -> model`; the model never imports
`serde`, `flate2` or the file system. Public `ColorTable::load*` constructors
are implemented in the adapters, so the inner model stays dependency-free.

## Semantic state keys

The MCA Selector JSON encodes per-state colors as base64 Java `BitSet`s over a
global property-bit table. That representation is positional: the same color
table re-encoded with different bit ordering looks like a different definition,
and properties that are irrelevant to a texture (e.g. `occupied` on beds) end
up in the key, so the state color could never match a real world block.

The canonical form replaces it with sorted `property=value` strings, and each
block layout records the property names it uses (`keys`, derived at load time):

```
when = "facing=north,part=foot"
```

`resolve_block` filters the chunk's properties to the layout's keys, sorts
them, and looks up the resulting string. Consequences:

- state colors match regardless of irrelevant properties (beds, candles, crops
  now use their variant colors instead of the default);
- adding/removing property bits in a future mapping does not create spurious
  changes;
- mod overlays can express states without knowing any bit indices.

If a relevant property is missing (for example the 26.3 default-state shorthand
in a chunk), the canonical key is shorter, does not match, and the layout's
`default` color is used. That is the same fallback as before.

## Embedded data

`data/mapping/versions/<label>.json` are canonical deltas. `mapping-gen`
applies them in order, interns

- leaf definitions `(color, tint)`,
- layouts `(default leaf, [(when, leaf)])`,
- biome tint arrays,

and writes one timeline per block/biome:

```json
"minecraft:red_bed": [[1, 12], [5, 14]]
```

meaning "at compiled version 1 use layout 12; from version 5 use layout 14";
`-1` means the block was removed. `versions` carries `label`,
`min_data_version`, `kind` (`pre_flattening`/`blocks`) and `biome_keys`
(`ids`/`names`). The blob also carries the `color_properties` lists and the
pre-flattening CSVs.

At runtime the blob is decompressed once, a `DataVersion` selects a version,
and the table for that version is materialized once and cached. A world newer
than every entry falls back to the newest mapping. Nothing in `chunk`,
`region`, `render` or `world` branches on the `DataVersion`.

Regeneration and size numbers live in `data/mapping/README.md`.

## External palettes: draft contract

Status: **not implemented**. The crate has no pack loader yet, and no
mod/resource-pack asset pipeline. This section fixes the intended boundary so
P1/P2 do not have to be redesigned when it lands.

### Responsibility split

| Layer | Owner | Responsibility |
|---|---|---|
| discovery, override order, caching | launcher | zip/jar scanning, mod load order, resource-pack stack, per-instance isolation, cache invalidation, UI warnings |
| asset -> color extraction | launcher or a launcher-side tool crate | blockstate/model/texture resolution, PNG averaging, biome tint extraction |
| palette consumption | `conic-worldmap` | merge caller-provided overlays in the caller's order; no jars, no pack priority rules |

The crate must not learn about resource packs or mod loaders: those change for
different reasons and at a different rate than world rendering.

### In-memory boundary

```rust
pub struct ColorOverlay {
    blocks: HashMap<String, BlockOverlay>, // namespaced block id
    biomes: HashMap<String, BiomeDef>,     // namespaced biome id
}

impl ColorTable {
    /// Applies one overlay. Callers merge overlays in their own order; the
    /// last writer wins. Merging is per block name, per biome field.
    pub fn apply_overlay(&mut self, overlay: &ColorOverlay) { /* ... */ }
}
```

`ColorOverlay` is pure data (no serde, no paths) and is the only new public
type required by the consumption side. A future `MappingSet` (embedded
mapping + ordered overlays) can wrap it at the composition root.

### Pack file format (v1 draft)

```json
{
  "schema": 1,
  "provenance": {"kind": "mod", "id": "foo", "version": "1.2", "hash": "sha256:…"},
  "data_versions": {"min": 4764},
  "blocks": {
    "foo:machine": {
      "color": "8a8f98",
      "tint": "none",
      "flags": {"transparent": false, "water": false, "foliage": false},
      "states": [
        {"when": {"facing": "east", "powered": "true"}, "color": "7f848c"}
      ]
    }
  },
  "biomes": {
    "foo:crystal_forest": {"grass": "6fa86f", "foliage": "5c9a55", "water": "3f76e4"}
  }
}
```

Semantics:

- A block entry **replaces** that block's definition entirely (block-level
  `color`/`tint`/`flags` plus optional states). There is no per-state merge with
  the embedded table; predictable replacement is cheaper to reason about.
- `states` is optional. When present, `when` must contain the block's complete
  property set (the producing side enumerates blockstate variants, so it knows
  them). No subset-specificity matching in v1.
- Biomes merge field-wise: only provided tint channels override.
- Unknown JSON fields are ignored. A `schema` newer than the loader knows is
  rejected with a clear error instead of rendering wrong colors.
- Overlay order is the caller's input order; the library never sorts, dedupes
  or assigns priority. Resource-pack priority and mod load order are launcher
  policy.
- Unknown block names in an overlay are harmless; world names absent from both
  the embedded table and all overlays stay visible in
  `RenderResult::unknown_blocks`.
- Every overlay keeps its `provenance`, so diagnostics can answer "which pack
  colored this block".

### Deferred until there is a producer

Do not implement the loader or the asset pipeline before the launcher side
produces overlays: the format should be validated by a real consumer. What is
already fixed here is the *semantic model* (namespaced ids, canonical property
sets, per-block replacement, caller-owned order), so a producer can be written
against it without touching the renderer.

### Mod/resource-pack extraction pipeline (launcher-side sketch)

1. Scan `mods/*.jar` and `resourcepacks/*.zip` central directories (read-only,
   no code execution, path allowlist, entry size limits).
2. Resolve `assets/<ns>/blockstates/*.json` -> variants/multipart -> model
   parent chain -> `up` face texture (fallback `particle`, then first texture).
3. Decode the first animation frame, average opaque pixels, apply a tint marker
   when the model face has a `tintindex` (heuristic plus optional per-mod
   override).
4. Read `data/<ns>/worldgen/biome/*.json` for modded biome tints.
5. Emit one gzip pack per mod/resource pack with `provenance` and a hash; cache
   by (mod set hash, pack hash); regenerate in the background on mod changes.

Limitations to surface in the UI: blocks with code-generated models or custom
renderers, dynamic tint providers, and blocks whose assets are absent can only
be approximated or stay unknown.
