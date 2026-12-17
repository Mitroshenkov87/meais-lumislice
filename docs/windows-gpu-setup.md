# Windows GPU setup

MEAIS Lumislice can slice on the CPU or on a hardware GPU. CPU slicing works without a discrete GPU. GPU slicing requires a hardware adapter exposed to the current Windows session and a driver supported by wgpu.

## Driver requirements

Install the current driver from NVIDIA, AMD, or Intel rather than relying on the Microsoft basic display driver. For NVIDIA cards, either the **Game Ready** or **Studio** driver is suitable; choose the branch you prefer for your other applications.

The validated configuration is:

- Windows Server 2022
- NVIDIA GeForce RTX 3080, 10 GB
- NVIDIA driver 621.24
- WDDM driver mode

## NVIDIA WDDM and TCC modes

GPU slicing needs the card in **WDDM** mode. TCC is intended for compute-only data-centre cards and does not provide the Windows display adapter path Lumislice uses.

Check the current mode in an elevated Command Prompt or PowerShell window:

```bat
nvidia-smi -q | findstr "Driver Model"
```

The output should include `WDDM`. On a supported data-centre card currently using TCC, switch to WDDM with:

```bat
nvidia-smi -dm 0
```

Run that command as administrator and reboot Windows. `nvidia-smi` must be available from the NVIDIA driver installation. GeForce cards normally use WDDM and do not need this change.

## Remote Desktop

An RDP session can expose **Microsoft Basic Render Driver** or a remote display adapter instead of the physical GPU. Lumislice rejects Microsoft Basic Render Driver, llvmpipe, SwiftShader, WARP, softpipe, lavapipe, and adapters reported as CPU devices.

With `--slicer auto`, this results in normal CPU slicing. With `--slicer gpu`, Lumislice reports that no hardware GPU was found. Install or repair the vendor driver, use a session that exposes the hardware adapter, or select CPU slicing.

## Choose a slicer backend

In the GUI, open **Prepare → Advanced → Slicer backend**. In the CLI, pass `--slicer`:

| Setting | Behavior |
| --- | --- |
| `auto` | Prefer a high-performance hardware GPU. If GPU setup or slicing fails for any reason, use the native multi-threaded CPU slicer. |
| `gpu` | Require a hardware GPU. Software-only adapters, missing drivers, device failures, and slicing errors are returned as errors. |
| `cpu` | Use the native multi-threaded CPU slicer without initializing the slicing GPU. |

The software-adapter error recommends installing the vendor GPU driver, using WDDM rather than TCC on NVIDIA cards, or selecting `--slicer cpu`.

## Check the selected adapter

A successful CLI slice prints `Slicer backend` and, when GPU slicing is active, `GPU adapter`. From the extracted portable directory, run a quick forced-GPU slice:

```bat
.\lumislice-cli.exe .\samples\cube.stl .\gpu-check.ctb --printer "Elegoo Mars 3 Pro" --layer-height 0.3 --slicer gpu
```

Look for output such as:

```text
Slicer backend: gpu
GPU adapter: NVIDIA GeForce RTX 3080 (Dx12)
```

The backend suffix can differ with the available Windows graphics API. With `--slicer auto`, a CPU fallback is reported as `Slicer backend: cpu` together with `GPU fallback` and the reason. The GUI shows the selected backend, adapter, and fallback status in its status bar after slicing.

`lumislice-cli bench-slice <model> --printer <id>` also times CPU and forced-GPU slicing and prints the GPU adapter when forced-GPU setup succeeds.

## SmartScreen and runtime notes

The Windows packages are not code-signed. If SmartScreen shows **Windows protected your PC**, verify the download against `SHA256SUMS.txt`, then choose **More info → Run anyway**.

The MinGW build used for Windows validation is self-contained with respect to compiler runtimes: its GUI imports Windows system libraries, including `msvcrt.dll`, and has no `libgcc`, `libstdc++`, or Visual C++ runtime DLL dependency. No separate MinGW runtime installation is needed for that build. If a different MSVC build reports a missing `VCRUNTIME140.dll` or related system component, install the current Microsoft Visual C++ Redistributable for x64.

Do not compress the executables with UPX or another executable packer. Packed builds previously failed with access violation `0xC0000005`; use the binaries exactly as shipped in the release archive.
