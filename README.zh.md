<!-- lang: en zh ja ko -->
<p align="right"><sub><a href="README.md">English</a> · <strong>中文</strong> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a></sub></p>

# <img src="assets/icons/p2l-player.svg" alt="" width="34" align="absmiddle">&nbsp; p2l-player

**轻量、极速的跨平台 Live2D（`.p2lrt` & Cubism）模型预览器与实时批量目录墙** —— 基于纯 Rust 运行时 [`p2l-runtime`](https://github.com/tsunehimatoi/p2l-runtime) 构建，是 [PSD2Live](https://github.com/tsunehimatoi/psd2live) 生态的独立轻量预览器。原生 GPU 硬件渲染、无边框透明桌面、多窗口预览与独立检查器，无需 JVM。

[![Release](https://img.shields.io/github/v/release/tsunehimatoi/p2l-player?style=flat-square&label=%E7%89%88%E6%9C%AC&labelColor=1f2937&color=2563eb)](https://github.com/tsunehimatoi/p2l-player/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/tsunehimatoi/p2l-player/total?style=flat-square&label=%E4%B8%8B%E8%BD%BD&labelColor=1f2937&color=059669)](https://github.com/tsunehimatoi/p2l-player/releases)
[![Stars](https://img.shields.io/github/stars/tsunehimatoi/p2l-player?style=flat-square&label=Stars&labelColor=1f2937&color=d97706)](https://github.com/tsunehimatoi/p2l-player/stargazers)
[![License](https://img.shields.io/badge/MIT-475569?style=flat-square&label=%E8%AE%B8%E5%8F%AF&labelColor=1f2937)](LICENSE)<br>
[![PSD2Live](https://img.shields.io/github/v/release/tsunehimatoi/psd2live?style=flat-square&logo=github&logoColor=white&label=PSD2Live%20%C2%B7%20%E7%BC%96%E8%BE%91%E5%99%A8&labelColor=1f2937&color=2563eb)](https://github.com/tsunehimatoi/psd2live)
[![p2l-runtime](https://img.shields.io/github/v/release/tsunehimatoi/p2l-runtime?style=flat-square&logo=rust&logoColor=white&label=p2l-runtime%20%C2%B7%20%E8%BF%90%E8%A1%8C%E6%97%B6%20%28MIT%29&labelColor=1f2937&color=ea580c)](https://github.com/tsunehimatoi/p2l-runtime)

[**下载**](https://github.com/tsunehimatoi/p2l-player/releases/latest) &nbsp;·&nbsp; [核心功能](#核心功能) &nbsp;·&nbsp; [性能参考](#性能参考) &nbsp;·&nbsp; [安装与关联](#安装与文件关联) &nbsp;·&nbsp; [平台与后端](#平台与渲染后端) &nbsp;·&nbsp; [命令行与快捷键](#命令行与快捷键) &nbsp;·&nbsp; [从源码构建](#从源码构建)

<img src="assets/screenshots/showcase.jpg" alt="p2l-player 界面预览" width="100%">

<sub>20 列实时模型墙（5,704 个模型 @ 494 FPS，第三方模型已打码）、独立单模型预览（996 FPS）、无边框透明桌面模式与独立原生 GPU 检查器窗口。</sub>

---

## 核心功能

- **支持格式**：`.p2lrt`、`.model3.json`、`.moc3`、`.zip`、`QDPREVIEW` 或任意目录。底层由 [`p2l-runtime`](https://github.com/tsunehimatoi/p2l-runtime)（[PSD2Live](https://github.com/tsunehimatoi/psd2live) 生态组件）驱动。
- **实时批量目录墙（`--grid`）**：零后台常驻进程递归扫描整个目录，**所有可见模型均由 GPU 实时渲染并播放动画（非静态缩略图）**。支持 4–20 列切换（`Ctrl + 滚轮`）与模型位置锚定、多维筛选与排序（支持 `-词` 排除）、DPI 自适应纹理 LOD（`512`/`1024`/`2048`）、无损持久化 `P2LT` 纹理磁盘缓存与半透明悬浮信息卡片。
- **多窗口预览与独立检查器**：点击模型默认在新独立窗口中打开；独立原生 GPU 检查器窗口（`详情 <模型名>`）提供文件/目录/纹理/显存信息、带关键点吸附与实时覆盖的参数滑块、动作/表情播放、显卡与渲染后端实时热切换，以及帧率/垂直同步选项（`VSync`、`60`、`120`、`240 FPS`、`无限制`）。
- **桌面与系统集成**：无边框透明桌面模式、窗口置顶、网格/单模型完整右键菜单（打开所在文件夹、复制路径/名称、目录筛选、重载）、各平台安装程序与文件关联/文件夹右键菜单、强化本地路径与压缩包安全防护，内置 `简体中文` / `English` / `日本語` / `한국어` 自动切换。

---

## 性能参考

| 指标 | 实测数据 |
| --- | --- |
| 单模型预览 | **996+ FPS**（D3D12 零拷贝） |
| 实时目录墙（6 列 / 20 列，240+ 模型） | **1,400+ FPS / 494+ FPS** |
| 目录递归扫描（5,704 个模型，零守护进程） | **~202 ms**（`Win32 Fast`） |
| 120 模型批量加载（512 / 1024 LOD） | **80 ms（1,496/s）/ 113 ms（1,065/s）** 缓存 · **1.5 s（79/s）** 冷加载 |
| 磁盘顺序读取 / 可执行文件体积 | **9.18 GB/s** · **~5.1 MB** |

### 对比 Live2D Cubism 5.3 Viewer（倍率，越高代表越快 / 越省）

运行体积：**缩小 58×**（`4.87 MB` 单文件 vs. `283.7 MB` 内置运行时）。

| 场景 | 启动耗时 | 模型加载 | 峰值内存 | 稳态 CPU（240 vs. 60 FPS） | 退出耗时 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 空启动 | **61.1×** | — | **1.42×** | **1.0×**（空载 `0.00%`） | **1.63×** |
| 8K 单页（31 MB） | **18.3×** | **6.51×** | **2.68×** | **2.26×** | **2.41×** |
| 6×8K 多页（94 MB） | **21.0×** | **9.55×** | **1.99×** | **4.15×** | **4.17×** |
| 16K 单页（58 MB） | **233.8×** | **4.12×** | **1.55×** | **5.17×** | **2.42×** |

<details>
<summary>详细测试环境与各阶段数据</summary>

- **测试平台**：Intel Core Ultra 9 275HX（24 核）、Samsung PM9A1 PCIe 4.0 NVMe SSD、Windows 11、Direct3D 12、`--release` 构建（约 5.11 MB），实测 **5,704 个真实 `.model3.json` 模型库**（含 8K/16K 贴图及 880 KB / 622 动作清单）。
- **Rig 加载（`fast_rig`）**：平均 **6.60 ms**（P50 `4.29 ms`）。
- **纹理贴图解码（60 模型 / 109 页，含 3× 8K）**：冷加载 **73.19 ms**（流式 SIMD `fdeflate` + L1 下采样）/ 热缓存 **0.60 ms**（`P2LT` 约 442 KB/页）。
- **120 模型跳转吞吐（24 线程）**：512 LOD 下 `2.22 GB/s` BGRA 解码（80.2 ms 热缓存）· 1024 LOD 下 `6.28 GB/s`（112.7 ms 热缓存）。
- **Top-20 超大 880 KB 清单（各含 622 动作 + 2,034 音频，512 LOD 冷加载）**：串行 **46.2 ms/模型**（22 线程总耗时 `< 80 ms`）。
- **D3D12 GPU 上传与绘制（35 模型 @ 512 LOD）**：上传 **0.78 ms/模型**（含 Mipmap `1.47 GB/s`；无 Mipmap `0.49 ms` / `2.35 GB/s`），绘制 **0.59 ms/模型**。
- **对比说明（专用显存）**：因 D3D12 开启完整 Mipmap 链，加载模型时专用显存占用倍率约为 `0.65×–0.96×`（略高于 Cubism 5.3 Viewer），但系统总内存仍低 `1.55×–2.68×`。

本地复现命令：

```bash
P2L_BENCH_DIR=/path/to/models cargo test --release bench_real_collection -- --ignored --nocapture
```

</details>

---

## 安装与文件关联

前往 [GitHub Releases](https://github.com/tsunehimatoi/p2l-player/releases) 下载对应平台安装包：

- **Windows**：
  - **安装程序**：运行 `p2l-player-v*-windows-<arch>-setup.exe`（自动关联 `.p2lrt`、`.moc3`、`.qdpreview`，注册 `.model3.json` 的「打开方式」，并添加资源管理器文件夹右键「使用 p2l-player 浏览模型目录」）。
  - **便携版**：解压 `p2l-player-v*-windows-<arch>.zip` 直接运行 `p2l-player.exe`。
- **macOS**：打开 `p2l-player-v*-macos-universal.dmg`，将 `p2l-player.app` 拖入 `/Applications`（自动注册 `.p2lrt`、`.moc3`、`.qdpreview`、`.model3.json` 及文件夹的 Finder 关联）。
- **Linux**：解压 `p2l-player-v*-linux-<arch>.tar.gz` 后执行 `./install-desktop.sh`（无需 root，注册桌面入口、MIME 关联及 `~/.local/bin/p2l-player`；卸载运行 `./install-desktop.sh --uninstall`）。

---

## 平台与渲染后端

| 平台 | 默认后端与回退链路 | `--backend` 参数 | 透明桌面实现 |
| --- | --- | --- | --- |
| **Windows** | Direct3D 12 → Direct3D 11 → Software | `auto`, `d3d12`, `d3d11`, `vulkan`, `software` | DirectComposition（`WS_EX_NOREDIRECTIONBITMAP`） |
| **macOS** | Metal → Software | `auto`, `metal`, `software` | 透明 `CAMetalLayer` |
| **Linux** | OpenGL 3.3 Core → Software | `auto`, `opengl`, `vulkan`, `software` | 透明 EGL / GLX |

## 命令行与快捷键

```bash
p2l-player [模型或目录路径] [--grid] [--backend=<auto|d3d12|d3d11|metal|opengl|vulkan|software>] [--gpu=<auto|0xLUID|INDEX>] [--transparent] [--topmost]
```

- `--grid` 直接以实时模型墙模式打开目录。
- `--gpu=<auto|0xLUID|INDEX>` 指定渲染显卡（`auto` 优先显存最高独立显卡）。
- `--backend=...` 指定渲染后端（默认 `auto`）。
- `--transparent` / `--topmost` 启动时启用透明桌面或窗口置顶。
- `P2L_TEX_CACHE_DIR=off` 禁用持久化 `P2LT` 纹理缓存（或指定自定义缓存目录）。

| 按键 | 功能 | 按键 | 功能 |
| --- | --- | --- | --- |
| `O` | 打开模型 | `Space` | 播放 / 暂停 |
| `B` | 批量浏览目录（模型墙） | `Tab` | 开关独立检查器窗口 |
| `G` | 切换网格 / 单模型视图 | `D` | 透明桌面模式 |
| `F` | 显示 / 隐藏 FPS | `T` | 窗口置顶 |
| `Ctrl + 滚轮` | 网格列数（4–20） | `R` / `Esc` | 重置视图 / 退出叠层 |

## 从源码构建

需要 Rust 1.87+：

```bash
cargo build --release
```

## 许可与第三方说明

本项目以 [MIT License](LICENSE) 开源发布。

本项目为独立开源预览工具，与 Live2D Inc. 无任何隶属、赞助或授权关系，且不捆绑任何 Live2D Cubism SDK 二进制文件或头文件。如需加载 `.moc3` / `.model3.json` 模型，请通过官方渠道获取 `Live2DCubismCore` 动态库（`.dll` / `.dylib` / `.so`），经标准搜索路径或应用内 **选项** 页加载，并遵守 Live2D Inc. 的适用许可条款。
