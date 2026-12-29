---
title: 설치 및 초기 설정
description: Windows, macOS, Linux에서 EasyHub 0.2.0을 설치하고 easyhub CLI와 격리 프로필을 구성하는 방법을 안내합니다.
sidebar:
  order: 1
---

EasyHub(v0.2.0, 리본 **EH** 로고)는 Windows, macOS, Linux용 네이티브 데스크톱 앱과 커맨드라인 런타임으로 제공됩니다. 모든 기능은 로컬 머신에서 실행되며 사용자가 직접 연결한 모델 공급자, MCP 서버, 셀프호스트 릴레이에만 통신합니다.

## 데스크톱 앱 설치

[GitHub 릴리스 페이지](https://github.com/AquilaXk/easyhub/releases)에서 운영체제에 맞는 설치 파일을 내려받으세요.

| 플랫폼 | 파일명 | 참고 |
| --- | --- | --- |
| Windows (x64) | `easyhub-desktop-win-x64.exe` | SmartScreen 경고가 뜨면 **추가 정보 → 실행**을 선택하세요. |
| macOS (Apple Silicon) | `easyhub-desktop-mac-arm64.dmg` | **EasyHub.app**을 `/Applications` 폴더로 옮기세요. |
| macOS (Intel) | `easyhub-desktop-mac-x64.dmg` | **EasyHub.app**을 `/Applications` 폴더로 옮기세요. |
| Linux (x64) | `easyhub-desktop-linux-x86_64.AppImage` 또는 `.deb` | AppImage는 실행 권한(`chmod +x`)을 부여하거나 `.deb`를 `apt`로 설치하세요. |
| Linux (ARM64) | `easyhub-desktop-linux-arm64.AppImage` 또는 `.deb` | 네이티브 ARM64 빌드입니다. |

처음 실행하면 아래 순서로 초기 설정을 마칠 수 있습니다.

1. 표시 언어와 테마(라이트/다크)를 선택합니다.
2. 모델 공급자를 한 곳 이상 연결합니다(`agy acp`, OAuth 또는 API 키).
3. 프로젝트 폴더나 Git 저장소를 열어 첫 세션을 시작합니다.

## `easyhub` CLI 사용

EasyHub는 데스크톱 앱과 함께 `easyhub` CLI를 제공합니다. Node 22.19 이상(또는 Node 24 이상) 환경에서 전역 설치해 바로 실행할 수 있습니다.

```bash
npm install -g easyhub
easyhub --version
easyhub --help
```

### 대화형 실행과 헤드리스 실행

- **대화형 CLI**: `easyhub` 커맨드로 터미널 세션을 열거나 로컬 데몬·설정을 확인합니다.
- **단일 모델 헤드리스 실행(`easyhubd exec`)**: 개인 메모리, 이전 세션, 스킬, MCP 서버 없이 단일 작업을 비대화형으로 실행합니다.

```bash
easyhubd exec --provider openai-oauth --model gpt-5.6-sol --effort high "실패한 단위 테스트 수정"
```

헤드리스 모드에서는 웹 검색이 기본적으로 꺼져 있으며 필요할 때만 `--web-search` 플래그로 켭니다. 전체 옵션은 `easyhubd exec --help`에서 확인하세요.

## 격리 프로필

기본적으로 EasyHub는 설정, 공급자 인증 정보, 대화 기록, 캐시를 하나의 데이터 디렉터리(macOS/Linux `~/.easyhub`, Windows `%USERPROFILE%\.easyhub`)에 저장합니다. 업무 계정과 개인 계정을 분리하거나 실험용 MCP 구성을 따로 테스트하려면 격리 프로필을 사용하세요.

### `EASYHUB_DATA_DIR`로 프로필 분리

실행 전에 `EASYHUB_DATA_DIR` 환경 변수를 별도 폴더로 지정하면 기본 데이터 폴더에 전혀 영향을 주지 않습니다.

```bash
EASYHUB_DATA_DIR="$HOME/.easyhub-work" easyhub
```

각 프로필 디렉터리는 다음 항목을 독립적으로 유지합니다.

- 공급자 계정, API 키, 할당량 폴백 라우팅 규칙
- 세션 대화 기록, 체크포인트, 메모리 인덱스
- 설치된 스킬, 워크플로우, MCP 서버 목록
- 내장 브라우저 세션 파티션과 로컬 미리보기 상태

### 개발용 격리 데스크톱 실행

소스 코드에서 데스크톱 앱을 개발·검증할 때는 사용 중인 프로필을 건드리지 않도록 전용 격리 러너를 사용하세요.

```bash
npm run dev:isolated --prefix apps/desktop
```

자세한 빌드·개발 환경 구성은 [개발 및 설정 가이드](/reference/development/)를 참고하세요.

## 다음 단계

- [모델, 공급자 및 Google `agy acp`](/ko/user-guide/models-and-providers/)
- [대화, 체크포인트, 분기 및 목표](/ko/user-guide/conversations-and-goals/)
- 영문 문서: [Installation & Setup (English)](/user-guide/installation-and-setup/)
