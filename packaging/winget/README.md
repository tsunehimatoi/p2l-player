# WinGet Packaging (`tsunehimatoi.p2l-player`)

This directory contains the manifest generator for publishing **p2l-player** to [`microsoft/winget-pkgs`](https://github.com/microsoft/winget-pkgs) under PackageIdentifier `tsunehimatoi.p2l-player` (`Moniker: p2l-player`).

## Package Design

- **PackageIdentifier**: `tsunehimatoi.p2l-player` (allows `winget install p2l-player` and `winget install tsunehimatoi.p2l-player`)
- **InstallerType**: `inno` (`p2l-player-v<version>-windows-{x64,arm64}-setup.exe`, built from `packaging/windows/p2l-player.iss`) supporting both `user` (`/CURRENTUSER`, default, no UAC) and `machine` (`/ALLUSERS`) scopes
- **File Associations**: registers `.p2lrt`, `.moc3`, `.qdpreview` (plus Explorer "Open With" for `.model3.json` and folder context menu "Browse Live2D Models with p2l-player")
- **Portable ZIP Fallback**: `--installer-type zip` remains supported for generating `NestedInstallerType: portable` manifests if needed

## Generate & Validate Locally

From an existing GitHub Release (reads `SHA256SUMS.txt` automatically):

```powershell
python packaging/winget/generate_manifests.py --version <version> --from-release --validate
```

Run generator unit tests:

```powershell
python -m unittest discover -s packaging/winget
```

## First-Time Submission to `microsoft/winget-pkgs`

1. Publish a GitHub Release (`v<version>`) containing `p2l-player-v<version>-windows-x64-setup.exe`, `p2l-player-v<version>-windows-arm64-setup.exe`, and `SHA256SUMS.txt`.
2. Run `python packaging/winget/generate_manifests.py --version <version> --from-release --validate`.
3. Copy `packaging/winget/manifests/t/tsunehimatoi/p2l-player/<version>/` into your fork of `microsoft/winget-pkgs` under `manifests/t/tsunehimatoi/p2l-player/<version>/` and open a PR (`New package: tsunehimatoi.p2l-player version <version>`).
4. Once the initial package is merged, set repository variable `WINGET_PUBLISH_ENABLED=true` and secret `WINGET_TOKEN` so `.github/workflows/release.yml` opens update PRs automatically on future releases.
