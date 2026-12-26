<!-- lang: en zh ja ko -->
<p align="right"><sub><a href="README.md">English</a> · <a href="README.zh.md">中文</a> · <strong>日本語</strong> · <a href="README.ko.md">한국어</a></sub></p>

# <img src="assets/icons/p2l-player.svg" alt="" width="34" align="absmiddle">&nbsp; p2l-player

**高速・軽量なクロスプラットフォーム Live2D（`.p2lrt` & Cubism）ビューアー＆リアルタイムモデルウォール** —— 純 Rust ランタイム [`p2l-runtime`](https://github.com/tsunehimatoi/p2l-runtime) 上に構築された、[PSD2Live](https://github.com/tsunehimatoi/psd2live) エコシステムの独立軽量ビューアー。ネイティブ GPU 描画、透過デスクトップ、マルチウィンドウ表示、独立インスペクターを JVM なしで提供します。

[![Release](https://img.shields.io/github/v/release/tsunehimatoi/p2l-player?style=flat-square&label=%E3%83%AA%E3%83%AA%E3%83%BC%E3%82%B9&labelColor=1f2937&color=2563eb)](https://github.com/tsunehimatoi/p2l-player/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/tsunehimatoi/p2l-player/total?style=flat-square&label=%E3%83%80%E3%82%A6%E3%83%B3%E3%83%AD%E3%83%BC%E3%83%89&labelColor=1f2937&color=059669)](https://github.com/tsunehimatoi/p2l-player/releases)
[![Stars](https://img.shields.io/github/stars/tsunehimatoi/p2l-player?style=flat-square&label=Stars&labelColor=1f2937&color=d97706)](https://github.com/tsunehimatoi/p2l-player/stargazers)
[![License](https://img.shields.io/badge/MIT-475569?style=flat-square&label=%E3%83%A9%E3%82%A4%E3%82%BB%E3%83%B3%E3%82%B9&labelColor=1f2937)](LICENSE)<br>
[![PSD2Live](https://img.shields.io/github/v/release/tsunehimatoi/psd2live?style=flat-square&logo=github&logoColor=white&label=PSD2Live%20%C2%B7%20%E3%82%A8%E3%83%87%E3%82%A3%E3%82%BF%E3%83%BC&labelColor=1f2937&color=2563eb)](https://github.com/tsunehimatoi/psd2live)
[![p2l-runtime](https://img.shields.io/github/v/release/tsunehimatoi/p2l-runtime?style=flat-square&logo=rust&logoColor=white&label=p2l-runtime%20%C2%B7%20%E3%83%A9%E3%83%B3%E3%82%BF%E3%82%A4%E3%83%A0%20%28MIT%29&labelColor=1f2937&color=ea580c)](https://github.com/tsunehimatoi/p2l-runtime)

[**ダウンロード**](https://github.com/tsunehimatoi/p2l-player/releases/latest) &nbsp;·&nbsp; [主な機能](#主な機能) &nbsp;·&nbsp; [パフォーマンス](#パフォーマンス) &nbsp;·&nbsp; [インストール](#インストールとファイル関連付け) &nbsp;·&nbsp; [プラットフォーム](#プラットフォームと-gpu-バックエンド) &nbsp;·&nbsp; [CLI とショートカット](#cli-とショートカット) &nbsp;·&nbsp; [ビルド](#ソースからビルド)

<img src="assets/screenshots/showcase.jpg" alt="p2l-player ショーケース" width="100%">

<sub>20 列ライブモデルウォール（5,704 モデル @ 494 FPS、サードパーティモデルはモザイク処理済み）、独立シングルモデルプレビュー（996 FPS）、フレームレス透過デスクトップモード、および独立ネイティブ GPU インスペクターウィンドウ。</sub>

---

## 主な機能

- **対応フォーマット**：`.p2lrt`、`.model3.json`、`.moc3`、`.zip`、`QDPREVIEW`、または任意のフォルダ。[`p2l-runtime`](https://github.com/tsunehimatoi/p2l-runtime)（[PSD2Live](https://github.com/tsunehimatoi/psd2live) プロジェクトの一部）で駆動します。
- **リアルタイムモデルウォール（`--grid`）**：常駐デーモンなしでディレクトリを再帰スキャンし、**静止サムネイルではなく表示中の全モデルを GPU 上でリアルタイム描画・アニメーション再生**。4–20 列（`Ctrl + ホイール`）、モデル順スクロール位置アンカー、多条件フィルター＆ソート（`-語句` 除外対応）、DPI 適応型テクスチャ LOD（`512`/`1024`/`2048`）、永続ロスレス `P2LT` テクスチャキャッシュ、すりガラス風ホバー情報カードに対応します。
- **マルチウィンドウ＆独立インスペクター**：モデルをクリックすると新しい独立プレビューウィンドウで表示。独立ネイティブ GPU インスペクターウィンドウ（`詳細 <モデル名>`）からファイル／フォルダ／テクスチャ／VRAM 詳細、キーポイント吸着＆上書き対応のリアルタイムパラメータスライダー、モーション／表情再生、GPU アダプタ＆描画バックエンドのライブ熱切替、フレームレート／VSync 制御（`VSync`、`60`、`120`、`240 FPS`、`無制限`）を操作できます。
- **デスクトップ＆OS 統合**：フレームレス透過デスクトップ、最前面固定、グリッド／シングル双方の右クリックメニュー（フォルダで表示、パス／名前コピー、フォルダで絞り込み、再読み込み）、ファイル関連付け＆Explorer／Finder／XDG フォルダ操作付き OS インストーラー、強化されたローカルパス／アーカイブ読み込み検証、`日本語` / `English` / `简体中文` / `한국어` の自動ローカライズに対応します。

---

## パフォーマンス

| 指標 | 測定結果 |
| --- | --- |
| シングルモデルプレビュー | **996+ FPS**（D3D12 ゼロコピー） |
| ライブモデルウォール（6 列 / 20 列、240+ モデル） | **1,400+ FPS / 494+ FPS** |
| ディレクトリスキャン（5,704 モデル、常駐デーモンなし） | **~202 ms**（`Win32 Fast`） |
| 120 モデル一括読込（512 / 1024 LOD） | **80 ms（1,496/s）/ 113 ms（1,065/s）** キャッシュ · **1.5 s（79/s）** コールド |
| シーケンシャルディスク読込 / バイナリサイズ | **9.18 GB/s** · **~5.1 MB** |

### Live2D Cubism 5.3 Viewer との比較（倍率、大きいほど高速・軽量）

ランタイム容量：**58× 小型**（`4.87 MB` 単一バイナリ 対 `283.7 MB` 同梱ランタイム）。

| シナリオ | 起動 | 読込 | ピーク RAM | 定常 CPU（240 対 60 FPS） | 終了 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 空起動 | **61.1×** | — | **1.42×** | **1.0×**（`0.00%` 待機） | **1.63×** |
| 8K 単一ページ（31 MB） | **18.3×** | **6.51×** | **2.68×** | **2.26×** | **2.41×** |
| 6×8K マルチページ（94 MB） | **21.0×** | **9.55×** | **1.99×** | **4.15×** | **4.17×** |
| 16K 単一ページ（58 MB） | **233.8×** | **4.12×** | **1.55×** | **5.17×** | **2.42×** |

<details>
<summary>詳細な測定環境とステージ別内訳</summary>

- **テスト環境**：Intel Core Ultra 9 275HX（24 コア）、Samsung PM9A1 PCIe 4.0 NVMe SSD、Windows 11、Direct3D 12、`--release`（約 5.11 MB）、実コレクション **5,704 件の `.model3.json` モデル**（8K/16K アトラスおよび 622 モーション入り 880 KB マニフェストを含む）。
- **リグ読込（`fast_rig`）**：平均 **6.60 ms**（p50 `4.29 ms`）。
- **テクスチャデコード（60 モデル／109 ページ、3× 8K 含む）**：コールド **73.19 ms**（ストリーミング SIMD `fdeflate` + L1 ダウンサンプル）／ウォーム **0.60 ms**（`P2LT` キャッシュ、約 442 KB/ページ）。
- **120 モデルジャンプ処理性能（24T）**：512 LOD で `2.22 GB/s` デコード BGRA（80.2 ms ウォーム）· 1024 LOD で `6.28 GB/s`（112.7 ms ウォーム）。
- **上位 20 件の最大 880 KB マニフェスト（各 622 モーション + 2,034 サウンド参照、512 LOD コールド）**：直列 **46.2 ms/モデル**（22 スレッド実時間 `< 80 ms`）。
- **D3D12 GPU アップロード＆描画（35 モデル @ 512 LOD）**：アップロード **0.78 ms/モデル**（ミップマップ有 `1.47 GB/s`、無 `0.49 ms` / `2.35 GB/s`）、描画 **0.59 ms/モデル**。
- **比較注記（専用 VRAM）**：フル D3D12 ミップマップチェーンのため読込済みモデルの専用 VRAM 効率は Cubism 5.3 Viewer 比 `0.65×–0.96×` となりますが、システム全体の RAM 使用量は `1.55×–2.68×` 低く抑えられます。

手元のモデルコレクションで再現：

```bash
P2L_BENCH_DIR=/path/to/models cargo test --release bench_real_collection -- --ignored --nocapture
```

</details>

---

## インストールとファイル関連付け

[GitHub Releases](https://github.com/tsunehimatoi/p2l-player/releases) からビルド済みパッケージを入手できます：

- **Windows**：
  - **インストーラー**：`p2l-player-v*-windows-<arch>-setup.exe` を実行（`.p2lrt`、`.moc3`、`.qdpreview` を関連付け、`.model3.json` の「プログラムから開く」およびエクスプローラーのフォルダ右クリック「Browse Live2D Models with p2l-player」を登録）。
  - **ポータブル版**：`p2l-player-v*-windows-<arch>.zip` を展開し `p2l-player.exe` を実行。
- **macOS**：`p2l-player-v*-macos-universal.dmg` を開き `p2l-player.app` を `/Applications` へドラッグ（Finder に `.p2lrt`、`.moc3`、`.qdpreview`、`.model3.json` およびフォルダ関連付けを登録）。
- **Linux**：`p2l-player-v*-linux-<arch>.tar.gz` を展開し `./install-desktop.sh` を実行（root 不要でデスクトップエントリ・MIME 関連付け・`~/.local/bin/p2l-player` を導入。アンインストールは `./install-desktop.sh --uninstall`）。

---

## プラットフォームと GPU バックエンド

| プラットフォーム | 既定バックエンド＆フォールバック | `--backend` オプション | 透過デスクトップ |
| --- | --- | --- | --- |
| **Windows** | Direct3D 12 → Direct3D 11 → Software | `auto`, `d3d12`, `d3d11`, `vulkan`, `software` | DirectComposition（`WS_EX_NOREDIRECTIONBITMAP`） |
| **macOS** | Metal → Software | `auto`, `metal`, `software` | 透過 `CAMetalLayer` |
| **Linux** | OpenGL 3.3 Core → Software | `auto`, `opengl`, `vulkan`, `software` | 透過 EGL / GLX |

## CLI とショートカット

```bash
p2l-player [MODEL_OR_FOLDER] [--grid] [--backend=<auto|d3d12|d3d11|metal|opengl|vulkan|software>] [--gpu=<auto|0xLUID|INDEX>] [--transparent] [--topmost]
```

- `--grid` ディレクトリをライブモデルウォールで直接開く。
- `--gpu=<auto|0xLUID|INDEX>` GPU アダプタを指定（`auto` は最大 VRAM の独立 GPU を優先）。
- `--backend=...` グラフィックスバックエンドを選択（既定 `auto`）。
- `--transparent` / `--topmost` フレームレス透過または最前面固定で起動。
- `P2L_TEX_CACHE_DIR=off` 永続 `P2LT` テクスチャディスクキャッシュを無効化（またはカスタムパスを指定）。

| キー | 操作 | キー | 操作 |
| --- | --- | --- | --- |
| `O` | モデルを開く | `Space` | 再生 / 一時停止 |
| `B` | フォルダ閲覧（グリッド） | `Tab` | 独立インスペクター開閉 |
| `G` | グリッド / シングル切替 | `D` | 透過デスクトップ |
| `F` | FPS HUD 表示切替 | `T` | 最前面固定 |
| `Ctrl + ホイール` | グリッド列数（4–20） | `R` / `Esc` | 視点リセット / オーバーレイ終了 |

## ソースからビルド

Rust 1.87+ が必要です：

```bash
cargo build --release
```

## ライセンスとサードパーティ注記

[MIT License](LICENSE) のもとで公開されています。

本プロジェクトは独立したオープンソースビューアーであり、Live2D Inc. とはいかなる提携・支援・推奨関係もなく、Live2D Cubism SDK のバイナリやヘッダーも同梱していません。`.moc3` / `.model3.json` モデルを読み込む場合は、公式チャネルから `Live2DCubismCore`（`.dll` / `.dylib` / `.so`）を入手し、標準検索パスまたは **オプション** タブから読み込んだ上で、Live2D Inc. のライセンス条件を遵守してください。
