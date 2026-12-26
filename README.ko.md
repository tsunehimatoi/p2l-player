<!-- lang: en zh ja ko -->
<p align="right"><sub><a href="README.md">English</a> · <a href="README.zh.md">中文</a> · <a href="README.ja.md">日本語</a> · <strong>한국어</strong></sub></p>

# <img src="assets/icons/p2l-player.svg" alt="" width="34" align="absmiddle">&nbsp; p2l-player

**빠르고 가벼운 크로스 플랫폼 Live2D(`.p2lrt` & Cubism) 뷰어 및 실시간 폴더 월** — 순수 Rust 런타임 [`p2l-runtime`](https://github.com/tsunehimatoi/p2l-runtime) 기반으로 구축된 [PSD2Live](https://github.com/tsunehimatoi/psd2live) 생태계의 독립 경량 뷰어입니다. JVM 없이 네이티브 GPU 하드웨어 렌더링, 투명 데스크톱, 멀티 윈도우 미리보기 및 독립 인스펙터를 제공합니다.

[![Release](https://img.shields.io/github/v/release/tsunehimatoi/p2l-player?style=flat-square&label=%EB%A6%B4%EB%A6%AC%EC%8A%A4&labelColor=1f2937&color=2563eb)](https://github.com/tsunehimatoi/p2l-player/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/tsunehimatoi/p2l-player/total?style=flat-square&label=%EB%8B%A4%EC%9A%B4%EB%A1%9C%EB%93%9C&labelColor=1f2937&color=059669)](https://github.com/tsunehimatoi/p2l-player/releases)
[![Stars](https://img.shields.io/github/stars/tsunehimatoi/p2l-player?style=flat-square&label=Stars&labelColor=1f2937&color=d97706)](https://github.com/tsunehimatoi/p2l-player/stargazers)
[![License](https://img.shields.io/badge/MIT-475569?style=flat-square&label=%EB%9D%BC%EC%9D%B4%EC%84%A0%EC%8A%A4&labelColor=1f2937)](LICENSE)<br>
[![PSD2Live](https://img.shields.io/github/v/release/tsunehimatoi/psd2live?style=flat-square&logo=github&logoColor=white&label=PSD2Live%20%C2%B7%20%ED%8E%B8%EC%A7%91%EA%B8%B0&labelColor=1f2937&color=2563eb)](https://github.com/tsunehimatoi/psd2live)
[![p2l-runtime](https://img.shields.io/github/v/release/tsunehimatoi/p2l-runtime?style=flat-square&logo=rust&logoColor=white&label=p2l-runtime%20%C2%B7%20%EB%9F%B0%ED%83%80%EC%9E%84%20%28MIT%29&labelColor=1f2937&color=ea580c)](https://github.com/tsunehimatoi/p2l-runtime)

[**다운로드**](https://github.com/tsunehimatoi/p2l-player/releases/latest) &nbsp;·&nbsp; [핵심 기능](#핵심-기능) &nbsp;·&nbsp; [성능](#성능) &nbsp;·&nbsp; [설치 및 연결](#설치-및-파일-연결) &nbsp;·&nbsp; [플랫폼 및 백엔드](#플랫폼-및-gpu-백엔드) &nbsp;·&nbsp; [CLI 및 단축키](#cli-및-단축키) &nbsp;·&nbsp; [빌드](#소스에서-빌드)

<img src="assets/screenshots/showcase.jpg" alt="p2l-player 쇼케이스" width="100%">

<sub>20열 실시간 폴더 월(5,704개 모델 @ 494 FPS, 서드파티 모델은 모자이크 처리됨), 독립 단일 모델 미리보기(996 FPS), 프레임리스 투명 데스크톱 모드 및 독립 네이티브 GPU 인스펙터 창.</sub>

---

## 핵심 기능

- **지원 포맷**: `.p2lrt`, `.model3.json`, `.moc3`, `.zip`, `QDPREVIEW` 또는 임의의 디렉터리. [`p2l-runtime`](https://github.com/tsunehimatoi/p2l-runtime)([PSD2Live](https://github.com/tsunehimatoi/psd2live) 프로젝트의 구성 요소)로 구동됩니다.
- **실시간 폴더 월(`--grid`)**: 백그라운드 데몬 없이 전체 폴더를 재귀 스캔하며 **정적 썸네일이 아닌 화면에 보이는 모든 모델을 GPU에서 실시간 렌더링 및 애니메이션 재생**합니다. 4–20열(`Ctrl + 휠`), 모델 순서 기준 스크롤 고정, 다중 조건 필터링 및 정렬(`-제외어` 지원), DPI 적응형 텍스처 LOD(`512`/`1024`/`2048`), 영구 무손실 `P2LT` 텍스처 캐시, 프로스트 글래스 호버 정보 카드를 지원합니다.
- **멀티 윈도우 및 독립 인스펙터**: 모델 클릭 시 새로운 독립 미리보기 창으로 열립니다. 독립 네이티브 GPU 인스펙터 창(`상세 <모델명>`)에서 파일/폴더/텍스처/VRAM 정보, 키포인트 스냅 및 오버라이드 지원 실시간 파라미터 슬라이더, 모션/표정 재생, GPU 어댑터 및 렌더 백엔드 실시간 전환, 프레임률/VSync 제어(`VSync`, `60`, `120`, `240 FPS`, `무제한`)를 제공합니다.
- **데스크톱 및 OS 통합**: 프레임리스 투명 데스크톱 모드, 항상 위 고정, 그리드/단일 뷰 우클릭 컨텍스트 메뉴(폴더에서 열기, 경로/이름 복사, 폴더별 필터, 새로고침), 파일 연결 및 Explorer/Finder/XDG 폴더 작업이 포함된 OS 설치 프로그램, 강화된 로컬 경로/아카이브 보안 검증, `한국어` / `English` / `简体中文` / `日本語` 자동 현지화를 지원합니다.

---

## 성능

| 지표 | 측정 결과 |
| --- | --- |
| 단일 모델 미리보기 | **996+ FPS**(D3D12 제로 카피) |
| 실시간 폴더 월(6열 / 20열, 240+ 모델) | **1,400+ FPS / 494+ FPS** |
| 디렉터리 스캔(5,704개 모델, 데몬 없음) | **~202 ms**(`Win32 Fast`) |
| 120모델 일괄 로드(512 / 1024 LOD) | **80 ms(1,496/s) / 113 ms(1,065/s)** 캐시 · **1.5 s(79/s)** 콜드 |
| 순차 디스크 읽기 / 바이너리 크기 | **9.18 GB/s** · **~5.1 MB** |

### Live2D Cubism 5.3 Viewer 대비 비교(배율, 높을수록 빠름 / 가벼움)

런타임 용량: **58× 더 작음**(`4.87 MB` 단일 바이너리 대 `283.7 MB` 번들 런타임).

| 시나리오 | 시작 | 로드 | 피크 RAM | 정상 CPU(240 대 60 FPS) | 종료 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 빈 실행 | **61.1×** | — | **1.42×** | **1.0×**(`0.00%` 유휴) | **1.63×** |
| 8K 단일 페이지(31 MB) | **18.3×** | **6.51×** | **2.68×** | **2.26×** | **2.41×** |
| 6×8K 멀티 페이지(94 MB) | **21.0×** | **9.55×** | **1.99×** | **4.15×** | **4.17×** |
| 16K 단일 페이지(58 MB) | **233.8×** | **4.12×** | **1.55×** | **5.17×** | **2.42×** |

<details>
<summary>상세 테스트 환경 및 단계별 세부 지표</summary>

- **테스트 환경**: Intel Core Ultra 9 275HX(24코어), Samsung PM9A1 PCIe 4.0 NVMe SSD, Windows 11, Direct3D 12, `--release`(약 5.11 MB), 실제 **5,704개 `.model3.json` 모델 라이브러리**(8K/16K 아틀라스 및 622개 모션이 포함된 880 KB 매니페스트 포함).
- **리그 로드(`fast_rig`)**: 평균 **6.60 ms**(p50 `4.29 ms`).
- **텍스처 디코드(60모델 샘플, 109페이지, 3× 8K 포함)**: 콜드 **73.19 ms**(스트리밍 SIMD `fdeflate` + L1 다운샘플) / 웜 **0.60 ms**(`P2LT` 캐시, 페이지당 약 442 KB).
- **120모델 점프 처리량(24T)**: 512 LOD에서 `2.22 GB/s` 디코드 BGRA(80.2 ms 웜) · 1024 LOD에서 `6.28 GB/s`(112.7 ms 웜).
- **상위 20개 최대 880 KB 매니페스트(각 622개 모션 + 2,034개 사운드 참조, 512 LOD 콜드)**: 직렬 **46.2 ms/모델**(22스레드 기준 `< 80 ms`).
- **D3D12 GPU 업로드 및 드로우(35모델 @ 512 LOD)**: 업로드 **0.78 ms/모델**(밉맵 포함 `1.47 GB/s`, 밉맵 제외 `0.49 ms` / `2.35 GB/s`), 드로우 **0.59 ms/모델**.
- **비교 참고(전용 VRAM)**: 전체 D3D12 밉맵 체인 생성으로 인해 로드된 모델의 전용 VRAM 효율은 Cubism 5.3 Viewer 대비 `0.65×–0.96×`이지만 전체 시스템 RAM 사용량은 `1.55×–2.68×` 더 낮습니다.

보유한 모델 컬렉션에서 재현:

```bash
P2L_BENCH_DIR=/path/to/models cargo test --release bench_real_collection -- --ignored --nocapture
```

</details>

---

## 설치 및 파일 연결

[GitHub Releases](https://github.com/tsunehimatoi/p2l-player/releases)에서 사전 빌드된 패키지를 다운로드하세요:

- **Windows**:
  - **설치 프로그램**: `p2l-player-v*-windows-<arch>-setup.exe` 실행(`.p2lrt`, `.moc3`, `.qdpreview` 파일 연결, `.model3.json` 연결 프로그램 등록, 탐색기 폴더 우클릭 **Browse Live2D Models with p2l-player** 메뉴 추가).
  - **포터블**: `p2l-player-v*-windows-<arch>.zip` 압축 해제 후 `p2l-player.exe` 실행.
- **macOS**: `p2l-player-v*-macos-universal.dmg`를 열고 `p2l-player.app`을 `/Applications`로 드래그(Finder에 `.p2lrt`, `.moc3`, `.qdpreview`, `.model3.json` 및 폴더 연결 등록).
- **Linux**: `p2l-player-v*-linux-<arch>.tar.gz` 압축 해제 후 `./install-desktop.sh` 실행(root 권한 없이 데스크톱 항목, MIME 연결 및 `~/.local/bin/p2l-player` 설치; 제거 시 `./install-desktop.sh --uninstall`).

---

## 플랫폼 및 GPU 백엔드

| 플랫폼 | 기본 백엔드 및 폴백 | `--backend` 옵션 | 투명 데스크톱 |
| --- | --- | --- | --- |
| **Windows** | Direct3D 12 → Direct3D 11 → Software | `auto`, `d3d12`, `d3d11`, `vulkan`, `software` | DirectComposition(`WS_EX_NOREDIRECTIONBITMAP`) |
| **macOS** | Metal → Software | `auto`, `metal`, `software` | 투명 `CAMetalLayer` |
| **Linux** | OpenGL 3.3 Core → Software | `auto`, `opengl`, `vulkan`, `software` | 투명 EGL / GLX |

## CLI 및 단축키

```bash
p2l-player [MODEL_OR_FOLDER] [--grid] [--backend=<auto|d3d12|d3d11|metal|opengl|vulkan|software>] [--gpu=<auto|0xLUID|INDEX>] [--transparent] [--topmost]
```

- `--grid` 디렉터리를 실시간 폴더 월로 바로 열기.
- `--gpu=<auto|0xLUID|INDEX>` GPU 어댑터 선택(`auto`는 최대 VRAM 외장 GPU 우선).
- `--backend=...` 그래픽 백엔드 선택(기본값 `auto`).
- `--transparent` / `--topmost` 프레임리스 투명 모드 또는 항상 위 고정으로 시작.
- `P2L_TEX_CACHE_DIR=off` 영구 `P2LT` 텍스처 디스크 캐시 비활성화(또는 사용자 지정 경로 설정).

| 키 | 동작 | 키 | 동작 |
| --- | --- | --- | --- |
| `O` | 모델 열기 | `Space` | 재생 / 일시정지 |
| `B` | 폴더 탐색(그리드) | `Tab` | 독립 인스펙터 창 토글 |
| `G` | 그리드 / 단일 뷰 전환 | `D` | 투명 데스크톱 |
| `F` | FPS HUD 토글 | `T` | 항상 위 고정 |
| `Ctrl + 휠` | 그리드 열 수(4–20) | `R` / `Esc` | 뷰 초기화 / 오버레이 종료 |

## 소스에서 빌드

Rust 1.87+가 필요합니다:

```bash
cargo build --release
```

## 라이선스 및 서드파티 안내

[MIT License](LICENSE)로 배포됩니다.

본 프로젝트는 Live2D Inc.와 어떠한 제휴, 후원 또는 보증 관계도 없는 독립 오픈소스 뷰어이며 Live2D Cubism SDK 바이너리나 헤더를 포함하지 않습니다. `.moc3` / `.model3.json` 모델을 불러오려면 공식 경로를 통해 `Live2DCubismCore`(`.dll` / `.dylib` / `.so`)를 확보하여 표준 탐색 경로 또는 **옵션** 탭에서 로드하고 Live2D Inc.의 라이선스 조건을 준수하세요.
