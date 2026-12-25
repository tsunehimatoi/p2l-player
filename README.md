# p2l-player

Lightweight, fast-startup cross-platform Live2D viewer for `.p2lrt` rigs and Cubism (`.moc3` / `.model3.json` / `.zip`) models powered by [`p2l-runtime`](https://github.com/tsunehimatoi/psd2live/tree/master/runtime) (`cubism-host`), styled to match the [PSD2Live](https://github.com/tsunehimatoi/psd2live) editor.

## Highlights

- **Ultra-Fast Cold Start & Lightweight Binary**: Pure Rust (`winit` + `egui` + zero-copy native GPU rendering), build-time precompiled D3D12 DXBC and Metal `.metallib` shaders, parallel GPU/model initialization, and parallel PNG decode + premultiplied BGRA8 upload.
- **Native Hardware Acceleration & Fallback**:
  - **Windows**: Direct3D 12 (primary, zero-copy) → Direct3D 11 (zero-copy fallback) → Software, with DirectComposition per-pixel transparent desktop support (`WS_EX_NOREDIRECTIONBITMAP`). Also supports `--backend=vulkan` and `--backend=software`.
  - **macOS**: Native Metal (zero-copy) with transparent `CAMetalLayer`.
  - **Linux**: Native OpenGL 3.3 Core (zero-copy) with automatic Software fallback and transparent EGL/GLX surface.
- **Preview, Parameters & Animation**:
  - Pan/zoom/fit canvas, hit-area clicks, Dark/Light/Checkerboard/Transparent Desktop backgrounds, always-on-top pin, drag-and-drop or CLI loading.
  - Grouped parameter tracks with search, key-point snapping & right-click key-point selection, live parameter overrides during animation playback, expressions, physics/blink/breath/gaze toggles, and interactive timeline scrubber.
  - Auto-detected 4-language UI (`简体中文`, `English`, `日本語`, `한국어`).

## Build & Run

Requires Rust 1.87+.

```bash
cargo build --release
cargo run --release -- [MODEL_PATH] [--backend=<auto|d3d12|d3d11|metal|opengl|vulkan|software>] [--transparent] [--topmost]
```

Supported model inputs: `.p2lrt`, `.model3.json`, `.moc3`, `.zip`, `QDPREVIEW`, or model directories.

> **Note on Cubism models (`.moc3` / `.model3.json`)**: This repository does not bundle or redistribute Live2D Cubism SDK binaries. To load Cubism models, provide your own official `Live2DCubismCore` shared library (`.dll` / `.dylib` / `.so`) via standard search paths or select it from the in-app **Options** tab.

### Local `p2l-runtime` Development

If you have a sibling checkout of `psd2live` at `../psd2live`, you can override the git dependency locally by creating `.cargo/config.toml` (gitignored):

```toml
[patch."https://github.com/tsunehimatoi/psd2live.git"]
p2l-runtime = { path = "../psd2live/runtime" }
```

## Shortcuts

- `O`: Open model
- `Space`: Play / Pause motion
- `Tab`: Toggle parameter & animation drawer
- `D`: Toggle transparent desktop mode
- `T`: Toggle always-on-top
- `R`: Reset camera view
- `Esc`: Exit transparent desktop / close drawer

## License

MIT — see [LICENSE](LICENSE).
