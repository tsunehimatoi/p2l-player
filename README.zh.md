<div align="center">

<sub>[English](README.md) · **中文** · [한국어](README.ko.md) · [日本語](README.ja.md)</sub>

<img src="assets/icons/p2l-player.png" alt="p2l-player 图标" width="96">

# p2l-player

**轻量、极速冷启动的跨平台 Live2D 模型预览器**<br>
支持 `.p2lrt` 与 Cubism（`.moc3` / `.model3.json` / `.zip`）模型预览、参数调节与动画播放<br>
基于 [`p2l-runtime`](https://github.com/tsunehimatoi/p2l-runtime)（`cubism-host`）构建，界面风格与 [PSD2Live](https://github.com/tsunehimatoi/psd2live) 主编辑器保持一致

[![License: MIT](https://img.shields.io/badge/License-MIT-2563eb?style=flat-square&labelColor=1f2937)](LICENSE)
[![Ecosystem: PSD2Live](https://img.shields.io/badge/Ecosystem-PSD2Live-4ec9b0?style=flat-square&labelColor=1f2937)](https://github.com/tsunehimatoi/psd2live)

</div>

---

## PSD2Live 体系总览

`p2l-player` 是开源 2D 绑定与动画套件 **PSD2Live（`P2L`）** 体系中的独立轻量模型预览器：

| 组件 | 定位与核心用途 | 入口 / 仓库 | 许可 |
| --- | --- | --- | --- |
| **`p2l-desktop`** | 完整桌面 2D 绑定与动画编辑器；内置 **`p2l companion`** 托盘伴侣模式，按需弹出单个 Dock 面板 | [`tsunehimatoi/psd2live`](https://github.com/tsunehimatoi/psd2live) | GPL-3.0 |
| **`p2l-cli`** | 纯无头命令行引擎：多实例守护进程（`server`）、参数化调用（`call`）、离线手册（`help`）与批量导出 | [`tsunehimatoi/psd2live`](https://github.com/tsunehimatoi/psd2live) | GPL-3.0 |
| **`p2l-mcp`** | 面向 AI Agent 的本地 MCP 接入层（Streamable HTTP 与原生 Stdio），与桌面端共享分支历史 | [`README4AGENT`](https://github.com/tsunehimatoi/psd2live/blob/master/README4AGENT.md) | GPL-3.0 |
| **`p2l-runtime`** | 纯 Rust 轻量嵌入运行时与统一 C ABI 1.8：驱动 `.p2lrt` 与可选 `.moc3` Host 适配层，内置多后端原生 GPU 与软件渲染 | [`tsunehimatoi/p2l-runtime`](https://github.com/tsunehimatoi/p2l-runtime) | MIT |
| **`p2l-player`** *（本仓库）* | 独立轻量的跨平台 Live2D 模型预览器，专注快速预览、参数调节与动画播放 | [`tsunehimatoi/p2l-player`](https://github.com/tsunehimatoi/p2l-player) | MIT |
| **扩展与社区示例** | 独立插件 SDK（`plugin-sdk`）、ComfyUI 桥接（`ComfyUI-PSD2Live-Bridge`）与示例工作流 | [`tsunehimatoi/psd2live-examples`](https://github.com/tsunehimatoi/psd2live-examples) | MIT / GPL-3.0 |

```mermaid
flowchart LR
    A["p2l-desktop / p2l-cli / p2l-mcp<br/>（创作与导出）"] -->|".p2lrt / .moc3"| B["p2l-runtime<br/>（MIT · Rust · C ABI 1.8 · 多后端 GPU）"]
    C["外部 Cubism 模型<br/>（.moc3 / .model3.json / .zip）"] -.->|"可选 cubism-host"| B
    B --> D["p2l-player<br/>（独立轻量预览器）"]
    B --> E["Web · Godot 4 · Unity · C/C++ · 移动端"]
```

---

## 核心特性

- **极速冷启动与轻量体积**：纯 Rust 实现（`winit` + `egui` + 零拷贝原生 GPU 渲染），构建期预编译 D3D12 DXBC 与 Metal `.metallib` 着色器，并行初始化 GPU 与模型加载，并支持多线程 PNG 解码与预乘上传。
- **多后端硬件加速与自动回退**：直接复用 `p2l-runtime` 内置 GPU 渲染器，无需额外图形引擎依赖，主后端不可用时自动平滑回退。
- **预览、参数与动画**：
  - 支持平移 / 缩放 / 复位视图、像素级点击区域交互、拖拽文件或命令行直接加载。
  - 背景下拉切换（深色 / 浅色 / 透明棋盘格 / 无边框透明桌面）与窗口置顶图钉开关。
  - 分组参数滑块支持搜索、关键点吸附、右键菜单选点，以及在动画播放过程中实时覆盖调整参数。
  - 表情切换、可拖拽动画时间轴，以及物理 / 眨眼 / 呼吸 / 视线追踪开关。
- **主编辑器统一质感与四语自适应**：沿用 `p2l-desktop` 的紧凑 DCC 配色、图标与排版，启动时自动识别 `简体中文`、`English`、`日本語`、`한국어`。

## 平台与渲染后端支持

| 平台 | 默认渲染后端与回退链路 | 可选 `--backend` 参数 | 透明桌面实现 |
| --- | --- | --- | --- |
| **Windows** | Direct3D 12（零拷贝）→ Direct3D 11（零拷贝）→ Software | `auto`, `d3d12`, `d3d11`, `vulkan`, `software` | DirectComposition 逐像素透明（`WS_EX_NOREDIRECTIONBITMAP`） |
| **macOS** | Metal（零拷贝） | `auto`, `metal`, `vulkan`, `software` | 透明 `CAMetalLayer` |
| **Linux** | OpenGL 3.3 Core（零拷贝）→ Software | `auto`, `opengl`, `vulkan`, `software` | 透明 EGL / GLX 表面 |

## 构建与运行

需要 Rust 1.87+。

```bash
cargo build --release
cargo run --release -- [MODEL_PATH] [--backend=<auto|d3d12|d3d11|metal|opengl|vulkan|software>] [--transparent] [--topmost]
```

**支持的模型输入**：`.p2lrt`、`.model3.json`、`.moc3`、`.zip`、`QDPREVIEW` 或模型目录。

**命令行参数**：
- `--backend=<auto|d3d12|d3d11|metal|opengl|vulkan|software>`：指定渲染后端（默认 `auto`）
- `--transparent`：以无边框透明桌面模式启动
- `--topmost`：启动时置顶窗口
- `-h`、`--help`：查看命令行帮助

### 联动本地 `p2l-runtime` 开发

若同级目录存在 `../psd2live` 源码仓库，可在本地创建 `.cargo/config.toml`（已被 `.gitignore` 忽略）覆盖依赖路径：

```toml
[patch."https://github.com/tsunehimatoi/psd2live.git"]
p2l-runtime = { path = "../psd2live/runtime" }
```

## 快捷键

| 按键 | 功能 |
| --- | --- |
| `O` | 打开模型 |
| `Space` | 播放 / 暂停动画 |
| `Tab` | 展开 / 收起参数与动画面板 |
| `D` | 切换透明桌面模式 |
| `T` | 切换窗口置顶 |
| `R` | 重置视图 |
| `Esc` | 退出透明桌面 / 关闭面板 |

## 许可与第三方说明

本项目以 [MIT License](LICENSE) 开源发布。

本项目为独立开源预览工具，与 Live2D Inc. 无任何隶属、赞助或授权关系。本仓库及构建产物不包含、亦不分发任何 Live2D Cubism SDK 二进制文件、头文件或专有组件。如需加载 `.moc3` / `.model3.json` 模型，请自行通过官方渠道获取 `Live2DCubismCore` 动态库（`.dll` / `.dylib` / `.so`），通过标准搜索路径或应用内 **选项** 标签页指定，并确保遵守 Live2D Inc. 的适用许可协议。
