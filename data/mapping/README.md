# Color mapping data

Everything in this directory is the **source of truth** for the color mapping
the crate embeds. The compiled artifact is `../../src/mapping/mapping.bin.zlib`.

| Path | Contents |
|---|---|
| `versions/1.13.json` … `versions/26.3.json` | canonical per-version deltas (reviewable) |
| `color_properties.json` | version-independent runtime flags (transparent/water/foliage lists) |
| `pre_flattening/colors.csv`, `biome_colors.csv` | 1.9–1.12 numeric block/biome colors |

Provenance: the blocking data is derived from MCA Selector's generated color
mappings (MIT, see `THIRD_PARTY_LICENSES.md`). The raw per-version JSON files
are only an import input; they are not embedded and are not kept in the tree
(the last imported copies are in git history at the commit that introduced the
delta files). Fetch/regenerate them with MCA Selector's mapping generator if a
new import is needed.

## Delta format

`versions/<label>.json` describes one Minecraft version relative to the
previous one:

```json
{
  "label": "26.3",
  "min_data_version": 4998,
  "biome_keys": "names",
  "blocks": {
    "added":   {"minecraft:new_block": {"color": "8a8f98", "tint": "none"}},
    "changed": {"minecraft:red_bed": {
      "default": {"color": "b8807e", "tint": "none"},
      "states":  {"facing=north,part=foot": {"color": "b22f28", "tint": "none"}}
    }},
    "removed": ["minecraft:old_block"]
  },
  "biomes": {
    "added":   {"minecraft:new_biome": ["91bd59", "77ab2f", "3f76e4", ""]},
    "changed": {},
    "removed": []
  }
}
```

`1.13.json` is the base version: its `added` map is the whole table.

- Block definitions are either a leaf `{"color": "...", "tint": "..."}` or a
  layout `{"default": leaf, "states": {"when": leaf}}`.
- `when` is a canonical, sorted property list (`facing=north,part=foot`).
  Properties that do not appear in any state key are not part of the key; a
  chunk's state is filtered to the properties the table actually uses before
  matching. This is why e.g. `occupied` on beds no longer prevents the bed's
  `facing`/`part` colors from matching.
- `tint` is `none`, `grass`, `foliage`, `water` or `dry_foliage`.
- Biome tints are `[grass, foliage, water, dry_foliage]`; `""` means "unset".
- `biome_keys` is `ids` for 1.13–1.17 (numeric biome ids) and `names` for
  1.18+ (namespaced biome ids).

## Regenerate

Prerequisites: the raw MCA Selector JSON directory (same layout as the old
`src/mapping/`: `java_1_13/colors_17w47a.json`, …).

```sh
# 1. raw MCA Selector JSON -> canonical deltas
cargo run -p mapping-gen -- --import --raw <raw-dir> --data data/mapping

# 2. deltas + properties + CSVs -> embedded blob
cargo run -p mapping-gen -- --compile --data data/mapping --blob src/mapping/mapping.bin.zlib

# 3. verify a committed blob is reproducible (CI / pre-commit)
cargo run -p mapping-gen -- --check --data data/mapping --blob src/mapping/mapping.bin.zlib
```

`--check` only needs the committed deltas, so it works without the raw import
inputs. The blob uses zlib (no timestamps, deterministic output) so the check
is byte-for-byte.

## Size

| Artifact | Size |
|---|---|
| former per-version JSONs (no longer embedded) | ~1.33 MB |
| canonical deltas + properties + CSVs (repo source) | ~470 KB |
| embedded `mapping.bin.zlib` | ~33 KB |

The compiled form interns leaf definitions, layouts and biome tints, and stores
each block/biome as a run-length version timeline, so a definition is stored
once even when it is unchanged across a dozen versions.
