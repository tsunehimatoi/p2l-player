#!/usr/bin/env python3
"""Generate and optionally validate WinGet multi-file manifests for tsunehimatoi.p2l-player.

Supports Inno Setup installers (default: `p2l-player-v<ver>-windows-<arch>-setup.exe`,
`InstallerType: inno`) as well as portable ZIP archives (`--installer-type zip`).

Reads installer SHA-256 hashes from:
  - a local SHA256SUMS.txt (--checksums-file)
  - a GitHub Release tag (--from-release, fetches SHA256SUMS.txt over HTTPS)
  - explicit --x64-sha256 / --arm64-sha256 flags
  - local built .exe or .zip files (--x64-exe / --arm64-exe / --x64-zip / --arm64-zip)
"""

from __future__ import annotations

import argparse
import hashlib
from pathlib import Path
import re
import subprocess
import urllib.request

PACKAGE_ID = "tsunehimatoi.p2l-player"
PUBLISHER = "PSD2Live"
PACKAGE_NAME = "p2l-player"
MONIKER = "p2l-player"
REPO = "tsunehimatoi/p2l-player"
SCHEMA_VERSION = "1.9.0"
INNO_PRODUCT_CODE = "{B9C8D7E6-4F3A-421B-9C8D-7E6F5A4B3C2D}_is1"
DEFAULT_INSTALLER_TYPE = "inno"

SHA256_RE = re.compile(r"^[0-9a-fA-F]{64}$")
SEMVER_RE = re.compile(r"^\d+\.\d+\.\d+(?:[.-][0-9A-Za-z.-]+)?$")


def parse_checksums(text: str) -> dict[str, str]:
    checksums: dict[str, str] = {}
    for raw_line in text.splitlines():
        line = raw_line.strip()
        if not line:
            continue
        parts = line.split()
        if len(parts) < 2:
            continue
        digest = parts[0].strip().lower()
        name = parts[-1].strip().lstrip("*")
        if SHA256_RE.match(digest):
            checksums[name] = digest.upper()
    return checksums


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest().upper()


def fetch_release_checksums(version: str, repo: str = REPO) -> dict[str, str]:
    url = f"https://github.com/{repo}/releases/download/v{version}/SHA256SUMS.txt"
    req = urllib.request.Request(url, headers={"User-Agent": "p2l-player-winget-manifest-generator"})
    with urllib.request.urlopen(req, timeout=30) as resp:
        body = resp.read().decode("utf-8")
    return parse_checksums(body)


def validate_sha256(label: str, digest: str) -> str:
    cleaned = digest.strip().upper()
    if not SHA256_RE.match(cleaned):
        raise ValueError(f"Invalid SHA-256 for {label}: {digest!r}")
    return cleaned


def asset_filename(version: str, arch: str, installer_type: str = DEFAULT_INSTALLER_TYPE) -> str:
    if installer_type == "inno":
        return f"p2l-player-v{version}-windows-{arch}-setup.exe"
    if installer_type == "zip":
        return f"p2l-player-v{version}-windows-{arch}.zip"
    raise ValueError(f"Unsupported installer_type: {installer_type!r} (expected 'inno' or 'zip')")


def render_version_manifest(version: str) -> str:
    return (
        f"# Created using packaging/winget/generate_manifests.py\n"
        f"# yaml-language-server: $schema=https://aka.ms/winget-manifest.version.{SCHEMA_VERSION}.schema.json\n"
        f"\n"
        f"PackageIdentifier: {PACKAGE_ID}\n"
        f"PackageVersion: {version}\n"
        f"DefaultLocale: en-US\n"
        f"ManifestType: version\n"
        f"ManifestVersion: {SCHEMA_VERSION}\n"
    )


def render_installer_manifest(
    version: str,
    *,
    x64_sha256: str | None,
    arm64_sha256: str | None,
    installer_type: str = DEFAULT_INSTALLER_TYPE,
    repo: str = REPO,
    release_date: str | None = None,
) -> str:
    if installer_type not in ("inno", "zip"):
        raise ValueError(f"Unsupported installer_type: {installer_type!r} (expected 'inno' or 'zip')")
    if not x64_sha256 and not arm64_sha256:
        raise ValueError("At least one installer SHA-256 (x64 or arm64) is required.")

    lines = [
        "# Created using packaging/winget/generate_manifests.py",
        f"# yaml-language-server: $schema=https://aka.ms/winget-manifest.installer.{SCHEMA_VERSION}.schema.json",
        "",
        f"PackageIdentifier: {PACKAGE_ID}",
        f"PackageVersion: {version}",
        "Platform:",
        "- Windows.Desktop",
        "MinimumOSVersion: 10.0.17763.0",
        f"InstallerType: {installer_type}",
    ]
    if installer_type == "zip":
        lines.append("NestedInstallerType: portable")
    else:
        lines.append(f"ProductCode: '{INNO_PRODUCT_CODE}'")
    lines.extend(
        [
            "UpgradeBehavior: install",
            "Commands:",
            "- p2l-player",
            "FileExtensions:",
            "- p2lrt",
            "- moc3",
            "- qdpreview",
        ]
    )
    if release_date:
        lines.append(f"ReleaseDate: {release_date}")
    lines.append("Installers:")

    def add_inno_arch(arch: str, sha: str) -> None:
        fname = asset_filename(version, arch, "inno")
        url = f"https://github.com/{repo}/releases/download/v{version}/{fname}"
        for scope, switch in (("user", "/CURRENTUSER"), ("machine", "/ALLUSERS")):
            lines.extend(
                [
                    f"- Architecture: {arch}",
                    f"  Scope: {scope}",
                    f"  InstallerUrl: {url}",
                    f"  InstallerSha256: {sha}",
                    "  InstallerSwitches:",
                    f"    Custom: {switch}",
                ]
            )

    def add_zip_arch(arch: str, sha: str) -> None:
        folder = f"p2l-player-v{version}-windows-{arch}"
        url = f"https://github.com/{repo}/releases/download/v{version}/{folder}.zip"
        lines.extend(
            [
                f"- Architecture: {arch}",
                f"  InstallerUrl: {url}",
                f"  InstallerSha256: {sha}",
                "  NestedInstallerFiles:",
                f"  - RelativeFilePath: {folder}\\p2l-player.exe",
                "    PortableCommandAlias: p2l-player",
            ]
        )

    add_fn = add_inno_arch if installer_type == "inno" else add_zip_arch
    if x64_sha256:
        add_fn("x64", validate_sha256("x64", x64_sha256))
    if arm64_sha256:
        add_fn("arm64", validate_sha256("arm64", arm64_sha256))

    lines.extend(
        [
            "ManifestType: installer",
            f"ManifestVersion: {SCHEMA_VERSION}",
            "",
        ]
    )
    return "\n".join(lines)


def render_default_locale_manifest(version: str, repo: str = REPO) -> str:
    return (
        f"# Created using packaging/winget/generate_manifests.py\n"
        f"# yaml-language-server: $schema=https://aka.ms/winget-manifest.defaultLocale.{SCHEMA_VERSION}.schema.json\n"
        f"\n"
        f"PackageIdentifier: {PACKAGE_ID}\n"
        f"PackageVersion: {version}\n"
        f"PackageLocale: en-US\n"
        f"Publisher: {PUBLISHER}\n"
        f"PublisherUrl: https://github.com/tsunehimatoi/psd2live\n"
        f"PublisherSupportUrl: https://github.com/{repo}/issues\n"
        f"Author: tsunehimatoi\n"
        f"PackageName: {PACKAGE_NAME}\n"
        f"PackageUrl: https://github.com/{repo}\n"
        f"License: MIT\n"
        f"LicenseUrl: https://github.com/{repo}/blob/master/LICENSE\n"
        f"Copyright: Copyright (c) 2026 PSD2Live\n"
        f"ShortDescription: Fast, lightweight cross-platform Live2D (.p2lrt & Cubism) viewer and folder wall.\n"
        f"Description: >-\n"
        f"  p2l-player is a fast, lightweight cross-platform Live2D viewer and real-time GPU folder wall\n"
        f"  for .p2lrt rigs and Cubism (.moc3 / .model3.json / .qdpreview / .zip) models powered by\n"
        f"  MIT-licensed p2l-runtime with native Direct3D 12/11 acceleration, transparent desktop mode,\n"
        f"  independent native Inspector windows, and multi-GPU switching.\n"
        f"Moniker: {MONIKER}\n"
        f"Tags:\n"
        f"- p2l\n"
        f"- p2l-player\n"
        f"- p2lrt\n"
        f"- psd2live\n"
        f"- live2d\n"
        f"- viewer\n"
        f"- vtuber\n"
        f"ReleaseNotesUrl: https://github.com/{repo}/releases/tag/v{version}\n"
        f"Documentations:\n"
        f"- DocumentLabel: README\n"
        f"  DocumentUrl: https://github.com/{repo}/blob/master/README.md\n"
        f"ManifestType: defaultLocale\n"
        f"ManifestVersion: {SCHEMA_VERSION}\n"
    )


def render_extra_locales(version: str, repo: str = REPO) -> dict[str, str]:
    locales = {
        "zh-CN": (
            "轻量、极速的跨平台 Live2D（.p2lrt 与 Cubism）模型预览器与批量目录浏览工具。",
            "p2l-player 是基于 MIT 开源 p2l-runtime 构建的轻量跨平台 Live2D 模型预览器与实时 GPU 目录墙，"
            "支持 .p2lrt 与 Cubism（.moc3 / .model3.json / .qdpreview / .zip）模型、Direct3D 12/11 硬件加速、"
            "透明桌面、独立详情窗口、多显卡热切换与参数动画调试。",
            "中文文档",
            f"https://github.com/{repo}/blob/master/README.zh.md",
        ),
        "ja-JP": (
            "軽量・高速なクロスプラットフォーム Live2D（.p2lrt / Cubism）モデルビューアー＆フォルダ一覧。",
            "p2l-player は MIT ライセンスの p2l-runtime を搭載した軽量クロスプラットフォーム Live2D ビューアー＆リアルタイムモデルウォールです。"
            ".p2lrt および Cubism（.moc3 / .model3.json / .qdpreview / .zip）モデルの再生、透過デスクトップ、独立インスペクター、マルチ GPU 切替に対応します。",
            "日本語ドキュメント",
            f"https://github.com/{repo}/blob/master/README.ja.md",
        ),
        "ko-KR": (
            "가볍고 빠른 크로스 플랫폼 Live2D(.p2lrt & Cubism) 모델 뷰어 및 폴더 월.",
            "p2l-player는 MIT 라이선스 p2l-runtime 기반의 경량 크로스 플랫폼 Live2D 뷰어 및 실시간 GPU 폴더 월로 "
            ".p2lrt 및 Cubism(.moc3 / .model3.json / .qdpreview / .zip) 모델, 투명 데스크톱, 독립 인스펙터 창, 멀티 GPU 전환을 지원합니다.",
            "한국어 문서",
            f"https://github.com/{repo}/blob/master/README.ko.md",
        ),
    }
    rendered: dict[str, str] = {}
    for locale, (short_desc, desc, doc_label, doc_url) in locales.items():
        rendered[locale] = (
            f"# Created using packaging/winget/generate_manifests.py\n"
            f"# yaml-language-server: $schema=https://aka.ms/winget-manifest.locale.{SCHEMA_VERSION}.schema.json\n"
            f"\n"
            f"PackageIdentifier: {PACKAGE_ID}\n"
            f"PackageVersion: {version}\n"
            f"PackageLocale: {locale}\n"
            f"Publisher: {PUBLISHER}\n"
            f"PublisherUrl: https://github.com/tsunehimatoi/psd2live\n"
            f"PublisherSupportUrl: https://github.com/{repo}/issues\n"
            f"PackageName: {PACKAGE_NAME}\n"
            f"PackageUrl: https://github.com/{repo}\n"
            f"ShortDescription: {short_desc}\n"
            f"Description: {desc}\n"
            f"ReleaseNotesUrl: https://github.com/{repo}/releases/tag/v{version}\n"
            f"Documentations:\n"
            f"- DocumentLabel: {doc_label}\n"
            f"  DocumentUrl: {doc_url}\n"
            f"ManifestType: locale\n"
            f"ManifestVersion: {SCHEMA_VERSION}\n"
        )
    return rendered


def generate_manifests(
    version: str,
    output_root: Path,
    *,
    x64_sha256: str | None,
    arm64_sha256: str | None,
    installer_type: str = DEFAULT_INSTALLER_TYPE,
    repo: str = REPO,
    release_date: str | None = None,
) -> Path:
    if not SEMVER_RE.match(version):
        raise ValueError(f"Invalid version: {version!r}")
    publisher_segment, package_segment = PACKAGE_ID.split(".", 1)
    manifest_dir = output_root / publisher_segment[0].lower() / publisher_segment / package_segment / version
    manifest_dir.mkdir(parents=True, exist_ok=True)

    (manifest_dir / f"{PACKAGE_ID}.yaml").write_text(
        render_version_manifest(version), encoding="utf-8", newline="\n"
    )
    (manifest_dir / f"{PACKAGE_ID}.installer.yaml").write_text(
        render_installer_manifest(
            version,
            x64_sha256=x64_sha256,
            arm64_sha256=arm64_sha256,
            installer_type=installer_type,
            repo=repo,
            release_date=release_date,
        ),
        encoding="utf-8",
        newline="\n",
    )
    (manifest_dir / f"{PACKAGE_ID}.locale.en-US.yaml").write_text(
        render_default_locale_manifest(version, repo=repo), encoding="utf-8", newline="\n"
    )
    for locale, content in render_extra_locales(version, repo=repo).items():
        (manifest_dir / f"{PACKAGE_ID}.locale.{locale}.yaml").write_text(
            content, encoding="utf-8", newline="\n"
        )
    return manifest_dir


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True, help="Release version without leading v (e.g. 0.1.0)")
    parser.add_argument(
        "--installer-type",
        choices=("inno", "zip"),
        default=DEFAULT_INSTALLER_TYPE,
        help="Installer packaging type (default: inno)",
    )
    parser.add_argument(
        "--output-dir",
        type=Path,
        default=Path(__file__).resolve().parent / "manifests",
        help="Root manifests/ directory (default: packaging/winget/manifests)",
    )
    parser.add_argument("--repo", default=REPO, help=f"GitHub owner/repo (default: {REPO})")
    parser.add_argument("--checksums-file", type=Path, help="Local SHA256SUMS.txt file")
    parser.add_argument("--from-release", action="store_true", help="Fetch SHA256SUMS.txt from GitHub Release")
    parser.add_argument("--x64-sha256", help="Explicit SHA-256 hex digest for x64 installer")
    parser.add_argument("--arm64-sha256", help="Explicit SHA-256 hex digest for arm64 installer")
    parser.add_argument("--x64-exe", type=Path, help="Local windows-x64-setup.exe to hash")
    parser.add_argument("--arm64-exe", type=Path, help="Local windows-arm64-setup.exe to hash")
    parser.add_argument("--x64-zip", type=Path, help="Local windows-x64.zip to hash")
    parser.add_argument("--arm64-zip", type=Path, help="Local windows-arm64.zip to hash")
    parser.add_argument("--release-date", help="Optional YYYY-MM-DD release date")
    parser.add_argument("--validate", action="store_true", help="Run `winget validate --manifest` after generating")
    args = parser.parse_args(argv)

    version = args.version.lstrip("v")
    checksums: dict[str, str] = {}
    if args.checksums_file:
        checksums.update(parse_checksums(args.checksums_file.read_text(encoding="utf-8")))
    elif args.from_release:
        checksums.update(fetch_release_checksums(version, repo=args.repo))

    x64_name = asset_filename(version, "x64", args.installer_type)
    arm64_name = asset_filename(version, "arm64", args.installer_type)

    x64_file = args.x64_exe if args.installer_type == "inno" else args.x64_zip
    arm64_file = args.arm64_exe if args.installer_type == "inno" else args.arm64_zip

    x64_sha = args.x64_sha256 or (sha256_file(x64_file) if x64_file else checksums.get(x64_name))
    arm64_sha = args.arm64_sha256 or (sha256_file(arm64_file) if arm64_file else checksums.get(arm64_name))

    manifest_dir = generate_manifests(
        version,
        args.output_dir,
        x64_sha256=x64_sha,
        arm64_sha256=arm64_sha,
        installer_type=args.installer_type,
        repo=args.repo,
        release_date=args.release_date,
    )
    print(f"Generated WinGet manifests ({args.installer_type}) in {manifest_dir}")

    if args.validate:
        result = subprocess.run(["winget", "validate", "--manifest", str(manifest_dir)], check=False)
        return result.returncode
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
