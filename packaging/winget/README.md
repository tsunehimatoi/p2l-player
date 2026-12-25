# WinGet Packaging (`tsunehimatoi.p2l-player`)

This directory contains the manifest generator for publishing **p2l-player** to [`microsoft/winget-pkgs`](https://github.com/microsoft/winget-pkgs) under PackageIdentifier `tsunehimatoi.p2l-player` (`Moniker: p2l-player`).

## Package Design

- **PackageIdentifier**: `tsunehimatoi.p2l-player` (allows `winget install p2l-player` and `winget install tsunehimatoi.p2l-player`)
- **InstallerType**: `zip` with `NestedInstallerType: portable` (`x64` & `arm64` portable archives)
- **Command Alias**: exposes `p2l-player` on PATH automatically via WinGet's portable shim (`PortableCommandAlias: p2l-player`).

## Generate & Validate Locally

From an existing GitHub Release (reads `SHA256SUMS.txt` automatically):

```powershell
python packaging/winget/generate_manifests.py --version <version> --from-release --validate
```

## First-Time Submission to `microsoft/winget-pkgs`

1. Publish a GitHub Release (`v<version>`) containing `p2l-player-v<version>-windows-x64.zip`, `p2l-player-v<version>-windows-arm64.zip`, and `SHA256SUMS.txt`.
2. Run `python packaging/winget/generate_manifests.py --version <version> --from-release --validate`.
3. Copy `packaging/winget/manifests/t/tsunehimatoi/p2l-player/<version>/` into your fork of `microsoft/winget-pkgs` under `manifests/t/tsunehimatoi/p2l-player/<version>/` and open a PR (`New package: tsunehimatoi.p2l-player version <version>`).
4. Once the initial package is merged, set repository variable `WINGET_PUBLISH_ENABLED=true` and secret `WINGET_TOKEN` so `.github/workflows/release.yml` opens update PRs automatically on future releases.
