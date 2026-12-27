# Unencrypted CTB version 4 format

Field layout of the unencrypted CTB version-4 format, based on the public
UVtools specification.

The reference slicer (version 1.4.1) was also exercised locally. Every tested
printer path (ELEGOO Mars 3 Pro, Mars 2 Pro, EPAX E10 5K, and a custom machine) emitted encrypted CTB
version 5 with a nonzero encryption key. Those files are not valid live-v4
references and were not parsed as v4. The v4 tables below therefore rely on the
public UVtools v4 specification; a separately decrypted v5 sample is used only
for the explicitly scoped observations about `last_layer_index` and unknown
fields.

## Scope and identity

- **Version field:** 4.
- **Magic:** Lumislice emits canonical CTB v4 as **`0x12FD0106`, version 4**.
  UVtools' `SanitizeMagicVersion` selects this value for both v4 and v5 output.
  Its reader also accepts legacy `0x12FD0086` (used by v1-v3) and selects v4
  structures from the version field, but that legacy-magic/v4 combination is not
  canonical writer output. [U]
- Only unencrypted, non-GKtwo, non-v5 files are covered. Encryption is controlled
  by `encryption_key`, independently of the magic. Lumislice writes
  `encryption_key = 0`, and layer bytes are not transformed after RLE encoding.
  [U][C]
- All integer fields are unsigned and little-endian. `f32` is IEEE-754 binary32,
  little-endian. Absolute offsets are byte positions from file start. Records are
  packed: there is no implicit alignment between fields or blocks. [U][C]
- Reserved, padding, and unknown fields are zero in Lumislice output. Zero is a
  writer policy, not a claim that every consumer ignores every such field.

### Sources

- **[U]** [UVtools CTB file-format sources](https://github.com/sn4k3/UVtools/tree/master/UVtools.Core/FileFormats),
  public field order and encode/decode behavior. In particular: `Header`,
  `PrintParameters`, `SlicerInfo`, `PrintParametersV4`, `LayerDef`, `LayerDefEx`,
  `SanitizeMagicVersion`, and `EncodeInternally`/`DecodeInternally`.
- **[R]** [UVtools `CtbRleCodec.cs`](https://github.com/sn4k3/UVtools/blob/master/UVtools.Core/FileFormats/CtbRleCodec.cs),
  public gray7 run codec, including quantization and expansion.
- **[P]** [UVtools `FileFormat.cs`](https://github.com/sn4k3/UVtools/blob/master/UVtools.Core/FileFormats/FileFormat.cs),
  `EncodeChituImageRGB15Rle` and `DecodeChituImageRGB15Rle`, the public preview
  pixel conversion and run codec.
- **[C]** [Catibo CTB/CBDDLP format notes](https://github.com/cbiffle/catibo/blob/master/doc/cbddlp-ctb.adoc),
  public documentation, including practical printer testing,
  absolute offsets, 36-byte base layer entries, and RLE7 examples.
- **[BB]** means the statement is supported only by observations recorded in
  [C], rather than by a format guarantee.
- **[observed]** marks behavior directly present in the public implementation or
  in the explicitly scoped decrypted sample. **[inference]** marks a Lumislice
  estimate, compatibility choice, or interpretation rather than a format
  guarantee. Source tags and observed/inference tags are independent.

Offsets in the tables are relative to the start of the named block. The source
column applies to the field's layout and stated meaning; names such as
`unknown_1` deliberately do not invent semantics.

## File order written by Lumislice

1. Main header, 112 bytes.
2. Small preview header and payload, then large preview header and payload.
3. Print parameters, 60 bytes.
4. Slicer information, 76 bytes, followed by the unterminated machine-name bytes.
5. Notice area, 320 bytes. Lumislice writes zeroes.
6. Version-4 print parameters, 464 bytes.
7. `layer_count` base layer definitions, 36 bytes each.
8. For each layer, an 84-byte extended layer record immediately followed by its
   RLE payload.

Other orderings are possible because blocks are pointer-linked. A reader must
follow offsets rather than assume this order. [U][C]

## Main header (`0x00`, 112 bytes)

| Offset | Type | Name | Meaning / Lumislice value | Source |
|---:|---|---|---|---|
| `0x00` | `u32` | `magic` | `0x12FD0106` for canonical v4 output. UVtools also reads legacy `0x12FD0086` using the version field. | [U] |
| `0x04` | `u32` | `version` | 4. | [U] |
| `0x08` | `f32` | `display_mm_x` | Display/build width, mm. | [U][C] |
| `0x0C` | `f32` | `display_mm_y` | Display/build depth, mm. | [U][C] |
| `0x10` | `f32` | `machine_z_mm` | Maximum build height, mm. | [U][C] |
| `0x14` | `u32` | `unknown_1` | Unknown; zero. | [U][C] |
| `0x18` | `u32` | `unknown_2` | Unknown; zero. | [U][C] |
| `0x1C` | `f32` | `total_height_mm` | Total model height; Lumislice uses the maximum layer Z. **Not layer height.** | [U] |
| `0x20` | `f32` | `layer_height_mm` | Configured nominal layer height, mm; each layer record carries its own Z. | [U] |
| `0x24` | `f32` | `exposure_s` | Default normal-layer exposure, seconds. | [U] |
| `0x28` | `f32` | `bottom_exposure_s` | Default bottom-layer exposure, seconds. | [U] |
| `0x2C` | `f32` | `light_off_delay_s` | Legacy normal light-off delay. Zero when v4+ rest times are used. [observed] | [U] |
| `0x30` | `u32` | `bottom_layers` | Number of bottom layers. | [U] |
| `0x34` | `u32` | `resolution_x` | Layer image width, pixels. | [U] |
| `0x38` | `u32` | `resolution_y` | Layer image height, pixels. | [U] |
| `0x3C` | `u32` | `large_preview_off` | Absolute offset of large preview header. | [U] |
| `0x40` | `u32` | `layer_table_off` | Absolute offset of first base layer definition. | [U] |
| `0x44` | `u32` | `layer_count` | Physical layers per image group. | [U] |
| `0x48` | `u32` | `small_preview_off` | Absolute offset of small preview header. | [U] |
| `0x4C` | `u32` | `print_time_s` | Estimated print duration, seconds. Lumislice sums layer exposure, rest-after-retract, and lift/retract motion, rounds to two decimals, then truncates to `u32`. The field is [observed]; the estimator is [inference]. | [U] |
| `0x50` | `u32` | `projector_type` | 0 normal, 1 mirrored; Lumislice writes 1 for LCD. | [U] |
| `0x54` | `u32` | `print_params_off` | Absolute offset of 60-byte print-parameters block. | [U] |
| `0x58` | `u32` | `print_params_size` | 60 (`0x3C`). | [U] |
| `0x5C` | `u32` | `image_group_count` | Always 1 for CTB, including grayscale AA; not the slicer AA level. | [U] |
| `0x60` | `u16` | `light_pwm` | Normal illumination level, conventionally 0–255; Lumislice writes 255. | [U] |
| `0x62` | `u16` | `bottom_light_pwm` | Bottom illumination level, conventionally 0–255; Lumislice writes 255. | [U] |
| `0x64` | `u32` | `encryption_key` | Zero means unencrypted layer RLE, for either accepted magic; Lumislice always writes zero here. | [U][C][BB] |
| `0x68` | `u32` | `slicer_info_off` | Absolute offset of packed slicer-info block. | [U] |
| `0x6C` | `u32` | `slicer_info_size` | 76 (`0x4C`), excluding the machine-name bytes. | [U] |

**Version distinction:** the older [C] table describes version 2 and places
layer height at `0x1C`. UVtools' version-4 record inserts total model height at
`0x1C`, shifting layer height and later fields by four bytes. The table above
follows the current UVtools v4 field order and ends at `0x70`. Lumislice's old
108-byte writer therefore required correction. [U][C]

## Print parameters (`print_params_off`, 60 bytes)

| Offset | Type | Name | Meaning | Source |
|---:|---|---|---|---|
| `0x00` | `f32` | `bottom_lift_height_mm` | Bottom lift distance. | [U][C] |
| `0x04` | `f32` | `bottom_lift_speed_mm_min` | Bottom lift speed. | [U][C] |
| `0x08` | `f32` | `lift_height_mm` | Normal lift distance. | [U][C] |
| `0x0C` | `f32` | `lift_speed_mm_min` | Normal lift speed. | [U][C] |
| `0x10` | `f32` | `retract_speed_mm_min` | Normal retract speed. | [U][C] |
| `0x14` | `f32` | `resin_volume_ml` | Estimated resin volume. Lumislice sums nonzero-pixel area times nominal layer height over all layers. [observed] field; [inference] estimate. | [U][C] |
| `0x18` | `f32` | `resin_weight_g` | `resin_volume_ml * resin_density_g_ml`; CLI default density 1.1. [observed] field; [inference] estimate. | [U][C] |
| `0x1C` | `f32` | `resin_cost` | `resin_weight_g * resin_cost_per_kg / 1000`; CLI default price 30. [observed] field; [inference] estimate. | [U][C] |
| `0x20` | `f32` | `bottom_light_off_delay_s` | Legacy bottom light-off delay. Zero when v4+ rest times are used. [observed] | [U][C] |
| `0x24` | `f32` | `light_off_delay_s` | Legacy normal light-off delay. Zero when v4+ rest times are used. [observed] | [U][C] |
| `0x28` | `u32` | `bottom_layers` | Duplicates the header bottom-layer count. | [U][C] |
| `0x2C` | `u32` | `padding_1` | Zero. | [U][C] |
| `0x30` | `u32` | `padding_2` | Lumislice writes 1 for compatibility. The value is [inference], not a semantic claim about the padding. | [U][C] |
| `0x34` | `u32` | `padding_3` | Zero. | [U][C] |
| `0x38` | `u32` | `padding_4` | Zero for v4. | [U][C] |

## Slicer info (`slicer_info_off`, 76 packed bytes)

The byte and 16-bit fields at `0x24..0x27` are packed. A 32-bit-word-only writer
produces an incompatible record. [U]

| Offset | Type | Name | Meaning / value | Source |
|---:|---|---|---|---|
| `0x00` | `f32` | `bottom_lift_height_2_mm` | Second-stage bottom lift distance; zero. | [U] |
| `0x04` | `f32` | `bottom_lift_speed_2_mm_min` | Second-stage bottom lift speed; zero. | [U] |
| `0x08` | `f32` | `lift_height_2_mm` | Second-stage normal lift distance; zero. | [U] |
| `0x0C` | `f32` | `lift_speed_2_mm_min` | Second-stage normal lift speed; zero. | [U] |
| `0x10` | `f32` | `retract_height_2_mm` | Second-stage retract distance; zero. | [U] |
| `0x14` | `f32` | `retract_speed_2_mm_min` | Second-stage retract speed; zero. | [U] |
| `0x18` | `f32` | `rest_time_after_lift_s` | Global rest after lift; zero. | [U] |
| `0x1C` | `u32` | `machine_name_off` | Absolute machine-name offset; zero if absent. | [U] |
| `0x20` | `u32` | `machine_name_size` | Machine-name byte length, without a terminator. | [U] |
| `0x24` | `u8` | `anti_alias_flag` | CTB convention: `0x07` no AA, `0x0F` AA; Lumislice writes `0x07`. | [U] |
| `0x25` | `u16` | `padding` | Zero. | [U] |
| `0x27` | `u8` | `per_layer_settings` | 0 disables; `0x40` denotes v4 per-layer records. Lumislice writes `0x40`. | [U] |
| `0x28` | `u32` | `modified_timestamp_minutes` | Minutes since Unix epoch. The CLI captures the current UTC time; library callers supply the value. [observed] | [U] |
| `0x2C` | `u32` | `anti_alias_level` | Slicer AA level, settable from 1 through 16. Grayscale AA uses this field, not header `0x5C`. [observed] | [U] |
| `0x30` | `u32` | `software_version` | Packed producer version. Lumislice writes zero rather than claim another producer's version. | [U] |
| `0x34` | `f32` | `rest_time_after_retract_s` | Global wait before cure. Lumislice maps `light_off_delay_s` here (0.5 s in CLI defaults) and zeroes legacy light-off fields. [observed] | [U] |
| `0x38` | `f32` | `rest_time_after_lift_2_s` | Additional/second rest after lift; zero. | [U] |
| `0x3C` | `u32` | `transition_layer_count` | Transition layer count from `PrintJob`; zero in CLI defaults and editable in the GUI. | [U] |
| `0x40` | `u32` | `print_params_v4_off` | Absolute offset of the v4 block; required for version 4 by UVtools. | [U] |
| `0x44` | `u32` | `padding_2` | Zero. | [U] |
| `0x48` | `u32` | `padding_3` | Zero. | [U] |

Machine-name bytes immediately follow in Lumislice output. UVtools interprets
them as UTF-8 and trims trailing NULs; v4 names need no terminator. [U]

## Version-4 print parameters (`print_params_v4_off`, 464 bytes)

| Offset | Type | Name | Meaning / Lumislice value | Source |
|---:|---|---|---|---|
| `0x00` | `f32` | `bottom_retract_speed_mm_min` | Bottom retract speed. | [U] |
| `0x04` | `f32` | `bottom_retract_speed_2_mm_min` | Second-stage bottom retract speed; zero. | [U] |
| `0x08` | `u32` | `padding_1` | Zero. | [U] |
| `0x0C` | `f32` | `four_1` | UVtools default 4.0; exact semantics unknown. [observed] | [U] |
| `0x10` | `u32` | `padding_2` | Zero. | [U] |
| `0x14` | `f32` | `four_2` | UVtools default 4.0; exact semantics unknown. [observed] | [U] |
| `0x18` | `f32` | `rest_time_after_retract_s` | Global wait before cure in UVtools' v4 mapping; 0.5 s in CLI defaults. [observed] | [U] |
| `0x1C` | `f32` | `rest_time_after_lift_s` | Global rest after lift; zero. | [U] |
| `0x20` | `f32` | `rest_time_before_lift_s` | Global wait after cure in UVtools' v4 mapping; zero. | [U] |
| `0x24` | `f32` | `bottom_retract_height_2_mm` | Second-stage bottom retract distance; zero. | [U] |
| `0x28` | `f32` | `unknown_1` | Varies; semantics unknown. The scoped decrypted sample had 762.5, but Lumislice writes zero. [observed] sample; [inference] writer policy. | [U] |
| `0x2C` | `u32` | `unknown_2` | Varies; semantics unknown. The scoped decrypted sample had 1187, but Lumislice writes zero. [observed] sample; [inference] writer policy. | [U] |
| `0x30` | `u32` | `unknown_3` | UVtools names this unknown field and defaults it to 5; the scoped decrypted sample had 3. Lumislice writes 3 as an [inference], not a constant format requirement. | [U] |
| `0x34` | `u32` | `last_layer_index` | `layer_count - 1`, or zero for an empty job. The decrypted 200-layer sample independently confirmed 199. [observed] | [U] |
| `0x38` | `u32` | `padding_3` | Zero. | [U] |
| `0x3C` | `u32` | `padding_4` | Zero. | [U] |
| `0x40` | `u32` | `padding_5` | Zero. | [U] |
| `0x44` | `u32` | `padding_6` | Zero. | [U] |
| `0x48` | `u32` | `notice_off` | Absolute offset of notice area. | [U] |
| `0x4C` | `u32` | `notice_len` | 320 in Lumislice output; payload is zero-filled. | [U] |
| `0x50` | `u32` | `resin_params_off` | Version 5 only; zero in v4. | [U] |
| `0x54` | `bytes[380]` | `reserved` | Zero-filled through block offset `0x1CF`. | [U] |

## Preview header (32 bytes)

| Offset | Type | Name | Meaning | Source |
|---:|---|---|---|---|
| `0x00` | `u32` | `resolution_x` | Preview width. | [U][C] |
| `0x04` | `u32` | `resolution_y` | Preview height. | [U][C] |
| `0x08` | `u32` | `image_off` | Absolute offset of preview payload. | [U][C] |
| `0x0C` | `u32` | `image_len` | Payload byte length. | [U][C] |
| `0x10` | `bytes[16]` | `unknown` | Zero. | [U][C] |

### Preview dimensions and generated content

UVtools' CTB `ThumbnailsOriginalSize` list specifies **400×300 large** and
**200×125 small** previews. [U]

Lumislice generates both deterministically from the job rather than embedding an
asset: it computes an 8-bit maximum projection over all layers, preserves the
source aspect ratio with centered letterboxing, scales into the fitted rectangle
using integer area/box averaging, and converts each gray pixel to RGB565. Black
letterbox pixels remain zero. This is Lumislice's own rendering policy, not a
format requirement.

### Preview RGB15/RLE15 encoding

Each pixel begins as a little-endian 16-bit RGB565 word: red bits 11–15, green
bits 5–10, blue bits 0–4. Bit 5 is repurposed as the run flag and is clear for a
single pixel. A reader reconstructs color with the run flag cleared. [P][C]

| Run length | Encoding |
|---:|---|
| 1 or 2 | Emit each pixel separately as `color & !0x20`; no length word. |
| 3–4095 | Emit `color | 0x20`, then little-endian `0x3000 | (run_length - 1)`. The low 12 bits therefore store one less than the run length. |
| Over 4095 | Split into runs of at most 4095 pixels. |

Runs may cross preview scanlines. For example, three pixels of color `0x1234`
encode as `34 12 02 30`; two white pixels encode separately as `DF FF DF FF`.
These exact vectors are covered in `ctb.rs` tests. [P]

Preview payload lengths vary with content. Their headers carry the actual data
length and absolute offset, and all following block pointers are calculated from
those variable sizes. Both Lumislice previews decode to their declared pixel
count in the unit and cube end-to-end tests.

## Base layer definition (`layer_table_off`, 36 bytes per layer)

| Offset | Type | Name | Meaning | Source |
|---:|---|---|---|---|
| `0x00` | `f32` | `position_z_mm` | Actual platform Z for this layer. | [U][C] |
| `0x04` | `f32` | `exposure_s` | Actual exposure for this layer. | [U][C] |
| `0x08` | `f32` | `light_off_s` | Legacy per-layer light-off duration; zero when the v4 rest-time model is used. [observed] | [U][C] |
| `0x0C` | `u32` | `data_off` | Page-relative RLE offset; below 4 GiB this equals the absolute offset. | [U] |
| `0x10` | `u32` | `data_len` | Encoded RLE byte length. | [U][C] |
| `0x14` | `u32` | `page_number` | 4 GiB page number; zero for files below 4 GiB. | [U] |
| `0x18` | `u32` | `table_size` | Total extended layer-record size: 84 (`0x54`) for version ≥3. | [U] |
| `0x1C` | `u32` | `unknown_3` | Zero. | [U][C] |
| `0x20` | `u32` | `unknown_4` | Zero. | [U][C] |

For version 4, `data_off` points **after** the 84-byte extended record, directly
to the RLE bytes. The extended record starts at `data_off - 84` within the same
page. [U]

## Extended layer record (`data_off - 84`, 84 bytes)

| Offset | Type | Name | Meaning | Source |
|---:|---|---|---|---|
| `0x00` | `bytes[36]` | `base_definition` | Duplicate of the table entry, including final data pointer and length. | [U] |
| `0x24` | `u32` | `total_size` | 84 plus `data_len`. | [U] |
| `0x28` | `f32` | `lift_height_mm` | Per-layer lift distance. | [U] |
| `0x2C` | `f32` | `lift_speed_mm_min` | Per-layer lift speed. | [U] |
| `0x30` | `f32` | `lift_height_2_mm` | Second-stage lift distance; zero. | [U] |
| `0x34` | `f32` | `lift_speed_2_mm_min` | Second-stage lift speed; zero. | [U] |
| `0x38` | `f32` | `retract_speed_mm_min` | Per-layer retract speed. | [U] |
| `0x3C` | `f32` | `retract_height_2_mm` | Second-stage retract distance; zero. | [U] |
| `0x40` | `f32` | `retract_speed_2_mm_min` | Second-stage retract speed; zero. | [U] |
| `0x44` | `f32` | `rest_before_lift_s` | Per-layer wait after cure in UVtools' v4 mapping; zero. | [U] |
| `0x48` | `f32` | `rest_after_lift_s` | Per-layer rest after lift; zero. | [U] |
| `0x4C` | `f32` | `rest_after_retract_s` | Per-layer wait before cure in UVtools' v4 mapping; 0.5 s in CLI defaults. [observed] | [U] |
| `0x50` | `f32` | `light_pwm` | Per-layer illumination level; Lumislice writes 255.0. | [U] |

## CTB layer RLE (gray7)

Pixels are in row-major raster order. Runs may cross row boundaries. One encoded
run consists of a color byte and, when the high bit is set, a variable-length
run length. [R][C]

| Bytes | Encoding | Meaning |
|---|---|---|
| 1 | `0ggg gggg` | One pixel with gray7 value `g` (`0..127`). |
| 2 | `1ggg gggg 0rrr rrrr` | Run of gray7 `g`; 7-bit length, canonically `2..127`. |
| 3 | `1ggg gggg 10rr rrrr rrrr rrrr` | 14-bit length, canonically `128..16383`. |
| 4 | `1ggg gggg 110r rrrr rrrr rrrr rrrr rrrr` | 21-bit length, canonically `16384..2097151`. |
| 5 | `1ggg gggg 1110 rrrr rrrr rrrr rrrr rrrr rrrr rrrr` | 28-bit length, canonically `2097152..268435455`. |

Multi-byte lengths are **big-endian**, unlike the file's scalar fields. The
maximum run is `0x0FFFFFFF`; longer runs are split. Lumislice rejects zero
lengths, invalid `1111xxxx` prefixes, truncated runs, and output that does not
exactly equal `resolution_x * resolution_y`. [R][C]

For 8-bit input, UVtools quantizes with `gray7 = pixel >> 1`. When expanding to
8-bit, zero maps to 0 and every nonzero `g` maps to `(g << 1) | 1`. [R]

Examples (also used as Lumislice test vectors):

| Input / meaning | Encoded bytes |
|---|---|
| One full-white pixel | `7F` |
| 42 full-white pixels | `FF 2A` |
| 500 pixels of 8-bit value 128 (gray7 64) | `C0 81 F4` |
| Maximum full-white run | `FF EF FF FF FF` |
| Single gray7 values 1, 64, 65 | `01 40 41`, decoding to 8-bit 3, 129, 131 |

### AA=1 versus AA>1

- **AA=1:** the image is thresholded to gray7 0 or 127. Lumislice uses 0x80 as
  the 8-bit threshold. Header `image_group_count` and slicer `anti_alias_level`
  are 1; slicer `anti_alias_flag` is `0x07`.
- **AA>1:** CTB still uses the same single RLE stream per physical layer. Partial
  exposure is stored directly as gray7 values `1..126`; it is **not** expanded
  into repeated CBDDLP-style bit planes. Header `image_group_count` remains 1,
  slicer `anti_alias_level` records the selected level, and `anti_alias_flag` is
  `0x0F`. [U][R][C]
- `encode_rle_grayscale` implements the public `pixel >> 1` quantization.
  `PrintJob::anti_alias_level` is settable from 1 through 16 and the CLI exposes
  `--anti-alias-level`. Level 1 uses thresholded RLE and flag `0x07`; higher
  levels use grayscale RLE and flag `0x0F`. The CLI's current rasterizer remains
  binary, while library callers can supply grayscale layer images. [observed]
  encoding; [inference] CLI rasterization policy.

## Validation limits

1. **Legacy readers:** Lumislice now emits canonical v4 magic `0x12FD0106`.
   UVtools also accepts legacy `0x12FD0086` with version 4, but acceptance of that
   noncanonical combination by other consumers is outside this specification.
   Encryption is independent of either magic and is disabled by key zero.
2. **No live v4 reference from reference slicer 1.4.1:** all four tested machine paths
   emitted encrypted v5, so no v4 parser was applied to those files. Public
   UVtools v4 definitions are the layout authority. The separately decrypted v5
   sample is cited only for `last_layer_index = 199` and the explicitly marked
   unknown-field observations; it does not establish other v5-to-v4 mappings.
3. **Unknowns and estimates:** `four_1`, `four_2`, `unknown_1`, `unknown_2`, and
   `unknown_3` have no asserted operational semantics. Resin and print-time
   formulas are Lumislice estimates tagged [inference]. The notice area is
   zero-filled.

The byte-offset and RLE tests in `crates/lumislice-fileformats/src/ctb.rs` prove
that Lumislice writes the UVtools-derived v4 layout documented here. They do not,
by themselves, prove hardware compatibility or assign meaning to unknown fields.
