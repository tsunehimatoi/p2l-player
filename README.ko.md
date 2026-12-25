<div align="center">

<sub>[English](README.md) · [中文](README.zh.md) · **한국어** · [日本語](README.ja.md)</sub>

<img src="assets/icons/p2l-player.png" alt="p2l-player 아이콘" width="96">

# p2l-player

**가볍고 빠르게 실행되는 크로스 플랫폼 Live2D 모델 뷰어**<br>
`.p2lrt` 리그 및 Cubism(`.moc3` / `.model3.json` / `.zip`) 모델의 미리보기·파라미터 조절·애니메이션 재생 전용<br>
[`p2l-runtime`](https://github.com/tsunehimatoi/p2l-runtime)(`cubism-host`) 기반으로 동작하며 [PSD2Live](https://github.com/tsunehimatoi/psd2live) 데스크톱 편집기와 통일된 UI 스타일을 제공합니다

[![License: MIT](https://img.shields.io/badge/License-MIT-2563eb?style=flat-square&labelColor=1f2937)](LICENSE)
[![Ecosystem: PSD2Live](https://img.shields.io/badge/Ecosystem-PSD2Live-4ec9b0?style=flat-square&labelColor=1f2937)](https://github.com/tsunehimatoi/psd2live)

</div>

---

## PSD2Live 전체 생태계

`p2l-player`는 오픈소스 2D 리깅 & 애니메이션 스위트 **PSD2Live(`P2L`)** 체계의 독립 경량 데스크톱 모델 뷰어입니다.

| 구성 요소 | 역할 및 핵심 용도 | 진입점 / 저장소 | 라이선스 |
| --- | --- | --- | --- |
| **`p2l-desktop`** | 완전한 데스크톱 2D 리깅 & 애니메이션 편집기(필요한 Dock 창만 띄우는 **`p2l companion`** 모드 내장) | [`tsunehimatoi/psd2live`](https://github.com/tsunehimatoi/psd2live) | GPL-3.0 |
| **`p2l-cli`** | 헤드리스 CLI 엔진: 다중 인스턴스 데몬(`server`), 매개변수 호출(`call`), 오프라인 매뉴얼(`help`), 일괄 내보내기 | [`tsunehimatoi/psd2live`](https://github.com/tsunehimatoi/psd2live) | GPL-3.0 |
| **`p2l-mcp`** | AI Agent용 로컬 MCP 연동 계층(Streamable HTTP 및 네이티브 Stdio), 편집기와 분기 히스토리 공유 | [`README4AGENT`](https://github.com/tsunehimatoi/psd2live/blob/master/README4AGENT.md) | GPL-3.0 |
| **`p2l-runtime`** | 순수 Rust 임베디드 런타임 및 단일 C ABI 1.8: `.p2lrt`와 선택형 `.moc3` Host 로드, 멀티 GPU·소프트웨어 렌더러 내장 | [`tsunehimatoi/p2l-runtime`](https://github.com/tsunehimatoi/p2l-runtime) | MIT |
| **`p2l-player`** *(본 저장소)* | 빠른 모델 미리보기·파라미터 조절·애니메이션 재생에 집중한 독립 경량 크로스 플랫폼 뷰어 | [`tsunehimatoi/p2l-player`](https://github.com/tsunehimatoi/p2l-player) | MIT |
| **확장 및 예제** | 독립 `plugin-sdk`, `ComfyUI-PSD2Live-Bridge`, 커뮤니티 예제 및 워크플로 | [`tsunehimatoi/psd2live-examples`](https://github.com/tsunehimatoi/psd2live-examples) | MIT / GPL-3.0 |

```mermaid
flowchart LR
    A["p2l-desktop / p2l-cli / p2l-mcp<br/>(제작 및 내보내기)"] -->|".p2lrt / .moc3"| B["p2l-runtime<br/>(MIT · Rust · C ABI 1.8 · 멀티 GPU)"]
    C["외부 Cubism 모델<br/>(.moc3 / .model3.json / .zip)"] -.->|"선택 cubism-host"| B
    B --> D["p2l-player<br/>(독립 경량 뷰어)"]
    B --> E["Web · Godot 4 · Unity · C/C++ · 모바일"]
```

---

## 주요 특징

- **빠른 콜드 스타트와 가벼운 구성**: 순수 Rust(`winit` + `egui` + 제로 카피 네이티브 GPU 렌더링), 빌드 시 사전 컴파일된 D3D12 DXBC / Metal `.metallib` 셰이더, GPU·모델 병렬 초기화, 병렬 PNG 디코딩 및 프리멀티플라이드 업로드.
- **멀티 백엔드 GPU 가속과 자동 폴백**: `p2l-runtime` 내장 GPU 렌더러를 직접 사용하며 기본 백엔드 사용 불가 시 자동으로 폴백.
- **미리보기, 파라미터 및 애니메이션**:
  - 캔버스 이동·확대/축소·화면 맞춤, 픽셀 단위 히트 영역 클릭, 드래그 앤 드롭 및 CLI 실행 지원.
  - 배경 선택 드롭다운(다크 / 라이트 / 체커보드 / 프레임리스 투명 데스크톱) 및 항상 위 고정 핀 버튼.
  - 검색 가능한 그룹별 파라미터 슬라이더, 키포인트 스냅, 우클릭 키포인트 선택, 애니메이션 재생 중 실시간 파라미터 오버라이드.
  - 표정 전환, 타임라인 스크러버, 물리 / 눈 깜빡임 / 호흡 / 시선 추적 토글.
- **편집기 통일 UI 및 4개 언어 자동 감지**: `p2l-desktop`의 컴팩트 DCC 팔레트·아이콘·타이포그래피를 공유하며 `한국어`, `English`, `简体中文`, `日本語`를 자동 감지.

## 플랫폼 및 GPU 백엔드 지원

| 플랫폼 | 기본 백엔드 및 폴백 | `--backend` 지정 옵션 | 투명 데스크톱 |
| --- | --- | --- | --- |
| **Windows** | Direct3D 12(제로 카피) → Direct3D 11(제로 카피) → Software | `auto`, `d3d12`, `d3d11`, `vulkan`, `software` | DirectComposition 픽셀 단위 투명(`WS_EX_NOREDIRECTIONBITMAP`) |
| **macOS** | Metal(제로 카피) | `auto`, `metal`, `vulkan`, `software` | 투명 `CAMetalLayer` |
| **Linux** | OpenGL 3.3 Core(제로 카피) → Software | `auto`, `opengl`, `vulkan`, `software` | 투명 EGL / GLX 서피스 |

## 빌드 및 실행

Rust 1.87 이상이 필요합니다.

```bash
cargo build --release
cargo run --release -- [MODEL_PATH] [--backend=<auto|d3d12|d3d11|metal|opengl|vulkan|software>] [--transparent] [--topmost]
```

**지원 모델 입력**: `.p2lrt`, `.model3.json`, `.moc3`, `.zip`, `QDPREVIEW` 또는 모델 디렉터리.

**CLI 옵션**:
- `--backend=<auto|d3d12|d3d11|metal|opengl|vulkan|software>`: 렌더링 백엔드 선택(기본: `auto`)
- `--transparent`: 프레임리스 투명 데스크톱 모드로 시작
- `--topmost`: 창 항상 위 고정
- `-h`, `--help`: 도움말 표시

### 로컬 `p2l-runtime` 연동 개발

상위 폴더에 `../psd2live` 저장소가 함께 있다면 `.gitignore`에 포함된 `.cargo/config.toml`을 생성해 로컬 크레이트를 참조할 수 있습니다.

```toml
[patch."https://github.com/tsunehimatoi/psd2live.git"]
p2l-runtime = { path = "../psd2live/runtime" }
```

## 단축키

| 키 | 동작 |
| --- | --- |
| `O` | 모델 열기 |
| `Space` | 모션 재생 / 일시정지 |
| `Tab` | 파라미터 & 애니메이션 서랍 열기 / 닫기 |
| `D` | 투명 데스크톱 모드 전환 |
| `T` | 항상 위 고정 전환 |
| `R` | 카메라 뷰 초기화 |
| `Esc` | 투명 데스크톱 종료 / 서랍 닫기 |

## 라이선스 및 서드파티 안내

[MIT License](LICENSE)로 배포됩니다.

본 프로젝트는 독립 오픈소스 뷰어이며 Live2D Inc.와 어떠한 제휴, 후원 또는 공식 인증 관계도 없습니다. 본 저장소와 빌드 산출물에는 Live2D Cubism SDK 바이너리, 헤더 또는 독점 구성 요소가 포함되지 않습니다. `.moc3` / `.model3.json` 모델을 불러오려면 공식 경로에서 확보한 `Live2DCubismCore` 공유 라이브러리(`.dll` / `.dylib` / `.so`)를 표준 탐색 경로 또는 앱 내 **옵션** 탭에서 지정하고 Live2D Inc.의 해당 라이선스 규정을 준수하세요.
