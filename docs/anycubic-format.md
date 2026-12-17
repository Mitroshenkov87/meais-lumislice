# Anycubic Photon Workshop output

## Supported archive variants

`lumislice-fileformats::anycubic` writes these suffixes: `pm4u`, `pm7`, `pm7m`, `pwsz`, `pp1`, and `pp1m`. The CLI selects the suffix from the printer entry in `crates/lumislice-core/data/output-formats.toml`; `--format` accepts the same names.

Each file is a ZIP archive containing:

- `anycubic_photon_resins.pwsp`: machine geometry, resolution, pixel size, resin and exposure settings.
- `layers_controller.conf`: layer count, Z positions, exposure and lift parameters.
- `print_info.json` and `software_info.conf`.
- `preview_images/preview_0.png` and `preview_1.png`.
- `layer_images/layer_N.pw0Img`: layer images in PW0 nibble RLE.

The codec quantizes each pixel to its high nibble. Runs from 1 to 15 pixels use one byte for intermediate gray values. Black and white runs use a four-bit color code and a 12-bit length, split at 4095 pixels. Encoding and decoding tests cover long runs, mixed gray values, truncated streams and full archive round trips.

## Binary variants

`lumislice-fileformats::anycubic_binary` writes and reads the shared binary `ANYCUBIC` container in versions 1 and 515–518. Central `OutputFormat` parsing and native dispatch support:

- `pws`, `pw0`, `pwx`, `dlp`, `dl2p`, `pwmx`, `pmx2`, `pwmb`, `px6s`, `pwmo`.
- `pwms`, `pwma`, `pmsq`, `pwc`.
- `pm3`, `pm3m`, `pm3r`, `pm3n`, `pm4n`.
- `pm5`, `pm5s`, `m5sp`.

PWS uses the PWS run codec; the other binary variants use PW0 nibble RLE with the generation-appropriate headers, section tables, machine metadata, previews, and layer definitions. The declared `pws` alternate for the original Anycubic Photon resolves to this binary writer. The `pw0Img` layer-entry name inside an Anycubic ZIP archive does not make the older `.pw0` binary file an archive.

## Validation

The PM4U path is checked with a 9024×5120 image at 153.408×87.04 mm and a 165 mm machine height. UVtools reads all 40 layers and reports zero issues. A UVtools conversion to PNG produces the same pixels as decoding the original PW0 entries, across all 40 layers.

Public format reference:

- <https://github.com/sn4k3/UVtools/blob/master/UVtools.Core/FileFormats/AnycubicZipFile.cs>
- <https://github.com/sn4k3/UVtools/blob/master/UVtools.Core/FileFormats/AnycubicFile.cs>
