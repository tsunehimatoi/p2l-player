<div align="center">

<sub>[English](README.md) · [中文](README.zh.md) · [한국어](README.ko.md) · **日本語**</sub>

<img src="assets/icons/p2l-player.png" alt="p2l-player アイコン" width="96">

# p2l-player

**軽量・高速起動のクロスプラットフォーム Live2D モデルビューアー**<br>
`.p2lrt` リグおよび Cubism（`.moc3` / `.model3.json` / `.zip`）モデルのプレビュー・パラメータ調整・アニメーション再生に特化<br>
[`p2l-runtime`](https://github.com/tsunehimatoi/p2l-runtime)（`cubism-host`）を搭載し、[PSD2Live](https://github.com/tsunehimatoi/psd2live) デスクトップエディターと統一された UI を採用

[![License: MIT](https://img.shields.io/badge/License-MIT-2563eb?style=flat-square&labelColor=1f2937)](LICENSE)
[![Ecosystem: PSD2Live](https://img.shields.io/badge/Ecosystem-PSD2Live-4ec9b0?style=flat-square&labelColor=1f2937)](https://github.com/tsunehimatoi/psd2live)

</div>

---

## PSD2Live エコシステム全体像

`p2l-player` はオープンソース 2D リギング＆アニメーションスイート **PSD2Live（`P2L`）** における軽量・単体モデルビューアーです。

| コンポーネント | 役割と主な機能 | 入口 / リポジトリ | ライセンス |
| --- | --- | --- | --- |
| **`p2l-desktop`** | 本格的なデスクトップ 2D リギング＆アニメーションエディター（必要なパネルだけ表示する **`p2l companion`** モード内蔵） | [`tsunehimatoi/psd2live`](https://github.com/tsunehimatoi/psd2live) | GPL-3.0 |
| **`p2l-cli`** | ヘッドレス CLI エンジン：複数インスタンス管理（`server`）、コマンド実行（`call`）、オフライン検索（`help`）、一括書き出し | [`tsunehimatoi/psd2live`](https://github.com/tsunehimatoi/psd2live) | GPL-3.0 |
| **`p2l-mcp`** | AI Agent 向けローカル MCP 接続層（Streamable HTTP / ネイティブ Stdio）。エディターと分岐履歴を共有 | [`README4AGENT`](https://github.com/tsunehimatoi/psd2live/blob/master/README4AGENT.md) | GPL-3.0 |
| **`p2l-runtime`** | 純 Rust 組み込みランタイム＆統一 C ABI 1.8。`.p2lrt` と任意 `.moc3` Host に対応し、マルチ GPU・ソフトウェア描画を内蔵 | [`tsunehimatoi/p2l-runtime`](https://github.com/tsunehimatoi/p2l-runtime) | MIT |
| **`p2l-player`** *（本リポジトリ）* | プレビュー・パラメータ調整・アニメーション再生に特化した単体軽量クロスプラットフォームビューアー | [`tsunehimatoi/p2l-player`](https://github.com/tsunehimatoi/p2l-player) | MIT |
| **拡張とサンプル** | 独立 `plugin-sdk`、`ComfyUI-PSD2Live-Bridge`、コミュニティ作例・ワークフロー集 | [`tsunehimatoi/psd2live-examples`](https://github.com/tsunehimatoi/psd2live-examples) | MIT / GPL-3.0 |

```mermaid
flowchart LR
    A["p2l-desktop / p2l-cli / p2l-mcp<br/>（制作・書き出し）"] -->|".p2lrt / .moc3"| B["p2l-runtime<br/>（MIT · Rust · C ABI 1.8 · マルチ GPU）"]
    C["外部 Cubism モデル<br/>（.moc3 / .model3.json / .zip）"] -.->|"任意 cubism-host"| B
    B --> D["p2l-player<br/>（単体軽量ビューアー）"]
    B --> E["Web · Godot 4 · Unity · C/C++ · モバイル"]
```

---

## 主な特徴

- **高速コールドスタート＆コンパクト**：純 Rust（`winit` + `egui` + ゼロコピーネイティブ GPU 描画）、ビルド時事前コンパイル済み D3D12 DXBC / Metal `.metallib` シェーダー、GPU・モデル並列初期化、並列 PNG デコード＆乗算済みアップロード。
- **マルチバックエンド GPU 加速と自動フォールバック**：`p2l-runtime` 内蔵 GPU バックエンドを直接駆動し、優先 API が利用できない場合は自動的にフォールバック。
- **プレビュー・パラメータ・アニメーション**：
  - パン／ズーム／フィット表示、ピクセル単位のヒットエリア判定、ドラッグ＆ドロップや CLI からの即時読み込み。
  - 背景切替ドロップダウン（ダーク／ライト／チェッカーボード／透過デスクトップ）と最前面ピン留め。
  - 検索対応グループ別パラメータスライダー、キー点スナップ、右クリックキー点選択、アニメーション再生中のリアルタイムパラメータ上書き。
  - 表情切替、タイムラインシークバー、物理／まばたき／呼吸／視線追従トグル。
- **エディター統一 UI と 4 言語自動判定**：`p2l-desktop` と共通の DCC デザイン言語を採用し、`日本語`・`English`・`简体中文`・`한국어` を自動判別。

## プラットフォームと描画バックエンド

| プラットフォーム | 既定バックエンドとフォールバック | `--backend` 指定オプション | 透過デスクトップ |
| --- | --- | --- | --- |
| **Windows** | Direct3D 12（ゼロコピー）→ Direct3D 11（ゼロコピー）→ Software | `auto`, `d3d12`, `d3d11`, `vulkan`, `software` | DirectComposition ピクセル単位透過（`WS_EX_NOREDIRECTIONBITMAP`） |
| **macOS** | Metal（ゼロコピー） | `auto`, `metal`, `vulkan`, `software` | 透過 `CAMetalLayer` |
| **Linux** | OpenGL 3.3 Core（ゼロコピー）→ Software | `auto`, `opengl`, `vulkan`, `software` | 透過 EGL / GLX サーフェス |

## ビルドと実行

Rust 1.87 以降が必要です。

```bash
cargo build --release
cargo run --release -- [MODEL_PATH] [--backend=<auto|d3d12|d3d11|metal|opengl|vulkan|software>] [--transparent] [--topmost]
```

**対応入力**：`.p2lrt`、`.model3.json`、`.moc3`、`.zip`、`QDPREVIEW`、またはモデルフォルダ。

**CLI オプション**：
- `--backend=<auto|d3d12|d3d11|metal|opengl|vulkan|software>`：描画バックエンドを選択（既定：`auto`）
- `--transparent`：フレームレス透過デスクトップモードで起動
- `--topmost`：ウィンドウを常に最前面に表示
- `-h`、`--help`：ヘルプを表示

### ローカル `p2l-runtime` での開発

隣接ディレクトリ `../psd2live` がある場合は、Git 管理外の `.cargo/config.toml` を作成してローカルクレートを参照できます。

```toml
[patch."https://github.com/tsunehimatoi/psd2live.git"]
p2l-runtime = { path = "../psd2live/runtime" }
```

## ショートカットキー

| キー | 操作 |
| --- | --- |
| `O` | モデルを開く |
| `Space` | モーション再生 / 一時停止 |
| `Tab` | パラメータ＆アニメーションドロワー開閉 |
| `D` | 透過デスクトップ切替 |
| `T` | 最前面固定切替 |
| `R` | カメラリセット |
| `Esc` | 透過デスクトップ解除 / ドロワーを閉じる |

## ライセンスとサードパーティ注記

[MIT License](LICENSE) のもとで公開されています。

本プロジェクトは独立したオープンソースビューアーであり、Live2D Inc. とは一切の提携・後援・公認関係にありません。本リポジトリおよびビルド成果物には Live2D Cubism SDK のバイナリ・ヘッダー・プロプライエタリコンポーネントは含まれません。`.moc3` / `.model3.json` モデルを読み込む場合は、公式チャネルから入手した `Live2DCubismCore` 共有ライブラリ（`.dll` / `.dylib` / `.so`）を標準探索パスまたはアプリ内 **オプション** タブから指定し、Live2D Inc. の該当ライセンス条件を遵守してください。
