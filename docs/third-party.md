# Third-party components

## CSG selection: manifold-rust

`lumislice-mesh-ops` uses **manifold-rust 0.19.6** for constructive solid geometry, Minkowski erosion, and boolean subtraction. It is a pure Rust port of Emmett Lalish's Manifold geometry kernel used in OpenSCAD. The crate is licensed under **Apache-2.0** and does not require a C++ toolchain.

Selection result: the crate builds on Windows and the hollowing and drain-hole tests pass. Its pure Rust API fits the cross-platform build.

Evidence of adoption and maintenance:

- **328,756 downloads** on crates.io, with 327,410 recent downloads, checked for version 0.19.6.
- **11 reverse dependencies**, including `solidmesh-mesh`, `jackdaw_csg`, `cutrail`, `morphit`, `threers`, and `zumen-geom3d`.
- MatterHackers sponsors the port and uses its mesh booleans in production 3D-printing workflows.
- The port implements the Manifold v3.5.4 algorithms and documents its ported test suite and validation against the C++ reference.

Sources:
- <https://crates.io/crates/manifold-rust>
- <https://crates.io/api/v1/crates/manifold-rust/reverse_dependencies>
- <https://github.com/larsbrubaker/manifold-rust>
- <https://github.com/elalish/manifold>
- <https://docs.rs/manifold-rust/0.19.6/manifold_rust/>

`manifold3d` was also evaluated. Its API and Apache-2.0 OR MIT license are suitable, but the C++/CMake toolchain is not needed for the selected implementation.

## Transitive dependencies added with manifold-rust

| Crate | Role | License |
| --- | --- | --- |
| `autocfg` 1.5.1 | Compiler-feature configuration for build scripts | Apache-2.0 OR MIT |
| `clipper2-rust` 1.3.0 | Polygon clipping and offsets used by the geometry kernel | BSL-1.0 |
| `dashu-base` 0.5.1 | Shared numeric types for exact geometry arithmetic | MIT OR Apache-2.0 |
| `dashu-int` 0.5.1 | Arbitrary-precision signed integers | MIT OR Apache-2.0 |
| `dashu-ratio` 0.5.1 | Arbitrary-precision rational arithmetic | MIT OR Apache-2.0 |
| `num-modular` 0.6.5 | Modular arithmetic | Apache-2.0 |
| `num-traits` 0.2.19 | Numeric traits used by geometry dependencies | MIT OR Apache-2.0 |
| `rustc-hash` 2.1.4 | Fast deterministic hash maps | Apache-2.0 OR MIT |
| `rustversion` 1.0.23 | Compiler-version-sensitive procedural macros | MIT OR Apache-2.0 |
| `static_assertions` 1.1.0 | Compile-time assertions | MIT OR Apache-2.0 |

These versions come from `Cargo.lock` and `cargo tree --format "{p} {l}"`. License metadata was checked against the complete workspace tree, including transitive dependencies.

An automated `cargo deny check licenses` run was attempted, but cargo-deny could not be compiled in this environment because the Rust GNU linker could not find `dlltool.exe`. The verified fallback is `cargo tree --format "{p} {l}"` plus the complete license list above; no MSYS2 or other toolchain components are required by the project.

## Support generation

`lumislice-supports` uses the same **manifold-rust** component for support-body and raft boolean unions. Support profiles are loaded from the repository's deduplicated TOML tables; no additional geometry package is required. The detection code uses triangle normals, centroid contact points, and connected components instead of a ray-casting library, so `parry3d` is not added.

## GUI stack

The GUI uses `eframe` and `egui-wgpu` 0.38.0 with `wgpu` 30.0.2. The viewport is an `egui_wgpu` paint callback with a WGSL shader. Craft was evaluated at commit `ff3ef99e1f7a5f314c9260f9ab0334e2cc847f69`; its requested UI and mesh crates resolve 568 packages and additional UI forks. The smaller standard stack builds and runs the required window without those forks.

| Crate | Use | License | Adoption and maintenance evidence |
| --- | --- | --- | --- |
| `eframe` 0.38.0 | Native application shell and `egui` UI | MIT OR Apache-2.0 | 24,527,067 crates.io downloads; the `egui` project is used by Rerun and a broad Rust GUI ecosystem. |
| `egui-wgpu` 0.38.0 | Paint callbacks and renderer integration | MIT OR Apache-2.0 | 9,118,914 downloads; maintained with `eframe` in the `egui` repository. |
| `wgpu` 30.0.2 | Cross-platform GPU rendering | MIT OR Apache-2.0 | 27,267,128 downloads; the graphics API used by Bevy and other Rust graphics applications. |
| `rfd` 0.18.0 | Native model-open and CTB-save dialogs | MIT | 21,957,828 downloads; actively maintained native dialog library. |
| `stl_io` 0.11.1 | Binary and ASCII STL reading | MIT | 2,531,177 downloads and a Rust 1.85 maintenance release. |
| `tobj` 4.0.5 | Wavefront OBJ reading and triangulation | MIT | 3,354,940 downloads, 805,235 recent downloads, and a release four months before the check. |
| `threemf` 0.8.1 | 3MF model reading and unit conversion | 0BSD | 27,756 downloads; compact, actively maintained 3MF reader with no native runtime requirement. |
| `image` 0.25.10 | PNG decoding for application branding | MIT OR Apache-2.0 | 99,248,927 downloads; maintained by the image-rs project. |
| `bytemuck` 1.25.2 | Checked vertex and camera buffer layout | Zlib OR Apache-2.0 OR MIT | 274,211,688 downloads; widely used by Rust graphics crates, including `wgpu` and `egui`. |

Sources:
- <https://crates.io/crates/eframe>
- <https://crates.io/crates/egui-wgpu>
- <https://crates.io/crates/wgpu>
- <https://crates.io/crates/rfd>
- <https://crates.io/crates/stl_io>
- <https://crates.io/crates/tobj>
- <https://crates.io/crates/threemf>
- <https://crates.io/crates/image>
- <https://crates.io/crates/bytemuck>
- <https://github.com/emilk/egui>
- <https://github.com/gfx-rs/wgpu>
- <https://github.com/storytold/craft-libs>

The complete workspace tree was checked with `cargo tree --format "{p} {l}"`. The 239 package/version/license rows for the Windows build use MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, 0BSD, Zlib, ISC, BSL-1.0, CC0-1.0, MIT-0, Unlicense, Unicode-3.0, OFL-1.1, and Ubuntu-font-1.0 terms. `self_cell` offers Apache-2.0 OR GPL-2.0-only and is used under Apache-2.0. The font licenses apply to the fonts embedded by `egui`. No GUI dependency uses a copyleft-only license.

## Anycubic output support

| Crate | Use | License | Adoption evidence |
| --- | --- | --- | --- |
| `serde_json` 1.0.157 | Photon Workshop machine and layer manifests | MIT OR Apache-2.0 | 1,776,665,386 crates.io downloads; maintained in the serde project. |
| `zip` 9.9.0 | ZIP container assembly and test reading | MIT | 380,820,541 downloads; stored entries avoid a compression-code dependency. |
| `png` 0.18.1 | RGB preview encoding | MIT OR Apache-2.0 | 343,868,956 downloads; pure Rust PNG codec. |

Sources: <https://crates.io/crates/serde_json>, <https://crates.io/crates/zip>, and <https://crates.io/crates/png>. Their versions and transitive licenses were checked in the updated workspace `cargo tree` output.

## Existing workspace dependencies

The workspace also uses `byteorder`, `thiserror`, `aes`, `sha2`, `serde`, and `toml`, together with their transitive dependencies. Their package metadata lists MIT OR Apache-2.0, MIT, Apache-2.0, Unlicense OR MIT, and Unicode-3.0 license terms. The complete dependency tree is checked in every dependency update.

## Native text-to-model runtime

The generation adapter pins **stable-diffusion.cpp** `master-1247-bb5af6a`, commit `bb5af6a8ae0eb55b76586a1b0874e11dfdd701b3`, by leejet and contributors under **MIT**. The validated Windows Vulkan archive is `sd-master-bb5af6a-bin-win-vulkan-x64.zip`, 32,690,540 bytes, SHA-256 `e7eb629d08ba95cb8352e4262e6c11f9151db61631c83619287dc916ca7cb59e`.

Sources and licence:
- <https://github.com/leejet/stable-diffusion.cpp/tree/bb5af6a8ae0eb55b76586a1b0874e11dfdd701b3>
- <https://github.com/leejet/stable-diffusion.cpp/blob/bb5af6a8ae0eb55b76586a1b0874e11dfdd701b3/LICENSE>
- <https://github.com/leejet/stable-diffusion.cpp/releases/tag/master-1247-bb5af6a>

The sequential generation route also reserves the immutable **Lux3D** commit `e0991344b2ad7e31cca1e79bfb47d76b1a9ce8bb` and its Candle fork commit `be7d97eedce095de25ec9f9968bc66648ed41887`, both under **Apache-2.0**. Modified Apache-licensed integration files must retain their licence headers and be marked as modified.

Model artefacts are referenced by immutable revision, exact byte size and SHA-256 in `crates/lumislice-gen/manifests/text-to-image.json` and `crates/lumislice-gen/src/pins.rs`:

| Component | Upstream | Licence |
| --- | --- | --- |
| Z-Image-Turbo Q4_K GGUF | `leejet/Z-Image-Turbo-GGUF` at `c61c0e422dc8b541b7548cf33a4ef8302b0f8085` | Apache-2.0 |
| Qwen3-4B Instruct 2507 Q4_K_M GGUF | `unsloth/Qwen3-4B-Instruct-2507-GGUF` at `a06e946bb6b655725eafa393f4a9745d460374c9` | Apache-2.0 |
| Z-Image VAE | `Comfy-Org/Z-Image-Turbo` at `6fc90a3b1b653e935a0d175e260736de25b84df5` | Apache-2.0 |
| BiRefNet raw safetensors | `ZhengPeng7/BiRefNet` at `e2bf8e4460fc8fa32bba5ea4d94b3233d367b0e4` | MIT |
| TripoSG Q8_0 GGUF | `oxide-lab/TripoSG-GGUF` at `40e9349ff62f2270544f1bd11ca7104a9a77c6fe` | MIT |

Distributed model/runtime packages must include the corresponding upstream licence texts. The adapter and manifest do not grant rights to redistribute model weights; upstream terms continue to apply.
