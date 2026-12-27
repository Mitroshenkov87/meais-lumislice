#!/usr/bin/env python3
import ast
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import unittest
import zipfile

REPO = Path(__file__).resolve().parents[2]
GENERATION = REPO / "packaging" / "generation"
EXPECTED_MODELS = {
    "TripoSG-1.5B-Q8_0.gguf": (
        2113981920,
        "8ec7486168916da4db6beb5af0bfae5b3db706b6204c16a194ab2d8eacc1ad03",
        "40e9349ff62f2270544f1bd11ca7104a9a77c6fe",
    ),
    "model.safetensors": (
        444473596,
        "9ab37426bf4de0567af6b5d21b16151357149139362e6e8992021b8ce356a154",
        "e2bf8e4460fc8fa32bba5ea4d94b3233d367b0e4",
    ),
    "z_image_turbo-Q4_K.gguf": (
        3864250304,
        "14b375ab4f226bc5378f68f37e899ef3c2242b8541e61e2bc1aff40976086fbd",
        "c61c0e422dc8b541b7548cf33a4ef8302b0f8085",
    ),
    "Qwen3-4B-Instruct-2507-Q4_K_M.gguf": (
        2497281120,
        "3605803b982cb64aead44f6c1b2ae36e3acdb41d8e46c8a94c6533bc4c67e597",
        "a06e946bb6b655725eafa393f4a9745d460374c9",
    ),
    "split_files/vae/ae.safetensors": (
        335304388,
        "afc8e28272cd15db3919bacdb6918ce9c1ed22e96cb12c4d5ed0fba823529e38",
        "6fc90a3b1b653e935a0d175e260736de25b84df5",
    ),
}


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def run(command, **kwargs):
    return subprocess.run(command, check=True, text=True, capture_output=True, **kwargs)


class PackagingTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="lumislice-packaging-", dir="/tmp")
        self.root = Path(self.temp.name)

    def tearDown(self):
        self.temp.cleanup()

    def stage(self, platform):
        source = self.root / f"{platform}-source"
        source.mkdir()
        suffix = ".exe" if platform == "windows" else ""
        magic = b"MZ" if platform == "windows" else b"\x7fELF"
        gen = source / f"lumislice-gen-vulkan{suffix}"
        sd = source / f"sd-cli{suffix}"
        gen.write_bytes(magic + b"lumislice generation fixture")
        sd.write_bytes(magic + b"stable diffusion fixture")
        library = source / ("ggml.dll" if platform == "windows" else "libggml.so")
        library.write_bytes(b"runtime fixture")
        output = self.root / f"{platform}-generation"
        run(
            [
                "python3",
                str(GENERATION / "stage.py"),
                "--platform",
                platform,
                "--gen",
                str(gen),
                "--sd-cli",
                str(sd),
                "--output",
                str(output),
            ]
        )
        return output

    def gui_fixtures(self):
        gui = self.root / "gui"
        cli = self.root / "cli"
        gui.write_text("#!/bin/sh\nexit 0\n")
        cli.write_text("#!/bin/sh\nexit 0\n")
        gui.chmod(0o755)
        cli.chmod(0o755)
        return gui, cli

    def test_model_manifest_has_immutable_urls_and_exact_hashes(self):
        document = json.loads((GENERATION / "manifests" / "models.json").read_text())
        self.assertEqual(document["schema"], 1)
        self.assertEqual(document["app"], "lumislice")
        self.assertEqual(document["runtimes"], ["lux3d", "stable-diffusion-cpp"])
        files = {
            item["path"]: item
            for model in document["models"]
            for item in model["files"]
        }
        self.assertEqual(set(files), set(EXPECTED_MODELS))
        total = 0
        for name, (size, digest, revision) in EXPECTED_MODELS.items():
            item = files[name]
            model = next(model for model in document["models"] if item in model["files"])
            self.assertEqual(model["version"], revision)
            self.assertEqual(item["size"], size)
            self.assertEqual(item["sha256"], digest)
            self.assertIn(f"/resolve/{revision}/", item["mirrors"][0]["url"])
            self.assertEqual(len(item["sha256"]), 64)
            total += size
        self.assertEqual(total, 9255291328)

    def test_tool_pins_and_sd_assets_are_exact(self):
        tools = json.loads((GENERATION / "manifests" / "tools.json").read_text())
        self.assertEqual(tools["lux3d"]["commit"], "e0991344b2ad7e31cca1e79bfb47d76b1a9ce8bb")
        self.assertEqual(tools["lux3d"]["candle"]["commit"], "be7d97eedce095de25ec9f9968bc66648ed41887")
        sd = tools["stable_diffusion_cpp"]
        self.assertEqual(sd["commit"], "bb5af6a8ae0eb55b76586a1b0874e11dfdd701b3")
        archive = sd["windows_vulkan_archive"]
        self.assertEqual(archive["size"], 32690540)
        self.assertEqual(archive["sha256"], "e7eb629d08ba95cb8352e4262e6c11f9151db61631c83619287dc916ca7cb59e")
        cuda = json.loads((GENERATION / "manifests" / "cuda-packs.json").read_text())
        pack = cuda["models"][0]
        self.assertTrue(pack["optional"])
        self.assertTrue(pack["on_demand"])
        self.assertEqual(pack["files"][0]["size"], 443914093)
        self.assertEqual(pack["files"][0]["sha256"], "e230487167ff7accbfdbe93dd905f5ffe2dda1b5d20151802b16c18d75fd8a32")
        self.assertEqual(pack["files"][1]["size"], 563452046)
        self.assertEqual(pack["files"][1]["sha256"], "fe20366827d357c00797eebb58244dddab7fd9a348d70090c3871004c320f38d")
        for item in pack["files"]:
            self.assertEqual(item["file_groups"], ["sd-cli-cuda12"])
            self.assertEqual(item["mirrors"][0]["source"], "url")
        self.assertEqual(len(pack["post_install"]["extract_zip"]), 2)
        self.assertTrue(pack["post_install"]["reject_traversal"])
        self.assertTrue(pack["post_install"]["reject_symlinks"])

    def test_staging_hashes_binaries_and_bundles_notices(self):
        for platform in ("windows", "linux"):
            with self.subTest(platform=platform):
                output = self.stage(platform)
                suffix = ".exe" if platform == "windows" else ""
                manifest = json.loads((output / "build-manifest.json").read_text())
                self.assertEqual(manifest["backend"], "vulkan")
                self.assertFalse(manifest["cuda_included"])
                artifacts = {item["path"]: item for item in manifest["artifacts"]}
                self.assertIn(f"lumislice-gen-vulkan{suffix}", artifacts)
                self.assertIn(f"sd-cli{suffix}", artifacts)
                for name, item in artifacts.items():
                    self.assertEqual(sha256(output / name), item["sha256"])
                    self.assertEqual((output / name).stat().st_size, item["size"])
                self.assertTrue((output / "manifests" / "models.json").is_file())
                self.assertTrue((output / "licenses" / "APACHE-2.0.txt").is_file())
                self.assertTrue((output / "licenses" / "Candle-MIT.txt").is_file())
                self.assertTrue((output / "licenses" / "dirs-sys-MIT.txt").is_file())
                self.assertIn(
                    "dirs-sys 0.5.0",
                    (output / "licenses" / "NOTICES.txt").read_text(),
                )

    def test_staging_rejects_cuda_and_missing_binaries(self):
        source = self.root / "unsafe"
        source.mkdir()
        gen = source / "gen.exe"
        sd = source / "sd-cli.exe"
        gen.write_bytes(b"MZfixture")
        sd.write_bytes(b"MZfixture")
        (source / "cudart64_12.dll").write_bytes(b"forbidden")
        result = subprocess.run(
            [
                "python3",
                str(GENERATION / "stage.py"),
                "--platform",
                "windows",
                "--gen",
                str(gen),
                "--sd-cli",
                str(sd),
                "--output",
                str(self.root / "unsafe-output"),
            ],
            text=True,
            capture_output=True,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("CUDA runtime is forbidden", result.stderr)
        self.assertFalse((self.root / "unsafe-output").exists())
        sd.unlink()
        with self.assertRaises(subprocess.CalledProcessError):
            run(
                [
                    "python3",
                    str(GENERATION / "stage.py"),
                    "--platform",
                    "windows",
                    "--gen",
                    str(gen),
                    "--sd-cli",
                    str(sd),
                    "--output",
                    str(self.root / "missing-output"),
                ]
            )

    def test_portable_archives_include_generation_layout(self):
        gui, cli = self.gui_fixtures()
        for platform in ("windows", "linux"):
            with self.subTest(platform=platform):
                generation = self.stage(platform)
                output = self.root / f"dist-{platform}"
                env = dict(os.environ, LUMISLICE_GENERATION_DIR=str(generation))
                result = run(
                    [
                        str(REPO / "packaging" / "package-portable.sh"),
                        "v0.0.0-test",
                        platform,
                        str(gui),
                        str(cli),
                        str(output),
                    ],
                    env=env,
                )
                archive = Path(result.stdout.strip())
                prefix = f"meais-lumislice-v0.0.0-test-{platform}-x86_64"
                suffix = ".exe" if platform == "windows" else ""
                expected = {
                    f"{prefix}/generation/lumislice-gen-vulkan{suffix}",
                    f"{prefix}/generation/sd-cli{suffix}",
                    f"{prefix}/generation/manifests/models.json",
                    f"{prefix}/generation/manifests/cuda-packs.json",
                    f"{prefix}/generation/licenses/NOTICES.txt",
                    f"{prefix}/generation/build-manifest.json",
                }
                if platform == "windows":
                    with zipfile.ZipFile(archive) as bundle:
                        names = set(bundle.namelist())
                else:
                    with tarfile.open(archive) as bundle:
                        names = set(bundle.getnames())
                self.assertTrue(expected.issubset(names), expected - names)
                self.assertFalse(any("cudart" in name.lower() for name in names))

    @unittest.skipUnless(shutil.which("dpkg-deb"), "dpkg-deb is unavailable")
    def test_deb_contains_installed_generation_layout(self):
        generation = self.stage("linux")
        gui, cli = self.gui_fixtures()
        output = self.root / "deb"
        env = dict(os.environ, LUMISLICE_GENERATION_DIR=str(generation))
        result = run(
            [
                str(REPO / "packaging" / "linux" / "make-deb.sh"),
                "v0.0.0-test",
                str(gui),
                str(cli),
                str(output),
            ],
            env=env,
        )
        deb = Path(result.stdout.strip().splitlines()[-1])
        extracted = self.root / "deb-root"
        run(["dpkg-deb", "-x", str(deb), str(extracted)])
        base = extracted / "usr" / "lib" / "lumislice" / "generation"
        self.assertTrue((base / "lumislice-gen-vulkan").is_file())
        self.assertTrue((base / "sd-cli").is_file())
        self.assertTrue((base / "manifests" / "models.json").is_file())
        self.assertTrue((base / "licenses" / "TripoSG-MIT.md").is_file())

    def test_appimage_contains_installed_generation_layout(self):
        generation = self.stage("linux")
        gui, cli = self.gui_fixtures()
        fake_tool = self.root / "appimagetool"
        fake_tool.write_text(
            "#!/usr/bin/env python3\n"
            "import sys, tarfile\n"
            "appdir, output = sys.argv[-2:]\n"
            "with tarfile.open(output, 'w:gz') as archive:\n"
            "    archive.add(appdir, arcname='Lumislice.AppDir')\n"
        )
        fake_tool.chmod(0o755)
        env = dict(
            os.environ,
            LUMISLICE_GENERATION_DIR=str(generation),
            LUMISLICE_APPIMAGETOOL=str(fake_tool),
        )
        result = run(
            [
                str(REPO / "packaging" / "linux" / "make-appimage.sh"),
                "v0.0.0-test",
                str(gui),
                str(cli),
                str(self.root / "appimage"),
            ],
            env=env,
        )
        image = Path(result.stdout.strip())
        with tarfile.open(image) as bundle:
            names = set(bundle.getnames())
        base = "Lumislice.AppDir/usr/lib/lumislice/generation"
        self.assertIn(f"{base}/lumislice-gen-vulkan", names)
        self.assertIn(f"{base}/sd-cli", names)
        self.assertIn(f"{base}/manifests/models.json", names)
        self.assertIn(f"{base}/licenses/NOTICES.txt", names)

    def test_cuda_pack_finalizer_emits_optional_mdl_metadata(self):
        pack = self.root / "cuda-pack"
        pack.mkdir()
        expected = (
            "lumislice-gen-cuda.exe",
            "cudart64_12.dll",
            "cublas64_12.dll",
            "cublasLt64_12.dll",
            "curand64_10.dll",
        )
        for name in expected:
            (pack / name).write_bytes(b"MZ" + name.encode())
        output = self.root / "lux3d-cuda.json"
        run(
            [
                "python3",
                str(GENERATION / "finalize-lux3d-cuda.py"),
                "--pack-dir",
                str(pack),
                "--release-url",
                "https://example.invalid/lumislice/runtime-v1",
                "--output",
                str(output),
            ]
        )
        document = json.loads(output.read_text())
        model = document["models"][0]
        self.assertTrue(model["optional"])
        self.assertTrue(model["on_demand"])
        self.assertEqual(model["version"], "e0991344b2ad7e31cca1e79bfb47d76b1a9ce8bb")
        self.assertEqual({item["path"] for item in model["files"]}, set(expected))
        for item in model["files"]:
            self.assertEqual(item["sha256"], sha256(pack / item["path"]))
            self.assertTrue(item["mirrors"][0]["url"].startswith("https://"))

    def test_installer_and_shell_sources(self):
        installer = (REPO / "packaging" / "windows" / "lumislice.iss").read_text()
        self.assertIn('Source: "{#SourceDir}\\generation\\*"', installer)
        self.assertIn("ignoreversion recursesubdirs createallsubdirs", installer)
        self.assertIn('#define AppName "MEAIS Lumislice"', installer)
        self.assertIn("DefaultDirName={autopf}\\MEAIS Lumislice", installer)
        self.assertIn("DefaultGroupName={#AppName}", installer)
        self.assertIn('Name: "{autodesktop}\\{#AppName}"', installer)
        self.assertIn("AppPublisher=MEAIS", installer)
        self.assertIn("VersionInfoCompany=MEAIS", installer)
        self.assertNotIn("[UninstallDelete]", installer)
        gui_build = (REPO / "crates" / "lumislice-gui" / "build.rs").read_text()
        self.assertIn('.set("CompanyName", "MEAIS")', gui_build)
        cli_build = (REPO / "crates" / "lumislice-cli" / "build.rs").read_text()
        self.assertIn('.set("ProductName", "MEAIS Lumislice")', cli_build)
        self.assertIn('.set("CompanyName", "MEAIS")', cli_build)
        self.assertIn('.set("OriginalFilename", "lumislice-cli.exe")', cli_build)
        self.assertIn('.set("LegalCopyright", "Aleksandr Mitroshenkov, Apache 2.0-NC")', cli_build)
        cli_manifest = (REPO / "crates" / "lumislice-cli" / "Cargo.toml").read_text()
        self.assertIn("[target.'cfg(windows)'.build-dependencies]", cli_manifest)
        self.assertIn('winresource = "0.1"', cli_manifest)
        self.assertIn('authors = ["MEAIS"]', (REPO / "Cargo.toml").read_text())
        metainfo = (REPO / "packaging" / "linux" / "lumislice.metainfo.xml").read_text()
        self.assertIn("<name>MEAIS</name>", metainfo)
        for text in (installer, gui_build, metainfo, (REPO / "packaging" / "linux" / "make-deb.sh").read_text()):
            self.assertNotIn("Lumislice contributors", text)
        installed = (REPO / "packaging" / "windows" / "test-installed-package.ps1").read_text()
        self.assertIn("'MEAIS Lumislice\\MEAIS Lumislice.lnk'", installed)
        self.assertIn("'MEAIS Lumislice.lnk'", installed)
        for script in (
            REPO / "packaging" / "package-portable.sh",
            REPO / "packaging" / "linux" / "make-appimage.sh",
            REPO / "packaging" / "linux" / "make-deb.sh",
        ):
            run(["bash", "-n", str(script)])
            self.assertIn("LUMISLICE_GENERATION_DIR", script.read_text())
        for script in GENERATION.glob("*.py"):
            ast.parse(script.read_text(), filename=str(script))

    def test_ordinary_gui_has_no_generation_or_cuda_dependency(self):
        manifest = (REPO / "crates" / "lumislice-gui" / "Cargo.toml").read_text().lower()
        for forbidden in ("lux3d", "candle", "cuda", "stable-diffusion"):
            self.assertNotIn(forbidden, manifest)

    def test_physical_validation_scripts_cover_required_gates(self):
        rog = (REPO / "packaging" / "validation" / "Invoke-RogValidation.ps1").read_text()
        for required in (
            "Assert-AlphaPopulation", "Wait-VramReleased", "VramLimitMiB = 15360",
            "CancelAfterMs", "print-issues", "Issues:\\s*0", "scale-height-mm",
            "non_manifold_edge_count", "enclosed_cavity_count", "anycubic-photon-mono-4-ultra",
            "--sidecar-report", "dumpbin", "lumislice-gen-cuda.exe",
        ):
            self.assertIn(required, rog)
        smoke = (REPO / "packaging" / "tests" / "windows-installer-smoke.ps1").read_text()
        for required in (
            "Assert-Sidecars", "Assert-Hash", "Install-Lumislice", "Uninstall-Lumislice",
            "MEAIS_MODELS_DIR", "Lumislice.Project\\shell\\open\\command", "PortableZip",
        ):
            self.assertIn(required, smoke)
        checklist = (REPO / "docs" / "m7-rog-validation.md").read_text()
        self.assertIn("15,360 MiB", checklist)
        self.assertIn("Physical installer matrix", checklist)
        self.assertIn("CTB v5 and PM4U", checklist)

    def test_packaging_requires_sidecars(self):
        gui, cli = self.gui_fixtures()
        env = dict(os.environ)
        env.pop("LUMISLICE_GENERATION_DIR", None)
        result = subprocess.run(
            [
                str(REPO / "packaging" / "package-portable.sh"),
                "v0.0.0-test",
                "linux",
                str(gui),
                str(cli),
                str(self.root / "missing-dist"),
            ],
            env=env,
            text=True,
            capture_output=True,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("LUMISLICE_GENERATION_DIR", result.stderr)


if __name__ == "__main__":
    unittest.main(verbosity=2)
