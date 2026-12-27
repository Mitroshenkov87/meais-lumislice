# Encrypted CTB container

Lumislice implements encrypted CTB reading and writing from the public UVtools
[`CTBEncryptedFile.cs`](https://github.com/sn4k3/UVtools/blob/master/UVtools.Core/FileFormats/CTBEncryptedFile.cs),
and [`CtbRleCodec.cs`](https://github.com/sn4k3/UVtools/blob/master/UVtools.Core/FileFormats/CtbRleCodec.cs)
descriptions.

The writer emits container version 5. The reader accepts versions 4 and 5 and
validates offsets, lengths, signature, layer dimensions, and decoded pixel
counts. All scalar fields are little-endian; offsets are absolute file byte
positions unless stated otherwise. Records are packed. [observed]

## Material handling and security scope

`EncryptionMaterial::uvtools_compatible()` applies UVtools' published derivation
for the settings cipher and its published nonzero default layer seed. This makes
`--format ctb-encrypted` self-contained: users do not supply a key file. The
layer seed is stored in the encrypted settings block and used by the published
per-layer derivation. [observed]

An optional `--encryption-material <path>` override accepts a 52-byte file:
32-byte AES key, 16-byte IV, and 4-byte little-endian layer seed. Override files
belong only in user-controlled external storage, never in Lumislice sources or
documentation. Unit tests generate independent material at runtime.

This is a compatibility format, not a security boundary or a promise of secret
key management. UVtools and other compatible readers can decode the files
without user-supplied material. [inference]

## File order written by Lumislice

1. 48-byte outer header.
2. 288-byte AES-256-CBC encrypted settings block, with no padding.
3. Large preview, then small preview; each has a 16-byte header and RGB15/RLE15
   payload.
4. Unterminated UTF-8 machine name.
5. 320-byte notice area, zero-filled by Lumislice.
6. Version-5 resin parameters and machine-name bytes.
7. `layer_count` 16-byte layer pointers.
8. For each layer, an 88-byte definition followed by its encrypted RLE payload.
9. Eight version-5 trailer bytes with unknown semantics.
10. 32-byte encrypted signature, followed by four bytes with unknown semantics.

The writer leaves optional per-layer AES range offset/length fields zero, matching
UVtools' writer policy. The reader accepts and decrypts those ranges when present.
[observed]

## Outer header (48 bytes)

| Offset | Type | Name | Meaning / writer value | Evidence |
|---:|---|---|---|---|
| `0x00` | `u32` | `magic` | `0x12FD0107`. | [observed] |
| `0x04` | `u32` | `settings_size` | 288. | [observed] |
| `0x08` | `u32` | `settings_offset` | 48. | [observed] |
| `0x0C` | `u32` | `unknown_1` | Zero. | [inference] |
| `0x10` | `u32` | `version` | 5; reader also accepts 4. | [observed] |
| `0x14` | `u32` | `signature_size` | 32. | [observed] |
| `0x18` | `u32` | `signature_offset` | Absolute signature offset. | [observed] |
| `0x1C` | `u32` | `unknown` | Zero. | [inference] |
| `0x20` | `u16` | `unknown_4` | 1. | [inference] |
| `0x22` | `u16` | `unknown_5` | 1. | [inference] |
| `0x24` | `u32` | `unknown_6` | Zero. | [inference] |
| `0x28` | `u32` | `unknown_7` | 42. | [inference] |
| `0x2C` | `u32` | `unknown_8` | Zero. | [inference] |

## Encrypted settings (decrypted size 288 bytes)

The entire block is AES-256-CBC encrypted without padding. Field offsets below
are relative to the decrypted block. [observed]

| Offset | Type | Name | Offset | Type | Name |
|---:|---|---|---:|---|---|
| `0x00` | `u64` | `checksum_value` | `0x08` | `u32` | `layer_pointers_offset` |
| `0x0C` | `f32` | `display_width_mm` | `0x10` | `f32` | `display_height_mm` |
| `0x14` | `f32` | `machine_z_mm` | `0x18` | `u32` | `unknown_1` |
| `0x1C` | `u32` | `unknown_2` | `0x20` | `f32` | `total_height_mm` |
| `0x24` | `f32` | `layer_height_mm` | `0x28` | `f32` | `exposure_s` |
| `0x2C` | `f32` | `bottom_exposure_s` | `0x30` | `f32` | `light_off_delay_s` |
| `0x34` | `u32` | `bottom_layer_count` | `0x38` | `u32` | `resolution_x` |
| `0x3C` | `u32` | `resolution_y` | `0x40` | `u32` | `layer_count` |
| `0x44` | `u32` | `large_preview_offset` | `0x48` | `u32` | `small_preview_offset` |
| `0x4C` | `u32` | `print_time_s` | `0x50` | `u32` | `projector_type` |
| `0x54` | `f32` | `bottom_lift_height_mm` | `0x58` | `f32` | `bottom_lift_speed_mm_min` |
| `0x5C` | `f32` | `lift_height_mm` | `0x60` | `f32` | `lift_speed_mm_min` |
| `0x64` | `f32` | `retract_speed_mm_min` | `0x68` | `f32` | `material_ml` |
| `0x6C` | `f32` | `material_g` | `0x70` | `f32` | `material_cost` |
| `0x74` | `f32` | `bottom_light_off_delay_s` | `0x78` | `u32` | `unknown_3` |
| `0x7C` | `u16` | `light_pwm` | `0x7E` | `u16` | `bottom_light_pwm` |
| `0x80` | `u32` | `layer_xor_key` | `0x84` | `f32` | `bottom_lift_height_2_mm` |
| `0x88` | `f32` | `bottom_lift_speed_2_mm_min` | `0x8C` | `f32` | `lift_height_2_mm` |
| `0x90` | `f32` | `lift_speed_2_mm_min` | `0x94` | `f32` | `retract_height_2_mm` |
| `0x98` | `f32` | `retract_speed_2_mm_min` | `0x9C` | `f32` | `rest_after_lift_s` |
| `0xA0` | `u32` | `machine_name_offset` | `0xA4` | `u32` | `machine_name_size` |
| `0xA8` | `u8` | `anti_alias_flag` | `0xA9` | `u16` | `padding` |
| `0xAB` | `u8` | `per_layer_settings` | `0xAC` | `u32` | `modified_timestamp_minutes` |
| `0xB0` | `u32` | `anti_alias_level` | `0xB4` | `f32` | `rest_after_retract_s` |
| `0xB8` | `f32` | `rest_after_lift_2_s` | `0xBC` | `u32` | `transition_layer_count` |
| `0xC0` | `f32` | `bottom_retract_speed_mm_min` | `0xC4` | `f32` | `bottom_retract_speed_2_mm_min` |
| `0xC8` | `u32` | `padding_1` | `0xCC` | `f32` | `four_1` |
| `0xD0` | `u32` | `padding_2` | `0xD4` | `f32` | `four_2` |
| `0xD8` | `f32` | `rest_after_retract_2_s` | `0xDC` | `f32` | `rest_after_lift_3_s` |
| `0xE0` | `f32` | `rest_before_lift_s` | `0xE4` | `f32` | `bottom_retract_height_2_mm` |
| `0xE8` | `u32` | `unknown_6` | `0xEC` | `u32` | `unknown_7` |
| `0xF0` | `u32` | `unknown_8` | `0xF4` | `u32` | `last_layer_index` |
| `0xF8` | `u32` | `padding_3` | `0xFC` | `u32` | `padding_4` |
| `0x100` | `u32` | `padding_5` | `0x104` | `u32` | `padding_6` |
| `0x108` | `u32` | `notice_offset` | `0x10C` | `u32` | `notice_size` |
| `0x110` | `u32` | `padding_7` | `0x114` | `u32` | `resin_parameters_offset` |
| `0x118` | `u32` | `padding_8` | `0x11C` | `u32` | `padding_9` |

Layout and field names are [observed] from the public specification. Lumislice
uses these writer policies:

- Legacy light-off fields are zero; `rest_after_retract_s` carries the configured
  wait before cure. [observed]
- `anti_alias_flag = 0x0F` and `unknown_8 = 4`, matching UVtools' encrypted-writer
  defaults. These values are container defaults, not semantic claims about AA or
  the unknown field. [observed]
- `last_layer_index = layer_count - 1`, or zero for an empty job. [observed]
- `per_layer_settings = 0`, while 88-byte layer definitions remain present.
  [observed]
- Notice bytes are zero. [inference]
- Unknown and padding fields not explicitly assigned a container default are zero.
  [inference]

## Signature

`checksum_value` is serialized as eight little-endian bytes and hashed with
SHA-256. The resulting 32-byte hash is AES-256-CBC encrypted with the same
material as the settings block and stored at `signature_offset`. The reader
recomputes and compares all 32 bytes before parsing layers. [observed]

This signature authenticates the checksum value, not the whole file. It must not
be described as a whole-container integrity signature. [observed]

## Preview header (16 bytes)

| Offset | Type | Name | Meaning | Evidence |
|---:|---|---|---|---|
| `0x00` | `u32` | `resolution_x` | Preview width. | [observed] |
| `0x04` | `u32` | `resolution_y` | Preview height. | [observed] |
| `0x08` | `u32` | `image_offset` | Absolute payload offset. | [observed] |
| `0x0C` | `u32` | `image_length` | RGB15/RLE15 payload length. | [observed] |

Lumislice writes 400×300 large and 200×125 small previews using the same
projection and RLE codec as unencrypted CTB. [observed]

## Resin parameters (version 5)

The fixed portion is 40 bytes, followed by unterminated resin-type, resin-name,
and machine-name strings. Lumislice leaves the first two strings empty and
places the machine name immediately after the fixed portion. [observed] layout;
[inference] string policy.

| Offset | Type | Name | Meaning | Evidence |
|---:|---|---|---|---|
| `0x00` | `u32` | `padding_1` | Zero. | [inference] |
| `0x04` | `u8[4]` | `resin_color_bgra` | Zero. | [inference] |
| `0x08` | `u32` | `machine_name_offset` | Absolute machine-name offset. | [observed] |
| `0x0C` | `u32` | `resin_type_length` | Zero in Lumislice output. | [inference] |
| `0x10` | `u32` | `resin_type_offset` | Absolute offset, equal to machine-name offset when empty. | [observed] |
| `0x14` | `u32` | `resin_name_length` | Zero in Lumislice output. | [inference] |
| `0x18` | `u32` | `resin_name_offset` | Absolute offset, equal to machine-name offset when empty. | [observed] |
| `0x1C` | `u32` | `machine_name_length` | Machine-name byte length. | [observed] |
| `0x20` | `f32` | `resin_density_g_ml` | Job density, default 1.1. | [observed] |
| `0x24` | `u32` | `padding_2` | Zero. | [inference] |

## Layer pointer (16 bytes)

| Offset | Type | Name | Meaning | Evidence |
|---:|---|---|---|---|
| `0x00` | `u32` | `layer_offset` | Page-relative offset of 88-byte layer definition. | [observed] |
| `0x04` | `u32` | `page_number` | 4 GiB page number; zero for files below 4 GiB. | [observed] |
| `0x08` | `u32` | `layer_table_size` | 88. | [observed] |
| `0x0C` | `u32` | `padding_2` | Zero. | [inference] |

## Layer definition (88 bytes)

| Offset | Type | Name | Offset | Type | Name |
|---:|---|---|---:|---|---|
| `0x00` | `u32` | `table_size` (88) | `0x04` | `f32` | `position_z_mm` |
| `0x08` | `f32` | `exposure_s` | `0x0C` | `f32` | `light_off_delay_s` |
| `0x10` | `u32` | `layer_data_offset` | `0x14` | `u32` | `page_number` |
| `0x18` | `u32` | `data_length` | `0x1C` | `u32` | `unknown_3` |
| `0x20` | `u32` | `encrypted_data_offset` | `0x24` | `u32` | `encrypted_data_length` |
| `0x28` | `f32` | `lift_height_mm` | `0x2C` | `f32` | `lift_speed_mm_min` |
| `0x30` | `f32` | `lift_height_2_mm` | `0x34` | `f32` | `lift_speed_2_mm_min` |
| `0x38` | `f32` | `retract_speed_mm_min` | `0x3C` | `f32` | `retract_height_2_mm` |
| `0x40` | `f32` | `retract_speed_2_mm_min` | `0x44` | `f32` | `rest_before_lift_s` |
| `0x48` | `f32` | `rest_after_lift_s` | `0x4C` | `f32` | `rest_after_retract_s` |
| `0x50` | `f32` | `light_pwm` | `0x54` | `u32` | `unknown_6` |

`layer_data_offset` points immediately after the 88-byte definition. RLE bytes
begin there and occupy `data_length` bytes. Optional AES range offset/length is
relative to the RLE payload, not the file. Lumislice writes both optional fields
as zero; its reader decrypts a nonempty range in place before applying the layer
XOR derivation. [observed]

## Layer encryption and RLE

The layer seed comes from `layer_xor_key` in encrypted settings and is nonzero in
Lumislice output. For zero-based layer index `i`, UVtools publishes wrapping
32-bit arithmetic equivalent to:

```text
init = seed * 0x2D83CDAC + 0xD8A83423
key  = (i * 0x1E1530CD + 0xEC3D47CD) * init
```

For byte index `j` in the layer's RLE stream, XOR with byte `(j mod 4)` of `key`,
then add `init` to `key` after every four bytes. All operations wrap at 32 bits.
The same transform encrypts and decrypts. [observed]

After undoing any optional AES range and the layer XOR transform, decode the
standard CTB gray7 RLE described in [`ctb-v4-format.md`](ctb-v4-format.md). AA=1
uses thresholded RLE; higher levels use grayscale RLE. The reader requires the
decoded count to equal `resolution_x * resolution_y`. [observed]

## Verification

- Unit tests cover AES-CBC symmetry, layer-XOR symmetry, self-contained
  write/read layer identity, encrypted settings defaults, optional AES ranges,
  material-length validation, and bad-signature rejection.
- UVtools 7.2.0 opened a 200-layer Lumislice encrypted cube with no external key
  input and extracted all 200 layers. Every extracted PNG was byte-identical to
  extraction of the equivalent unencrypted Lumislice job. [observed]
- The reference slicer (version 1.4.1) opened the same file successfully and
  displayed its 200 layers and cube preview. It writes encrypted CTB v5 for every
  printer profile tested, not unencrypted CTB v4. [observed]
