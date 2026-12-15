# M7 physical ROG validation and release checklist

This checklist is the acceptance gate for the Windows 11 ROG laptop with an RTX 4090 Laptop 16 GB. The executable validator is `packaging/validation/Invoke-RogValidation.ps1`; installer lifecycle coverage is `packaging/tests/windows-installer-smoke.ps1`. An unchecked item remains open even if Linux mock tests pass.

## Package contract

Ordinary packages contain Vulkan generation tools and no CUDA runtime, CUDA Toolkit, Python environment, or model weights.

| Package | Generation directory |
| --- | --- |
| Windows installer and portable | `generation/` beside `lumislice.exe` |
| Linux portable | `generation/` beside `lumislice` |
| AppImage and deb | `usr/lib/lumislice/generation/` relative to `usr/bin/lumislice` |

Each directory contains `lumislice-gen-vulkan[.exe]`, `sd-cli[.exe]`, required stable-diffusion.cpp runtime libraries, `build-manifest.json`, MDL manifests, and upstream licence notices. The GUI resolves only these executable-relative locations. `packaging/generation/stage.py` records actual binary sizes and SHA-256 hashes and rejects CUDA runtime filenames.

The immutable source pins are Lux3D `e0991344b2ad7e31cca1e79bfb47d76b1a9ce8bb`, Candle `be7d97eedce095de25ec9f9968bc66648ed41887`, and stable-diffusion.cpp `bb5af6a8ae0eb55b76586a1b0874e11dfdd701b3`. The exact model revision URLs, byte sizes, and SHA-256 values are solely in `packaging/generation/manifests/models.json`. The Windows Vulkan stable-diffusion.cpp archive pin is in `tools.json`; Linux builds `sd-cli` from the same source commit with Vulkan enabled and CUDA disabled.

CUDA is an on-demand MDL choice. `cuda-packs.json` describes the two pinned stable-diffusion.cpp CUDA archives; both require traversal/symlink-safe ZIP extraction into the same `sd-cli-cuda12` runtime group after archive hash verification. After building the Lux3D CUDA executable with CUDA 12.6.0 and compute capability 89, create its installable descriptor from the actual artifacts:

```powershell
python packaging\generation\finalize-lux3d-cuda.py `
  --pack-dir C:\Lumislice\runtime\lux3d-cuda `
  --release-url https://example.org/immutable-lumislice-runtime-release `
  --output C:\Lumislice\lux3d-cuda-mdl.json
```

The pack directory must contain exactly `lumislice-gen-cuda.exe`, `cudart64_12.dll`, `cublas64_12.dll`, `cublasLt64_12.dll`, and `curand64_10.dll`. Keep stable-diffusion.cpp's separate CUDA distribution in another directory. Replace the example release URL with the actual immutable artifact location; the descriptor records content hashes, so an artifact cannot change silently.

## Local release checks

```bash
packaging/tests/run-static.sh
shellcheck packaging/package-portable.sh packaging/linux/make-appimage.sh packaging/linux/make-deb.sh packaging/tests/run-static.sh
```

The static suite uses tiny fixtures under `/tmp/lumislice-*`. It does not download weights or GPU binaries and does not claim real inference, installer execution on Windows, or UVtools validation.

## ROG setup and evidence

- [ ] Connect the original AC adapter, select Turbo/performance mode, disable AC sleep, and leave ventilation clearance.
- [ ] Record the installer and portable ZIP SHA-256, Windows build, GPU driver, `nvidia-smi`, Vulkan loader/device, and tool `build-manifest.json` files.
- [ ] Verify the five existing model blobs and `.verified` markers against the installed manifest. The validator does this again and never downloads substitutes.
- [ ] Use a real RGB photograph as `-PhotoPath`; retain its hash and a copy in the evidence directory.
- [ ] Use an MSVC developer shell so `dumpbin.exe` is available, and put `UVtoolsCmd` on `PATH` or pass its full path.
- [ ] Install optional CUDA packs through MDL. Pass their separate locations with `-CudaGenerationDir` and `-CudaSdCli`.
- [ ] Ensure the installed headless preparation interface accepts `--repair`, `--scale-height-mm`, `--prepared-mesh`, and `--preparation-report`. The report must contain `repaired`, `scaled`, `final_height_mm`, `boundary_edge_count`, `non_manifold_edge_count`, `drain_count`, `enclosed_cavity_count`, and `thickness_violation_count`. This interface belongs to the M2 integration; its absence blocks the real-chain run.

Run both backends at preview and reference settings:

```powershell
packaging\validation\Invoke-RogValidation.ps1 `
  -InstallDir 'C:\Lumislice\installed' `
  -PhotoPath 'C:\Lumislice\work\input\real-photo.jpg' `
  -ModelsDir "$env:LOCALAPPDATA\VOXPrint AI Suite\models" `
  -CudaGenerationDir 'C:\Lumislice\runtime\lux3d-cuda' `
  -CudaSdCli 'C:\Lumislice\runtime\sd-cuda\sd-cli.exe' `
  -UVtoolsCmd 'C:\Tools\UVtools\UVtoolsCmd.exe' `
  -WorkRoot 'C:\Lumislice\rog-validation-evidence'
```

The script uses 2 steps/1024 tokens for preview and 50 steps/CFG 7/2048 tokens for reference. Text uses CFG 1.0 and 8 steps. Every Z-Image, BiRefNet, and TripoSG process exits before the next starts.

## CUDA and Vulkan generation gates

For each backend, photo and text route, and preview/reference preset:

- [ ] Capabilities identify the requested backend; the executable and source pins match the build manifest.
- [ ] Text produces a valid 1024×1024 PNG. BiRefNet produces a same-size RGBA matte with at least 1% transparent and 1% opaque pixels; no RMBG-1.4/RMBG-2.0 file is requested.
- [ ] TripoSG emits exactly one terminal `done`, and the final artifact path, byte size, and SHA-256 match the event.
- [ ] Per-process VRAM is strictly below **15,360 MiB** at every 100 ms sample. A total-VRAM sample remains within 256 MiB of the pre-stage baseline for at least **1,000 ms** after exit; `free_interval_ms` is recorded for every stage.
- [ ] Stage logs show no overlapping `sd-cli`, segment, or reconstruct processes and no network/model-hub access.
- [ ] Structured cancellation emits `cancelled`, exits with code 3 within 10 seconds, publishes no artifact, and leaves no child. The final process sweep finds no Vulkan/CUDA generation or `sd-cli` orphan from either runtime directory. Also cancel and close the GUI separately during Z-Image, segmentation, and reconstruction to exercise the supervisor's process-tree cleanup.
- [ ] Save `stdout.log`, `stderr.log`, `vram.json`, timings, model hashes, GUI/runtime screenshots, and `summary.json`. Screenshots must show the real backend used.

## Preparation, slicing, and UVtools gates

For every generated mesh from every backend/route/preset combination:

- [ ] Native preparation reports deterministic repair, uniform scaling to **100.00 ±0.05 mm**, zero boundary edges, and zero non-manifold edges.
- [ ] The prepared STL has at least one drain, zero enclosed cavities, and zero reported thickness violations. Inspect the drain openings and scaled result in the GUI.
- [ ] Export CTB v5 and PM4U from the prepared mesh. The validator checks the CTB version in `print-properties` output.
- [ ] Run the following and retain the text output; both formats must end with `Issues: 0`:

```powershell
UVtoolsCmd --no-progress print-properties <file.ctb>
UVtoolsCmd --no-progress print-issues <file.ctb>
UVtoolsCmd --no-progress print-properties <file.pm4u>
UVtoolsCmd --no-progress print-issues <file.pm4u>
```

- [ ] UVtools static analysis is supplemented by a separately recorded physical-printer test before shipping a changed printer profile.

## Physical installer matrix

Create a valid `.lmsproj` fixture and model/project sentinels outside the installation directory. Run the smoke script in each row, supplying the previous installer as `-Setup` and the new installer as `-UpgradeSetup` for upgrade rows.

```powershell
packaging\tests\windows-installer-smoke.ps1 `
  -Setup C:\Lumislice\downloads\lumislice-old-setup.exe `
  -UpgradeSetup C:\Lumislice\downloads\lumislice-new-setup.exe `
  -PortableZip C:\Lumislice\downloads\lumislice-new-portable.zip `
  -ProjectFixture C:\Lumislice\work\input\valid-project.lmsproj
```

Add `-AllUsers` from an elevated shell for the all-users rows.

| Install scope | Clean install | Upgrade | Portable | Association/launch | Upgrade/uninstall preservation |
| --- | --- | --- | --- | --- | --- |
| Per-user | [ ] | [ ] | [ ] | [ ] | [ ] |
| All-users | [ ] | [ ] | [ ] | [ ] | [ ] |

For every applicable row:

- [ ] With sidecar directories absent from `PATH`, `--sidecar-report` resolves the installed Vulkan executable and `sd-cli`; all binary hashes match `build-manifest.json`.
- [ ] Desktop/start-menu shortcuts launch, Vulkan starts without the SDK, and the ordinary GUI `dumpbin /dependents` output contains no CUDA runtime.
- [ ] `.lmsproj` opens through its registered association; a direct installed headless project open/slice/export also succeeds.
- [ ] Installed GUI slicing writes a nonempty CTB. Portable sidecar discovery succeeds after extraction to a new path.
- [ ] Upgrade keeps the shared model store and existing project byte-for-byte intact. Uninstall removes installed sidecars and the application while preserving those files and their hashes.
- [ ] Record `install.log`, `upgrade.log`, association details, installer checksum, scope, and `smoke-result.json`. KI-4 stays open until both physical scopes pass.

## Product defaults and sign-off

- [ ] Compare CUDA/Vulkan quality, mask quality, load time, inference time, peak VRAM, and failures across all runs; select the default backend and quality preset from these measurements.
- [ ] Attach `summary.json`, all stage traces, preparation reports, UVtools output, installer evidence, and real runtime/GUI screenshots to the M7 record.
- [ ] Resolve every failure and rerun the affected complete chain. Do not mark M7 complete from mock, static-package, or UVtools-only evidence.
