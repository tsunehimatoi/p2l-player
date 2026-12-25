# p2l-player

Lightweight, fast-startup cross-platform player for `.p2lrt` rigs and Cubism (`.moc3` / `.model3.json` / `.zip`) models via `p2l-runtime` (`cubism-host`), styled to match the PSD2Live editor.

## Features

- **Preview**: Pan/zoom/fit canvas, Dark/Light/Grid/Transparent backgrounds, drag-and-drop or CLI loading, async parallel texture decoding.
- **Parameters & Expressions**: Grouped parameter sliders with search, double-click reset, one-click reset all, expressions switcher, physics/blink/breath/gaze toggles, live settled-state idle sleep.
- **Animation**: Motion clip switcher, play/pause, speed control, interactive timeline scrubber.
- **Transparent Desktop & Always-on-Top**:
  - Frameless per-pixel alpha transparent window (`WS_EX_NOREDIRECTIONBITMAP` + DirectComposition + D3D12 on Windows, transparent `CAMetalLayer` + Metal on macOS, transparent GL visual on Linux).
  - Left-drag moves the frameless window, Right/Middle-drag pans the model, Scroll zooms, `H` hides/restores floating UI.
- **Editor-Aligned UI & Multi-Language**:
  - Exact PSD2Live `ToolColors.Dark` / `ToolColors.Light`, `Corners`, and `FloatingBar` chrome.
  - Auto-detects OS locale (`简体中文`, `English`, `日本語`, `한국어`) with manual override in Options.

## Usage

```bash
cargo run --release -- [path/to/model.p2lrt | model3.json | .zip] [--transparent] [--topmost]
```

### Shortcuts

- `O`: Open model
- `Space`: Play / Pause motion
- `Tab`: Toggle parameter & animation panel
- `D`: Toggle transparent desktop mode
- `T`: Toggle always-on-top
- `H`: Hide / Show floating UI
- `R`: Reset camera view
- `Esc`: Exit transparent desktop / close panel
