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
    def test_parse_checksums_handles_standard_and_binary_prefixes(self) -> None:
        sha_a = "a" * 64
        sha_b = "b" * 64
        parsed = gm.parse_checksums(
            f"{sha_a}  p2l-player-v0.1.0-windows-x64.zip\n"
            f"{sha_b} *p2l-player-v0.1.0-windows-arm64.zip\n"
        )
        self.assertEqual(parsed["p2l-player-v0.1.0-windows-x64.zip"], sha_a.upper())
        self.assertEqual(parsed["p2l-player-v0.1.0-windows-arm64.zip"], sha_b.upper())

    def test_generate_manifests_writes_expected_portable_zip_structure(self) -> None:
        sha_x64 = "1" * 64
        sha_arm = "2" * 64
        with tempfile.TemporaryDirectory() as tmp:
            out = gm.generate_manifests(
                "0.1.0",
                Path(tmp),
                x64_sha256=sha_x64,
                arm64_sha256=sha_arm,
                release_date="2026-12-25",
            )
            installer_yaml = (out / "tsunehimatoi.p2l-player.installer.yaml").read_text(encoding="utf-8")
            self.assertIn("InstallerType: zip", installer_yaml)
            self.assertIn("NestedInstallerType: portable", installer_yaml)
            self.assertIn("RelativeFilePath: p2l-player-v0.1.0-windows-x64\\p2l-player.exe", installer_yaml)
            self.assertIn("RelativeFilePath: p2l-player-v0.1.0-windows-arm64\\p2l-player.exe", installer_yaml)
            self.assertIn("PortableCommandAlias: p2l-player", installer_yaml)
            self.assertIn(sha_x64, installer_yaml)
            self.assertIn(sha_arm, installer_yaml)

            locale_yaml = (out / "tsunehimatoi.p2l-player.locale.en-US.yaml").read_text(encoding="utf-8")
            self.assertIn("Moniker: p2l-player", locale_yaml)
            self.assertIn("License: MIT", locale_yaml)
            self.assertTrue((out / "tsunehimatoi.p2l-player.locale.zh-CN.yaml").is_file())
            self.assertTrue((out / "tsunehimatoi.p2l-player.locale.ja-JP.yaml").is_file())
            self.assertTrue((out / "tsunehimatoi.p2l-player.locale.ko-KR.yaml").is_file())


if __name__ == "__main__":
    unittest.main()
