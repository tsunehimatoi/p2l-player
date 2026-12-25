#!/usr/bin/env python3
"""Unit tests for the tsunehimatoi.p2l-player WinGet manifest generator."""

from __future__ import annotations

from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import generate_manifests as gm


class GenerateManifestsTest(unittest.TestCase):
    def test_parse_checksums_handles_exe_and_zip_entries(self) -> None:
        sha_a = "a" * 64
        sha_b = "b" * 64
        sha_c = "c" * 64
        parsed = gm.parse_checksums(
            f"{sha_a}  p2l-player-v0.1.0-windows-x64-setup.exe\n"
            f"{sha_b} *p2l-player-v0.1.0-windows-arm64-setup.exe\n"
            f"{sha_c}  p2l-player-v0.1.0-windows-x64.zip\n"
        )
        self.assertEqual(parsed["p2l-player-v0.1.0-windows-x64-setup.exe"], sha_a.upper())
        self.assertEqual(parsed["p2l-player-v0.1.0-windows-arm64-setup.exe"], sha_b.upper())
        self.assertEqual(parsed["p2l-player-v0.1.0-windows-x64.zip"], sha_c.upper())

    def test_generate_manifests_defaults_to_inno_setup_with_file_extensions(self) -> None:
        sha_x64 = "1" * 64
        sha_arm = "2" * 64
        with tempfile.TemporaryDirectory() as tmp:
            out = gm.generate_manifests(
                "0.2.0",
                Path(tmp),
                x64_sha256=sha_x64,
                arm64_sha256=sha_arm,
                release_date="2026-12-26",
            )
            installer_yaml = (out / "tsunehimatoi.p2l-player.installer.yaml").read_text(encoding="utf-8")
            self.assertIn("InstallerType: inno", installer_yaml)
            self.assertIn(f"ProductCode: '{gm.INNO_PRODUCT_CODE}'", installer_yaml)
            self.assertIn("FileExtensions:\n- p2lrt\n- moc3\n- qdpreview\n", installer_yaml)
            self.assertIn("p2l-player-v0.2.0-windows-x64-setup.exe", installer_yaml)
            self.assertIn("p2l-player-v0.2.0-windows-arm64-setup.exe", installer_yaml)
            self.assertIn("Scope: user", installer_yaml)
            self.assertIn("Custom: /CURRENTUSER", installer_yaml)
            self.assertIn("Scope: machine", installer_yaml)
            self.assertIn("Custom: /ALLUSERS", installer_yaml)
            self.assertIn(sha_x64, installer_yaml)
            self.assertIn(sha_arm, installer_yaml)

            locale_yaml = (out / "tsunehimatoi.p2l-player.locale.en-US.yaml").read_text(encoding="utf-8")
            self.assertIn("Moniker: p2l-player", locale_yaml)
            self.assertIn("License: MIT", locale_yaml)
            self.assertTrue((out / "tsunehimatoi.p2l-player.locale.zh-CN.yaml").is_file())
            self.assertTrue((out / "tsunehimatoi.p2l-player.locale.ja-JP.yaml").is_file())
            self.assertTrue((out / "tsunehimatoi.p2l-player.locale.ko-KR.yaml").is_file())

    def test_generate_manifests_supports_portable_zip_mode(self) -> None:
        sha_x64 = "3" * 64
        sha_arm = "4" * 64
        with tempfile.TemporaryDirectory() as tmp:
            out = gm.generate_manifests(
                "0.2.0",
                Path(tmp),
                x64_sha256=sha_x64,
                arm64_sha256=sha_arm,
                installer_type="zip",
            )
            installer_yaml = (out / "tsunehimatoi.p2l-player.installer.yaml").read_text(encoding="utf-8")
            self.assertIn("InstallerType: zip", installer_yaml)
            self.assertIn("NestedInstallerType: portable", installer_yaml)
            self.assertIn("RelativeFilePath: p2l-player-v0.2.0-windows-x64\\p2l-player.exe", installer_yaml)
            self.assertIn("RelativeFilePath: p2l-player-v0.2.0-windows-arm64\\p2l-player.exe", installer_yaml)
            self.assertIn("PortableCommandAlias: p2l-player", installer_yaml)
            self.assertIn("- qdpreview", installer_yaml)
            self.assertIn(sha_x64, installer_yaml)
            self.assertIn(sha_arm, installer_yaml)


if __name__ == "__main__":
    unittest.main()
