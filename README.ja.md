<div align="center">

<sub>[English](README.md) · [中文](README.zh.md) · [한국어](README.ko.md) · **日本語**</sub>

<img src="assets/icons/p2l-player.png" alt="p2l-player アイコン" width="96">

# p2l-player

**高速・軽量なクロスプラットフォーム Live2D（`.p2lrt` & Cubism）ビューアー＆ライブモデルウォール**

[![License: MIT](https://img.shields.io/badge/License-MIT-2563eb?style=flat-square&labelColor=1f2937)](LICENSE)

<br>

<img src="assets/screenshots/showcase.jpg" alt="p2l-player ショーケース" width="100%">

<sub>20 列ライブモデルウォール（494 FPS）、独立シングルウィンドウ（996 FPS）、透過デスクトップ、独立インスペクターウィンドウ（サードパーティモデルはモザイク処理済み）。</sub>

</div>

---

## 主な機能

- **対応フォーマット**：`.p2lrt`、`.model3.json`、`.moc3`、`.zip`、`QDPREVIEW`、または任意のフォルダ。
- **リアルタイムモデルウォール（`--grid`）**：常駐デーモンなしでディレクトリを再帰スキャンし、**静止サムネイルではなく画面内の全モデルを GPU 上でリアルタイム描画・アニメーション再生**。4〜20 列（`Ctrl+ホイール`）、モデル順スクロール位置維持、多条件フィルター＆ソート（`-語句` 除外対応）、すりガラス風ホバー情報カード、適応型 LOD ＆永続 `P2LT` ディスクキャッシュに対応。
- **マルチウィンドウ＆独立インスペクター**：モデルをクリックすると独立した新規プレビューウィンドウで表示。独立 GPU 加速インスペクターウィンドウ（`詳細 <モデル名>`）からファイル／テクスチャ／VRAM 情報、パラメータスライダー、モーション／表情再生、物理／まばたき／視線追従、および GPU・描画バックエンド・フレームレート上限（`VSync` / `60` / `120` / `240 FPS` / `無制限`）のライブ切替が可能。
- **デスクトップ＆OS 統合**：フレームレス透過デスクトップ、最前面固定、グリッド／シングル双方の右クリックメニュー（フォルダで表示・パスコピー・再読み込み）、ファイル関連付け＆フォルダ右クリック統合付き OS インストーラー、強化されたローカルパス／アーカイブ検証、4 言語 UI（`日本語` / `English` / `简体中文` / `한국어`）。

> [`p2l-runtime`](https://github.com/tsunehimatoi/p2l-runtime) 搭載 · [PSD2Live](https://github.com/tsunehimatoi/psd2live) エコシステムの単体軽量ビューアー。

## パフォーマンス

| 項目 | 測定値 |
| --- | --- |
| シングルモデルプレビュー | **996+ FPS**（D3D12 ゼロコピー） |
| ライブモデルウォール（6 列 / 20 列・240+ モデル） | **1,400+ FPS / 494+ FPS** |
| ディレクトリスキャン（5,704 モデル・デーモンなし） | **~202 ms**（`Win32 Fast`） |
| 120 モデル一括読込（512 / 1024 LOD） | キャッシュ **80 ms（1,496/s）/ 113 ms（1,065/s）** · コールド **1.5 s（79/s）** |
| 並列シーケンシャル読込 / バイナリサイズ | **9.18 GB/s** · **~5.1 MB** |

### Live2D Cubism 5.3 Viewer との相対比較（倍率）

> 互換モデル 4 条件での実測倍率（`CubismViewer5 / p2l-player`、`> 1×` は `p2l-player` が高速・省資源）。ランタイム容量は **58× 小型**（`4.87 MB` 対 `283.7 MB`）。

| シナリオ | 起動表示 | モデル読込 | ピーク RAM | 定常 CPU（240 対 60 FPS） | 終了 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 空起動 | **61.1×** | — | **1.42×** | **1.0×**（`0.00%` 待機） | **1.63×** |
| 8K 単一ページ（31 MB） | **18.3×** | **6.51×** | **2.68×** | **2.26×** | **2.41×** |
| 6×8K マルチページ（94 MB） | **21.0×** | **9.55×** | **1.99×** | **4.15×** | **4.17×** |
| 16K 単一ページ（58 MB） | **233.8×** | **4.12×** | **1.55×** | **5.17×** | **2.42×** |

<details>
<summary>測定環境とステージ別内訳</summary>

- **環境**：Intel Core Ultra 9 275HX（24C）、Samsung PM9A1 PCIe 4.0 NVMe、Windows 11 D3D12、`--release`（約 5.1 MB）、実コレクション 5,704 件の `.model3.json`（8K/16K テクスチャおよび 880 KB マニフェスト含む）。
- **ステージ別**：`fast_rig` 平均 **6.6 ms**（p50 4.3 ms）· テクスチャデコード コールド **73.2 ms** / ウォーム **0.60 ms**（`P2LT` 約 442 KB/枚）· 最大級 880 KB マニフェスト **46.2 ms** 直列（22T `< 80 ms`）· D3D12 GPU アップロード **0.78 ms** / 描画 **0.59 ms**。
- **専用 VRAM 注記**：D3D12 ミップマップ生成により、読込済みモデルの専用 VRAM 比は Cubism 5.3 Viewer 比 `0.65×–0.96×` となります。

```bash
P2L_BENCH_DIR=/path/to/models cargo test --release bench_real_collection -- --ignored --nocapture
```

</details>

## インストールとファイル関連付け

最新バイナリは [GitHub Releases](https://github.com/tsunehimatoi/p2l-player/releases) から入手できます。

- **Windows**：
  - インストーラー：`p2l-player-v*-windows-<arch>-setup.exe`（`.p2lrt` / `.moc3` / `.qdpreview` の関連付け、`.model3.json` の「プログラムから開く」、フォルダ右クリック「p2l-player で閲覧」を自動登録）
  - WinGet：`winget install tsunehimatoi.p2l-player`
  - ポータブル版：`p2l-player-v*-windows-<arch>.zip`
- **macOS**：`p2l-player-v*-macos-universal.dmg` を開き `/Applications` へドラッグ（Finder に `.p2lrt` / `.moc3` / `.qdpreview` / `.model3.json` / フォルダを登録）。
- **Linux**：`p2l-player-v*-linux-<arch>.tar.gz` を展開し `./install-desktop.sh` を実行（デスクトップエントリ・MIME 関連付け・`~/.local/bin/p2l-player` を登録、`./install-desktop.sh --uninstall` で解除）。

## プラットフォームと GPU バックエンド

| プラットフォーム | 対応バックエンド | 透過デスクトップ |
| --- | --- | --- |
| **Windows** | Direct3D 12（既定）、Direct3D 11、Vulkan、Software | DirectComposition ピクセル透過 |
| **macOS** | Metal（既定）、Software | 透過 `CAMetalLayer` |
| **Linux** | OpenGL 3.3 Core（既定）、Vulkan、Software | 透過 EGL / GLX サーフェス |

## CLI とショートカット

```bash
p2l-player [MODEL_OR_DIR_PATH] [--grid] [--backend=<auto|d3d12|d3d11|metal|opengl|vulkan|software>] [--gpu=<auto|0xLUID|INDEX>] [--transparent] [--topmost]
```

`P2L_TEX_CACHE_DIR=off` で永続 `P2LT` ディスクキャッシュを無効化できます（パス指定で保存先変更）。

| キー | 操作 | キー | 操作 |
| --- | --- | --- | --- |
| `O` / `B` | ファイルを開く / フォルダ閲覧 | `G` / `Ctrl+ホイール` | グリッド切替 / 列数変更（4〜20） |
| `Tab` | 独立インスペクター開閉 | `Space` / `R` | 再生・一時停止 / 視点リセット |
| `D` / `T` / `F` | 透過 / 最前面 / FPS 表示 | `Esc` | メニュー・透過・インスペクターを閉じる |

## ソースからビルド

Rust 1.87+ が必要です。

```bash
git clone https://github.com/tsunehimatoi/p2l-player.git && cd p2l-player
cargo build --release
```

## ライセンスとサードパーティ注記

[MIT License](LICENSE) のもとで公開されています。本プロジェクトは独立したオープンソースビューアーであり Live2D Inc. とは無関係です。Cubism SDK のバイナリやヘッダーは含まれません。`.moc3` / `.model3.json` を開く場合は公式の `Live2DCubismCore`（`.dll` / `.dylib` / `.so`）を標準パスまたは **オプション** タブから指定し、Live2D Inc. のライセンス条件を遵守してください。
