<!-- lang: en zh ja ko -->
<p align="right"><sub><strong>English</strong> · <a href="README.zh.md">中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a></sub></p>

# <img src="assets/icons/p2l-player.svg" alt="" width="34" align="absmiddle">&nbsp; p2l-player

**Fast, lightweight cross-platform Live2D (`.p2lrt` & Cubism) viewer and live folder wall** — built in pure Rust on top of [`p2l-runtime`](https://github.com/tsunehimatoi/p2l-runtime) as part of the [PSD2Live](https://github.com/tsunehimatoi/psd2live) ecosystem. Hardware-accelerated GPU rendering, transparent desktop mode, multi-window preview, and independent inspector with zero JVM overhead.

[![Release](https://img.shields.io/github/v/release/tsunehimatoi/p2l-player?style=flat-square&label=Release&labelColor=1f2937&color=2563eb)](https://github.com/tsunehimatoi/p2l-player/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/tsunehimatoi/p2l-player/total?style=flat-square&label=Downloads&labelColor=1f2937&color=059669)](https://github.com/tsunehimatoi/p2l-player/releases)
[![Stars](https://img.shields.io/github/stars/tsunehimatoi/p2l-player?style=flat-square&label=Stars&labelColor=1f2937&color=d97706)](https://github.com/tsunehimatoi/p2l-player/stargazers)
[![License](https://img.shields.io/badge/MIT-475569?style=flat-square&label=License&labelColor=1f2937)](LICENSE)<br>
[![PSD2Live](https://img.shields.io/github/v/release/tsunehimatoi/psd2live?style=flat-square&logo=github&logoColor=white&label=PSD2Live%20%C2%B7%20Editor&labelColor=1f2937&color=2563eb)](https://github.com/tsunehimatoi/psd2live)
[![p2l-runtime](https://img.shields.io/github/v/release/tsunehimatoi/p2l-runtime?style=flat-square&logo=rust&logoColor=white&label=p2l-runtime%20%C2%B7%20Runtime%20%28MIT%29&labelColor=1f2937&color=ea580c)](https://github.com/tsunehimatoi/p2l-runtime)

[**Download**](https://github.com/tsunehimatoi/p2l-player/releases/latest) &nbsp;·&nbsp; [Features](#features) &nbsp;·&nbsp; [Performance](#performance) &nbsp;·&nbsp; [Install](#install--file-associations) &nbsp;·&nbsp; [Platforms](#platforms--gpu-backends) &nbsp;·&nbsp; [CLI & Shortcuts](#cli--shortcuts) &nbsp;·&nbsp; [Build](#build-from-source)

<img src="assets/screenshots/showcase.jpg" alt="p2l-player showcase" width="100%">

<sub>20-column live folder wall (5,704 models @ 494 FPS, third-party models blurred), independent single-model preview (996 FPS), frameless transparent desktop mode, and standalone GPU Inspector windows.</sub>

---

## Features

- **Supported Formats**: `.p2lrt`, `.model3.json`, `.moc3`, `.zip`, `QDPREVIEW`, or any directory. Powered by [`p2l-runtime`](https://github.com/tsunehimatoi/p2l-runtime) (part of the [PSD2Live](https://github.com/tsunehimatoi/psd2live) project).
- **Real-Time Folder Wall (`--grid`)**: Recursively scans entire folders with zero background daemon and **renders & animates every visible model live on GPU — not static thumbnails**. Supports 4–20 columns (`Ctrl + Wheel`), model-order scroll anchoring, multi-facet filtering & sorting (`-term` exclude), adaptive DPI texture LOD (`512`/`1024`/`2048`), persistent lossless `P2LT` texture cache, and frosted hover info cards.
- **Multi-Window & Independent Inspector**: Clicking a model opens a new independent preview window; standalone native GPU Inspector window (`Details · <model>`) exposes file/folder/texture/VRAM details, live parameter sliders with key-point snapping & overrides, motion/expression playback, live GPU adapter & backend hot-switching, and frame-rate / VSync control (`VSync`, `60`, `120`, `240 FPS`, `Uncapped`).
- **Desktop & OS Integration**: Frameless transparent desktop mode, always-on-top pin, Grid & Single right-click context menus (reveal in folder, copy path/name, filter by folder, reload), OS installers with file associations & Explorer/Finder/XDG folder actions, hardened local path/archive loading, and automatic `English` / `简体中文` / `日本語` / `한국어` localization.

---

## Performance

| Metric | Measured Result |
| --- | --- |
| Single-Model Preview | **996+ FPS** (D3D12 zero-copy) |
| Live Folder Wall (6 cols / 20 cols, 240+ models) | **1,400+ FPS / 494+ FPS** |
| Directory Scan (5,704 models, zero daemon) | **~202 ms** (`Win32 Fast`) |
| 120-Model Batch Load (512 / 1024 LOD) | **80 ms (1,496/s) / 113 ms (1,065/s)** cached · **1.5 s (79/s)** cold |
| Sequential Disk Read / Binary Size | **9.18 GB/s** · **~5.1 MB** |

### vs. Live2D Cubism 5.3 Viewer (Ratio, higher = faster / leaner)

Runtime footprint: **58× smaller** (`4.87 MB` single binary vs. `283.7 MB` bundled runtime).

| Scenario | Startup | Load | Peak RAM | Steady CPU (240 vs. 60 FPS) | Close |
| --- | ---: | ---: | ---: | ---: | ---: |
| Empty Launch | **61.1×** | — | **1.42×** | **1.0×** (`0.00%` idle) | **1.63×** |
| 8K Single-Page (31 MB) | **18.3×** | **6.51×** | **2.68×** | **2.26×** | **2.41×** |
| 6×8K Multi-Page (94 MB) | **21.0×** | **9.55×** | **1.99×** | **4.15×** | **4.17×** |
| 16K Single-Page (58 MB) | **233.8×** | **4.12×** | **1.55×** | **5.17×** | **2.42×** |

<details>
<summary>Detailed environment &amp; per-stage breakdown</summary>

- **Test rig**: Intel Core Ultra 9 275HX (24 cores), Samsung PM9A1 PCIe 4.0 NVMe SSD, Windows 11, Direct3D 12, `--release` (~5.11 MB), real library of **5,704 `.model3.json` models** (including 8K/16K atlases and 880 KB manifests with 622 motions).
- **Rig load (`fast_rig`)**: **6.60 ms** avg (`4.29 ms` p50).
- **Texture decode (60-model sample, 109 pages incl. 3× 8K)**: **73.19 ms** cold (streaming SIMD `fdeflate` + L1 downsample) / **0.60 ms** warm (`P2LT` cache, ~442 KB/page).
- **120-model jump throughput (24T)**: `2.22 GB/s` decoded BGRA @ 512 LOD (80.2 ms warm) · `6.28 GB/s` @ 1024 LOD (112.7 ms warm).
- **Top-20 largest 880 KB manifests (622 motions + 2,034 sound refs each, 512 LOD cold)**: **46.2 ms/model** serial (`< 80 ms` wall-clock on 22 threads).
- **D3D12 GPU upload & draw (35 models @ 512 LOD)**: **0.78 ms/model** upload (`1.47 GB/s` w/ mipmaps; `0.49 ms` / `2.35 GB/s` w/o mipmaps), **0.59 ms/model** draw.
- **Comparison note (Dedicated VRAM)**: `p2l-player` uses `0.65×–0.96×` Dedicated VRAM efficiency vs. Cubism 5.3 Viewer on loaded models due to full D3D12 mipmap chains, while keeping total system RAM `1.55×–2.68×` lower.

Reproduce on your own collection:

```bash
P2L_BENCH_DIR=/path/to/models cargo test --release bench_real_collection -- --ignored --nocapture
```

</details>

---

## Install & File Associations

Download prebuilt packages from [GitHub Releases](https://github.com/tsunehimatoi/p2l-player/releases):

- **Windows**:
  - **Installer**: Run `p2l-player-v*-windows-<arch>-setup.exe` (associates `.p2lrt`, `.moc3`, `.qdpreview`, registers **Open With** for `.model3.json`, and adds Explorer folder right-click **Browse Live2D Models with p2l-player**).
  - **Portable**: Extract `p2l-player-v*-windows-<arch>.zip` and run `p2l-player.exe`.
- **macOS**: Open `p2l-player-v*-macos-universal.dmg` and drag `p2l-player.app` to `/Applications` (registers Finder document & folder associations for `.p2lrt`, `.moc3`, `.qdpreview`, `.model3.json`, and folders).
- **Linux**: Extract `p2l-player-v*-linux-<arch>.tar.gz` and run `./install-desktop.sh` (installs desktop entry, MIME associations, and `~/.local/bin/p2l-player` without root; run `./install-desktop.sh --uninstall` to remove).

---

## Platforms & GPU Backends

| Platform | Default Backend & Fallback | `--backend` Options | Transparent Desktop |
| --- | --- | --- | --- |
| **Windows** | Direct3D 12 → Direct3D 11 → Software | `auto`, `d3d12`, `d3d11`, `vulkan`, `software` | DirectComposition (`WS_EX_NOREDIRECTIONBITMAP`) |
| **macOS** | Metal → Software | `auto`, `metal`, `software` | Transparent `CAMetalLayer` |
| **Linux** | OpenGL 3.3 Core → Software | `auto`, `opengl`, `vulkan`, `software` | Transparent EGL / GLX |

## CLI & Shortcuts

```bash
p2l-player [MODEL_OR_FOLDER] [--grid] [--backend=<auto|d3d12|d3d11|metal|opengl|vulkan|software>] [--gpu=<auto|0xLUID|INDEX>] [--transparent] [--topmost]
```

- `--grid` Open a directory directly in the live folder wall.
- `--gpu=<auto|0xLUID|INDEX>` Pick GPU adapter (`auto` prefers highest-VRAM discrete GPU).
- `--backend=...` Select graphics backend (`auto` default).
- `--transparent` / `--topmost` Start frameless transparent or always on top.
- `P2L_TEX_CACHE_DIR=off` Disable the persistent `P2LT` texture disk cache (or set a custom path).

| Key | Action | Key | Action |
| --- | --- | --- | --- |
| `O` | Open model | `Space` | Play / Pause |
| `B` | Browse folder (Grid) | `Tab` | Toggle Inspector window |
| `G` | Toggle Grid / Single view | `D` | Transparent desktop |
| `F` | Toggle FPS HUD | `T` | Always on top |
| `Ctrl + Wheel` | Grid columns (4–20) | `R` / `Esc` | Reset view / Exit overlay |

## Build from Source

Requires Rust 1.87+:

```bash
cargo build --release
```

## License & Third-Party Notice

Licensed under the [MIT License](LICENSE).

This project is an independent open-source viewer with no affiliation, sponsorship, or endorsement from Live2D Inc., and does not bundle any Live2D Cubism SDK binaries or headers. To load `.moc3` / `.model3.json` models, obtain `Live2DCubismCore` (`.dll` / `.dylib` / `.so`) from official channels, load it via standard search paths or the **Options** tab, and comply with Live2D Inc.'s license terms.
