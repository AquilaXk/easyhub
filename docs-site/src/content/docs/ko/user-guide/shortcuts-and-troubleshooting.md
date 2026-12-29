---
title: 단축키 및 문제 해결
description: 데스크톱 키보드 단축키, /doctor 자가 진단, 주요 오류 코드 해결 방법과 지원 채널을 안내합니다.
sidebar:
  order: 7
---

키보드 단축키로 세션과 작업 패널을 빠르게 오가고, 구조화된 오류 코드가 나타날 때는 아래 표를 참고해 원인을 바로 해결하세요.

## 키보드 단축키

macOS에서는 `Ctrl` 대신 `Cmd` (`⌘`)를 사용합니다.

### 입력창 및 대화

| 동작 | macOS | Windows / Linux |
| --- | --- | --- |
| 메시지 전송 | `Enter` | `Enter` |
| 입력창 줄바꿈 | `Shift + Enter` | `Shift + Enter` |
| 새 대화 시작 | `Cmd + N` | `Ctrl + N` |
| 입력창 포커스 | `Cmd + L` | `Ctrl + L` |
| 실행 중인 응답 중지 | `Esc` | `Esc` |
| 이전 프롬프트 불러오기 | `↑` (입력창 첫 줄) | `↑` (입력창 첫 줄) |
| 슬래시 커맨드 팔레트 열기 | `/` | `/` |

### 탐색 및 작업 패널

| 동작 | macOS | Windows / Linux |
| --- | --- | --- |
| 커맨드 팔레트 | `Cmd + K` | `Ctrl + K` |
| 왼쪽 사이드바 열기/닫기 | `Cmd + B` | `Ctrl + B` |
| 하단 터미널 도크 열기/닫기 | ``Cmd + ` `` | ``Ctrl + ` `` |
| 소스 제어 패널로 전환 | `Cmd + Shift + G` | `Ctrl + Shift + G` |
| 선택한 파일 커밋 | `Cmd + Enter` | `Ctrl + Enter` |
| 설정 열기 | `Cmd + ,` | `Ctrl + ,` |

### 승인 및 빠른 선택

| 동작 | 단축키 |
| --- | --- |
| 번호가 붙은 승인 항목 선택 | `1` – `9` |
| 보류 / 프롬프트 닫기 | `Esc` |

## 내장 자가 진단 (`/doctor`)

대화창이나 CLI에서 `/doctor`를 실행하면 다음 항목을 한 번에 점검합니다.

- 현재 Node/런타임 버전 및 네이티브 모듈 상태
- 공급자 로그인 상태(`agy acp` 연결 가능 여부 포함)
- Git, GitHub CLI(`gh`), 언어 서버(LSP) 설치 상태
- MCP 서버 실행 상태와 도구 스키마 토큰 점유량
- 로컬 저장소 권한과 메모리 데이터베이스 상태

## 주요 오류 코드와 해결 방법

EasyHub는 백엔드 오류 코드를 한국어 요약과 권장 조치로 번역해 보여 주며, 원문 진단 로그는 **세부 정보 보기**에 그대로 보관합니다.

| 오류 코드 | 원인 | 권장 조치 |
| --- | --- | --- |
| `ENOSPC` / `EDQUOT` | 디스크 공간 부족 또는 저장소 할당량 초과 | **설정 → 저장소**에서 캐시를 비우거나 디스크 여유 공간을 확보한 뒤 다시 시도하세요. |
| `QUOTA_EXHAUSTED` | 공급자 계정 사용 한도 도달 | 한도 초기화를 기다리거나 **설정 → 모델 및 라우팅**에서 다른 계정·폴백 체인으로 전환하세요. |
| `AUTH_REQUIRED` | 공급자 로그인 만료 또는 미인증 | **설정 → 공급자**에서 다시 로그인하세요(Google `agy acp`는 `agy` CLI에서 로그인). |
| `FORBIDDEN_FORCE_PUSH` | 보호 브랜치 강제 푸시 차단 | 일반 푸시를 사용하거나 기능 브랜치로 전환하세요. |
| `STALE_REF` | 로컬 Git 참조 또는 파일 상태가 오래됨 | 저장소를 새로 고치거나 fetch한 뒤 다시 시도하세요. |
| `APPROVAL_DENIED` | 승인 게이트에서 요청이 거부됨 | 실행 커맨드나 diff를 확인한 뒤 의도한 작업이라면 승인하세요. |
| `USER_INTERACTED` | 사용자가 직접 조작해 자동화가 일시 중지됨 | 에이전트를 다시 실행할 준비가 되면 **재개**를 누르세요. |
| `MCP_SPAWN_FAILED` | MCP 서버 프로세스 시작 실패 | **확장 → MCP 서버**에서 커맨드, 인자, `PATH`를 확인하고 **세부 정보 보기** 로그를 점검하세요. |
| `HWP_ENCRYPTED` | HWP 문서가 암호로 보호됨 | 암호를 해제하거나 암호화되지 않은 사본으로 내보낸 뒤 첨부하세요. |
| `REMOTE_DESKTOP_ONLY` | 호스트 PC 직접 확인이 필요한 설정 | 원격 기기가 아니라 호스트 데스크톱 앱에서 직접 확인하세요. |

## 지원 및 문의

- **공식 문서**: [https://aquilaxk.github.io/easyhub/](https://aquilaxk.github.io/easyhub/)
- **버그 제보 및 기능 제안**: [GitHub Issues](https://github.com/AquilaXk/easyhub/issues)
- **지원 이메일**: [support@aquilaxk.site](mailto:support@aquilaxk.site)

문제를 제보할 때는 EasyHub 버전(`0.2.0`), 운영체제/아키텍처, `/doctor` 결과, 그리고 **세부 정보 보기**의 로그를 함께 적어 주세요(API 키나 토큰은 절대 포함하지 마세요).

## 관련 문서

- [설치 및 초기 설정](/ko/user-guide/installation-and-setup/)
- 영문 문서: [Keyboard Shortcuts & Troubleshooting (English)](/user-guide/shortcuts-and-troubleshooting/)
