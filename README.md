# p2l-player

Lightweight, fast-startup cross-platform player for `.p2lrt` rigs and Cubism (`.moc3` / `.model3.json` / `.zip`) models via `p2l-runtime` (`cubism-host`), styled to match the PSD2Live editor.

## Features

- **Preview**: Pan/zoom/fit canvas, Dark/Light/Grid/Transparent backgrounds, drag-and-drop or CLI loading, async parallel texture decoding.
- **Parameters & Expressions**: Grouped parameter sliders with search, double-click reset, one-click reset all, expressions switcher, physics/blink/breath/gaze toggles, live settled-state idle sleep.
- **Animation**: Motion clip switcher, play/pause, speed control, interactive timeline scrubber.
- **Transparent Desktop & Always-on-Top**:
  - Frameless per-pixel alpha transparent window (`WS_EX_NOREDIRECTIONBITMAP` + DirectComposition + D3D12/D3D11 on Windows, transparent `CAMetalLayer` + Metal on macOS, transparent GL visual + zero-copy OpenGL 3.3 Core on Linux).
  - Automatic GPU fallback chain (Windows: D3D12 → D3D11 → Software; Linux: OpenGL 3.3 Core → Software) plus explicit `--backend` selection (`auto`, `d3d12`, `d3d11`, `metal`, `opengl`, `vulkan`, `software`).
  - Left-drag moves the frameless window, Right/Middle-drag pans the model, Scroll zooms.
- **Editor-Aligned UI & Multi-Language**:
  - Exact PSD2Live `ToolColors.Dark` / `ToolColors.Light`, `Corners`, and `FloatingBar` chrome.
  - Auto-detects OS locale (`简体中文`, `English`, `日本語`, `한국어`) with manual override in Options.

## Usage

```bash
cargo run --release -- [path/to/model.p2lrt | model3.json | .moc3 | .zip] [--backend=<auto|d3d12|d3d11|metal|opengl|vulkan|software>] [--transparent] [--topmost]
```

### Shortcuts

- `O`: Open model
- `Space`: Play / Pause motion
- `Tab`: Toggle parameter & animation panel
- `D`: Toggle transparent desktop mode
- `T`: Toggle always-on-top
- `R`: Reset camera view
- `Esc`: Exit transparent desktop / close panel
