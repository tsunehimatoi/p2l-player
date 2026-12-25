<div align="center">

<sub>[English](README.md) · [中文](README.zh.md) · **한국어** · [日本語](README.ja.md)</sub>

<img src="assets/icons/p2l-player.png" alt="p2l-player 아이콘" width="96">

# p2l-player

**빠르고 가벼운 크로스 플랫폼 Live2D(`.p2lrt` & Cubism) 뷰어 및 실시간 폴더 월**

[![License: MIT](https://img.shields.io/badge/License-MIT-2563eb?style=flat-square&labelColor=1f2937)](LICENSE)

<br>

<img src="assets/screenshots/showcase.jpg" alt="p2l-player 쇼케이스" width="100%">

<sub>20열 실시간 모델 월(494 FPS), 독립 단일 창(996 FPS), 투명 데스크톱, 독립 인스펙터 창(서드파티 모델은 모자이크 처리됨).</sub>

</div>

---

## 핵심 기능

- **지원 포맷**: `.p2lrt`, `.model3.json`, `.moc3`, `.zip`, `QDPREVIEW` 또는 임의의 폴더.
- **실시간 폴더 월(`--grid`)**: 백그라운드 데몬 없이 디렉터리를 재귀 스캔하며 **정적 썸네일이 아닌 화면에 보이는 모든 모델을 GPU에서 실시간 렌더링·애니메이션 재생**. 4~20열(`Ctrl+휠`), 모델 순서 기준 스크롤 유지, 다중 조건 필터 및 정렬(`-제외어` 지원), 프로스트 글래스 호버 정보 카드, 적응형 LOD 및 영구 `P2LT` 디스크 캐시 지원.
- **멀티 윈도우 & 독립 인스펙터**: 모델 클릭 시 독립 새 미리보기 창으로 열림. 독립 GPU 가속 인스펙터 창(`상세 <모델명>`)에서 파일/텍스처/VRAM 정보, 실시간 파라미터 슬라이더, 모션/표정 재생, 물리/깜빡임/시선 추적, GPU·렌더 백엔드·프레임률 제한(`VSync` / `60` / `120` / `240 FPS` / `무제한`) 실시간 전환 제공.
- **데스크톱 & OS 통합**: 프레임리스 투명 데스크톱, 항상 위 고정, 그리드/단일 뷰 우클릭 메뉴(폴더에서 열기·경로 복사·다시 불러오기), 파일 연결 및 폴더 우클릭 통합 OS 설치 프로그램, 강화된 로컬 경로/아카이브 보안 검증, 4개 언어 UI(`한국어` / `English` / `简体中文` / `日本語`).

> [`p2l-runtime`](https://github.com/tsunehimatoi/p2l-runtime) 기반 · [PSD2Live](https://github.com/tsunehimatoi/psd2live) 생태계의 독립 경량 뷰어.

## 성능

| 항목 | 측정치 |
| --- | --- |
| 단일 모델 미리보기 | **996+ FPS**(D3D12 제로 카피) |
| 실시간 폴더 월(6열 / 20열 · 240+ 모델) | **1,400+ FPS / 494+ FPS** |
| 디렉터리 스캔(5,704개 모델 · 데몬 없음) | **~202 ms**(`Win32 Fast`) |
| 120모델 일괄 로드(512 / 1024 LOD) | 캐시 **80 ms(1,496/s) / 113 ms(1,065/s)** · 콜드 **1.5 s(79/s)** |
| 병렬 순차 디스크 읽기 / 바이너리 크기 | **9.18 GB/s** · **~5.1 MB** |

### Live2D Cubism 5.3 Viewer 대비 상대 성능(배율)

> 호환 모델 4개 조건 실측 배율(`CubismViewer5 / p2l-player`, `> 1×`일수록 `p2l-player`가 더 빠르고 가벼움). 런타임 용량은 **58× 더 작음**(`4.87 MB` 대 `283.7 MB`).

| 시나리오 | 창 표시 | 모델 로드 | 피크 RAM | 정상 CPU(240 대 60 FPS) | 종료 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 빈 실행 | **61.1×** | — | **1.42×** | **1.0×**(`0.00%` 유휴) | **1.63×** |
| 8K 단일 페이지(31 MB) | **18.3×** | **6.51×** | **2.68×** | **2.26×** | **2.41×** |
| 6×8K 멀티 페이지(94 MB) | **21.0×** | **9.55×** | **1.99×** | **4.15×** | **4.17×** |
| 16K 단일 페이지(58 MB) | **233.8×** | **4.12×** | **1.55×** | **5.17×** | **2.42×** |

<details>
<summary>테스트 환경 및 단계별 세부 지표</summary>

- **환경**: Intel Core Ultra 9 275HX(24C), Samsung PM9A1 PCIe 4.0 NVMe, Windows 11 D3D12, `--release`(약 5.1 MB), 실제 5,704개 `.model3.json` 컬렉션(8K/16K 아틀라스 및 880 KB 매니페스트 포함).
- **단계별**: `fast_rig` 평균 **6.6 ms**(p50 4.3 ms) · 텍스처 디코드 콜드 **73.2 ms** / 웜 **0.60 ms**(`P2LT` 장당 약 442 KB) · 초대형 880 KB 매니페스트 **46.2 ms** 직렬(22T `< 80 ms`) · D3D12 GPU 업로드 **0.78 ms** / 드로우 **0.59 ms**.
- **전용 VRAM 참고**: D3D12 밉맵 체인 생성으로 인해 로드된 모델의 전용 VRAM 비율은 Cubism 5.3 Viewer 대비 `0.65×–0.96×`입니다.

```bash
P2L_BENCH_DIR=/path/to/models cargo test --release bench_real_collection -- --ignored --nocapture
```

</details>

## 설치 및 파일 연결

최신 릴리스는 [GitHub Releases](https://github.com/tsunehimatoi/p2l-player/releases)에서 다운로드할 수 있습니다.

- **Windows**:
  - 설치 프로그램: `p2l-player-v*-windows-<arch>-setup.exe`(`.p2lrt` / `.moc3` / `.qdpreview` 파일 연결, `.model3.json` 연결 프로그램 등록, 폴더 우클릭 "p2l-player로 찾아보기" 포함)
  - WinGet: `winget install tsunehimatoi.p2l-player`
  - 포터블: `p2l-player-v*-windows-<arch>.zip`
- **macOS**: `p2l-player-v*-macos-universal.dmg`를 열어 `/Applications`로 드래그(Finder에 `.p2lrt` / `.moc3` / `.qdpreview` / `.model3.json` 및 폴더 연결 등록).
- **Linux**: `p2l-player-v*-linux-<arch>.tar.gz` 압축 해제 후 `./install-desktop.sh` 실행(데스크톱 항목, MIME 연결 및 `~/.local/bin/p2l-player` 등록, `--uninstall`로 제거).

## 플랫폼 및 GPU 백엔드

| 플랫폼 | 지원 백엔드 | 투명 데스크톱 |
| --- | --- | --- |
| **Windows** | Direct3D 12(기본), Direct3D 11, Vulkan, Software | DirectComposition 픽셀 단위 투명 |
| **macOS** | Metal(기본), Software | 투명 `CAMetalLayer` |
| **Linux** | OpenGL 3.3 Core(기본), Vulkan, Software | 투명 EGL / GLX 서피스 |

## CLI 및 단축키

```bash
p2l-player [MODEL_OR_DIR_PATH] [--grid] [--backend=<auto|d3d12|d3d11|metal|opengl|vulkan|software>] [--gpu=<auto|0xLUID|INDEX>] [--transparent] [--topmost]
```

`P2L_TEX_CACHE_DIR=off`로 영구 `P2LT` 디스크 캐시를 비활성화할 수 있습니다(경로 지정 시 저장 위치 변경).

| 키 | 동작 | 키 | 동작 |
| --- | --- | --- | --- |
| `O` / `B` | 파일 열기 / 폴더 탐색 | `G` / `Ctrl+휠` | 그리드 전환 / 열 수(4~20) |
| `Tab` | 독립 인스펙터 열기/닫기 | `Space` / `R` | 재생·일시정지 / 카메라 초기화 |
| `D` / `T` / `F` | 투명 / 항상 위 / FPS 표시 | `Esc` | 메뉴·투명·인스펙터 닫기 |

## 소스에서 빌드

Rust 1.87+가 필요합니다.

```bash
git clone https://github.com/tsunehimatoi/p2l-player.git && cd p2l-player
cargo build --release
```

## 라이선스 및 서드파티 안내

[MIT License](LICENSE)로 배포됩니다. 본 프로젝트는 독립 오픈소스 뷰어이며 Live2D Inc.와 무관합니다. Cubism SDK 바이너리나 헤더는 포함되지 않습니다. `.moc3` / `.model3.json`을 열려면 공식 `Live2DCubismCore`(`.dll` / `.dylib` / `.so`)를 표준 탐색 경로 또는 **옵션** 탭에서 지정하고 Live2D Inc. 라이선스 조건을 준수하세요.
