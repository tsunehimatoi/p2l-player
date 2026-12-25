<div align="center">

<sub>**English** · [中文](README.zh.md) · [한국어](README.ko.md) · [日本語](README.ja.md)</sub>

<img src="assets/icons/p2l-player.png" alt="p2l-player icon" width="96">

# p2l-player

**Lightweight, Fast-Startup Cross-Platform Live2D Model Viewer**<br>
Standalone previewer for `.p2lrt` rigs and Cubism (`.moc3` / `.model3.json` / `.zip`) models<br>
Powered by [`p2l-runtime`](https://github.com/tsunehimatoi/p2l-runtime) (`cubism-host`), styled to match the [PSD2Live](https://github.com/tsunehimatoi/psd2live) desktop editor

[![License: MIT](https://img.shields.io/badge/License-MIT-2563eb?style=flat-square&labelColor=1f2937)](LICENSE)
[![Ecosystem: PSD2Live](https://img.shields.io/badge/Ecosystem-PSD2Live-4ec9b0?style=flat-square&labelColor=1f2937)](https://github.com/tsunehimatoi/psd2live)

</div>

---

## PSD2Live Ecosystem

`p2l-player` is the dedicated lightweight desktop model viewer in the **PSD2Live (`P2L`)** open-source 2D rigging & animation suite:

| Component | Role & Core Capabilities | Entrypoint / Repository | License |
| --- | --- | --- | --- |
| **`p2l-desktop`** | Full desktop 2D rigging & animation editor; includes **`p2l companion`** tray mode for on-demand Dock panels | [`tsunehimatoi/psd2live`](https://github.com/tsunehimatoi/psd2live) | GPL-3.0 |
| **`p2l-cli`** | Headless CLI engine: multi-instance daemons (`server`), RPC (`call`), offline manual (`help`), and batch export | [`tsunehimatoi/psd2live`](https://github.com/tsunehimatoi/psd2live) | GPL-3.0 |
| **`p2l-mcp`** | Local MCP interface (Streamable HTTP & native Stdio) for AI Agents sharing the editor's branching history | [`README4AGENT`](https://github.com/tsunehimatoi/psd2live/blob/master/README4AGENT.md) | GPL-3.0 |
| **`p2l-runtime`** | Pure-Rust embeddable runtime & unified C ABI 1.8 for `.p2lrt` and optional `.moc3` host loading, with multi-backend GPU & software renderers | [`tsunehimatoi/p2l-runtime`](https://github.com/tsunehimatoi/p2l-runtime) | MIT |
| **`p2l-player`** *(this repo)* | Standalone lightweight cross-platform Live2D viewer focused on fast model preview, parameters, and animation playback | [`tsunehimatoi/p2l-player`](https://github.com/tsunehimatoi/p2l-player) | MIT |
| **Extensions & Examples** | Standalone `plugin-sdk`, `ComfyUI-PSD2Live-Bridge`, and community examples & workflows | [`tsunehimatoi/psd2live-examples`](https://github.com/tsunehimatoi/psd2live-examples) | MIT / GPL-3.0 |

```mermaid
flowchart LR
    A["p2l-desktop / p2l-cli / p2l-mcp<br/>(Authoring & Export)"] -->|".p2lrt / .moc3"| B["p2l-runtime<br/>(MIT · Rust · C ABI 1.8 · Multi-GPU)"]
    C["External Cubism Models<br/>(.moc3 / .model3.json / .zip)"] -.->|"Optional cubism-host"| B
    B --> D["p2l-player<br/>(Standalone Lightweight Viewer)"]
    B --> E["Web · Godot 4 · Unity · C/C++ · Mobile"]
```

---

## Highlights

- **Fast Cold Start & Compact Footprint**: Pure Rust (`winit` + `egui` + zero-copy native GPU rendering), build-time precompiled D3D12 DXBC and Metal `.metallib` shaders, parallel GPU/model initialization, and parallel PNG decoding with premultiplied upload.
- **Native Hardware Acceleration & Automatic Fallback**: Uses `p2l-runtime`'s built-in GPU backends directly without external graphics frameworks, with automatic fallback when a primary GPU API is unavailable.
- **Preview, Parameters & Animation**:
  - Pan, zoom, fit canvas, pixel-accurate hit-area clicks, drag-and-drop or CLI loading.
  - Background selector (Dark / Light / Checkerboard / Frameless Transparent Desktop) and always-on-top pin toggle.
  - Grouped parameter tracks with search, key-point snapping, right-click key-point selection, and live parameter overrides during animation playback.
  - Expressions, motion clips with interactive timeline scrubber, and physics / blink / breath / gaze toggles.
- **Editor-Aligned UI & 4 Languages**: Shares the compact DCC palette, iconography, and typography of `p2l-desktop`, with automatic locale detection for `English`, `简体中文`, `日本語`, and `한국어`.

## Platform & GPU Backend Support

| Platform | Default Backend & Fallback | Explicit `--backend` Options | Transparent Desktop |
| --- | --- | --- | --- |
| **Windows** | Direct3D 12 (zero-copy) → Direct3D 11 (zero-copy) → Software | `auto`, `d3d12`, `d3d11`, `vulkan`, `software` | Per-pixel DirectComposition (`WS_EX_NOREDIRECTIONBITMAP`) |
| **macOS** | Metal (zero-copy) | `auto`, `metal`, `vulkan`, `software` | Transparent `CAMetalLayer` |
| **Linux** | OpenGL 3.3 Core (zero-copy) → Software | `auto`, `opengl`, `vulkan`, `software` | Transparent EGL / GLX surface |

## Build & Run

Requires Rust 1.87+.

```bash
cargo build --release
cargo run --release -- [MODEL_PATH] [--backend=<auto|d3d12|d3d11|metal|opengl|vulkan|software>] [--transparent] [--topmost]
```

**Supported model inputs**: `.p2lrt`, `.model3.json`, `.moc3`, `.zip`, `QDPREVIEW`, or a model directory.

**CLI options**:
- `--backend=<auto|d3d12|d3d11|metal|opengl|vulkan|software>`: Select rendering backend (default: `auto`)
- `--transparent`: Start in frameless transparent desktop mode
- `--topmost`: Keep window always on top
- `-h`, `--help`: Show CLI help

### Local `p2l-runtime` Development

When developing alongside a sibling checkout of `psd2live` at `../psd2live`, create a gitignored `.cargo/config.toml` to point at the local runtime crate:

```toml
[patch."https://github.com/tsunehimatoi/psd2live.git"]
p2l-runtime = { path = "../psd2live/runtime" }
```

## Keyboard Shortcuts

| Key | Action |
| --- | --- |
| `O` | Open model |
| `Space` | Play / Pause motion |
| `Tab` | Toggle parameter & animation drawer |
| `D` | Toggle transparent desktop mode |
| `T` | Toggle always-on-top pin |
| `R` | Reset camera view |
| `Esc` | Exit transparent desktop / close drawer |

## License & Third-Party Notice

Licensed under the [MIT License](LICENSE).

This project is an independent open-source viewer with no affiliation, sponsorship, or endorsement from Live2D Inc. Neither this repository nor its builds include or distribute any Live2D Cubism SDK binaries, headers, or proprietary components. To load `.moc3` / `.model3.json` models, obtain the official `Live2DCubismCore` shared library (`.dll` / `.dylib` / `.so`) from official channels, load it via standard search paths or the in-app **Options** tab, and ensure your usage complies with Live2D Inc.'s applicable license terms.
