---
title: 모델, 공급자 및 Google agy acp
description: 모델 공급자 연결, Google agy acp 멀티 계정 관리, 자동 할당량 폴백 라우팅 설정을 안내합니다.
sidebar:
  order: 2
---

EasyHub에서는 하나의 워크스페이스 안에서 여러 공급자의 모델을 조합해 쓰고, 계정 한도나 속도 제한에 걸렸을 때 다음 계정이나 모델로 자동 전환할 수 있습니다.

## 지원 공급자

**설정 → 공급자**에서 아래 공급자를 연결할 수 있습니다.

| 공급자 | 인증 방식 | 설명 |
| --- | --- | --- |
| **Anthropic (Claude)** | Claude 계정 OAuth 또는 Anthropic API 키 | 자동·수동 추론 강도 조절을 지원합니다. |
| **OpenAI (ChatGPT / Codex)** | ChatGPT/Codex OAuth 또는 OpenAI API 키 | 작업 성격에 따라 추론 단계를 조절할 수 있습니다. |
| **Google** | **`agy acp`** (CLI 에이전트 브리지) 또는 Gemini API 키 | Google 계정 로그인은 **`agy acp` 전용**으로 연동하며, 비공식 단독 OAuth 브리지는 지원하지 않습니다. |
| **xAI (Grok)** | Grok 계정 OAuth 또는 xAI API 키 | 코딩 및 일반 추론 세션에 사용할 수 있습니다. |
| **Muse Code** | Muse Code 계정 OAuth | 설정 화면에서 바로 OAuth 로그인을 진행합니다. |
| **OpenRouter / DeepSeek / OpenCode Go** | 공급자 API 키 | 외부·오픈웨이트 모델 엔드포인트를 연결합니다. |
| **내장 로컬 공급자** | 로컬 모델 가중치 | NVIDIA GPU가 있는 Windows x64 환경에서 앱 내부에서 모델을 내려받아 실행합니다. |

실험적 OAuth 커넥터는 **설정 → 개발자**에서 기본 비활성화 상태로 유지됩니다.

## Google `agy acp` 연동

EasyHub는 Google 계정을 `agy acp` 커맨드라인 프로토콜 브리지를 통해서만 연결합니다.

1. `agy` CLI를 설치하고 `PATH`에서 실행 가능한지 확인합니다.
2. `agy`의 표준 계정 관리 기능으로 Google 계정을 한 개 이상 로그인합니다.
3. EasyHub에서 **설정 → 공급자 → Google (`agy acp`)**을 열어 공급자를 활성화합니다.
4. 입력창 하단 모델 선택기나 라우팅 규칙에서 원하는 Google 모델을 고릅니다.

토큰 갱신과 계정 격리를 검증된 `agy` 런타임에 위임하므로 별도 비공식 OAuth 흐름 없이 안정적으로 동작합니다.

## 멀티 계정 관리

같은 공급자에 여러 계정을 함께 등록할 수 있습니다(예: 개인 구독 계정 + 팀 API 키, 또는 여러 개의 `agy acp` Google 계정).

- 계정마다 `personal`, `work`, `backup` 같은 레이블을 붙여 두면 사용량 표시와 안내 메시지에 어느 계정이 응답했는지 분명하게 드러납니다.
- 요청 제한과 사용량 지표를 계정별로 따로 추적합니다.
- 프로젝트나 세션 단위로 특정 계정을 고정해 과금·보안 경계를 지킬 수 있습니다.

## 할당량 추적과 자동 폴백

활성 계정이 사용 한도(`QUOTA_EXHAUSTED`), 일시적 속도 제한(`RATE_LIMITED`), 크레딧 소진, 서버 과부하를 만나면 EasyHub는 다음 순서로 처리합니다.

1. 백엔드 오류 코드를 분류하고 공급자가 알려 준 초기화 시각을 기록합니다.
2. **폴백 체인**이 설정되어 있으면 즉시 다음 후보 계정 또는 모델로 전환하고 대화창에 전환 안내를 남깁니다.
3. 대기 시간이 지나 한도가 회복되면 이후 턴에서 다시 기본 모델로 복귀합니다.

### 폴백 체인 구성

1. **설정 → 모델 및 라우팅**을 엽니다.
2. **기본(Primary)** 모델과 계정을 선택합니다.
3. 우선순위대로 **폴백(Fallback)** 항목을 하나 이상 추가합니다(예: 주 구독 계정 → 보조 계정 → API 키 또는 대체 공급자).
4. 짧은 프롬프트로 라우팅 동작과 입력창 하단의 활성 모델 배지를 확인합니다.

## 추론 강도(Reasoning Effort)

작업 난이도에 따라 추론 예산을 자동 조절(**자동**)하거나 수동 단계(`없음`, `최소`, `낮음`, `보통`, `높음`, `매우 높음`, `최대`)로 고정할 수 있습니다. 자세한 분류 기준은 [자동 추론 강도 가이드](/guides/auto-reasoning-effort/)를 확인하세요.

## 관련 문서

- [컨텍스트 효율화](/guides/context-efficiency/)
- [대화, 체크포인트, 분기 및 목표](/ko/user-guide/conversations-and-goals/)
- 영문 문서: [Models, Providers & Google `agy acp` (English)](/user-guide/models-and-providers/)
