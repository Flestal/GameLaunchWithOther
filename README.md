# GameLaunchWithOther

스팀 게임을 실행할 때 보조 프로그램을 자동으로 함께 켜고, 게임 종료 시 깔끔하게 같이 닫아주는 도구입니다.

- **숨김 런처 (`runner.exe`, Rust)**: 콘솔(`cmd`) 창이 전혀 뜨지 않는 WinExe 네이티브 바이너리(대기 중 RAM 약 1~3MB, CPU 0% 커널 대기). 일반 `.exe` 보조 프로그램은 스팀 세션 환경 변수를 제거한 채 `explorer.exe` 하위 프로세스로 분리 실행되어, 보조 앱이 남아 있어도 스팀이 "실행 중" 상태에 멈추지 않습니다. *(※ `.bat` 스크립트나 관리자 권한(UAC)이 필요한 앱은 셸 폴백으로 실행되므로 분리가 보장되지 않을 수 있습니다.)*
- **설정기 (`GameLaunchWithOther.exe`, C# WPF)**: 스팀 설치 게임 자동 검색, 보조 프로그램 다중 드래그&드롭(`.exe`, `.lnk` 바로가기 지원), 자체 런처 게임 본게임 프로세스 감시 설정, 스팀 실행 옵션 자동 생성/복사.

> **참고:** 기존 스팀 실행 옵션은 프로필 JSON에 저장되지 않으며, 설정기에서 입력한 옵션이 `%command%` 뒤에 붙어 복사됩니다. 입력값 안에 `%command%`가 이미 포함된 경우 `%command%`의 앞·뒤 위치를 그대로 유지해 합칩니다.

## 폴더 구조

```text
GameLaunchWithOther/
├── assets/         # 앱 아이콘 (app.ico)
├── runner/         # Rust 숨김 런처 소스 (외부 crate 의존성 없음)
├── configurator/   # C# WPF 설정기 소스 (.NET 10 Windows, 단일 실행 파일, 외부 NuGet 없음)
├── dist/           # 빌드 완료된 실행 폴더 (exe 2개만 원하는 폴더로 복사해 사용)
│   ├── runner.exe
│   ├── GameLaunchWithOther.exe
│   └── profiles/   # 게임별 설정 JSON 저장 위치
├── build.ps1       # 일괄 빌드 & dist 패키징 스크립트
└── LICENSE         # MIT License
```

## 사용 방법

1. [Releases](https://github.com/Flestal/GameLaunchWithOther/releases)에서 `GameLaunchWithOther.exe`, `runner.exe` 두 파일만 받아 원하는 폴더에 함께 두고 `GameLaunchWithOther.exe`를 실행합니다. *(※ 설정기 실행에는 .NET 10 Desktop Runtime이 필요합니다.)*
2. **1. 연결할 게임**에서 스팀 설치 게임을 선택하거나 이름을 입력합니다.
3. **2. 동시 실행 프로그램** 영역에 실행할 프로그램(`.exe` 또는 `.lnk` 바로가기)을 여러 개 드래그&드롭합니다.
4. **3. 게임 실행 방식**에서 자체 런처를 사용하는 게임이라면 체크박스를 켜고 본게임 프로세스명을 지정합니다.
   * **런처가 열려 있는 동안 본게임 종료 무시 (기본 켜짐):** 업데이트·캐시 최적화 중 본게임 `.exe`가 잠깐 떴다 꺼지는 런처에 대응합니다. 반대로 본게임 종료 후에도 런처가 트레이나 창에 계속 남는 게임이라면 이 체크를 해제하세요.
5. **저장 (Ctrl+S)**을 누른 뒤, **4. 스팀 실행 옵션 생성** 칸에 기존 실행 옵션(필요 시)을 입력하고 **복사** 버튼을 누릅니다.
6. 스팀 라이브러리 → 게임 우클릭 → **속성 → 일반 → 실행 옵션**에 붙여넣으면 완료됩니다.

## 제거 / 폴더 이동 시 주의사항

`runner.exe`를 삭제하거나 다른 폴더로 옮기기 전에 **반드시 스팀 게임 속성 → 실행 옵션을 먼저 비우거나 새 경로로 수정**하세요. `runner.exe`가 원래 경로에 없으면 스팀에서 해당 게임이 실행되지 않습니다.

## 다시 빌드하기

```powershell
powershell -ExecutionPolicy Bypass -File .\build.ps1
```

## 보안 / 백신 오탐 안내

`runner.exe`는 보조 프로그램이 스팀 프로세스 트리(Job Object)에 묶여 게임 종료 후에도 스팀이 "실행 중" 상태에 머무는 문제를 막기 위해, Win32 `PROC_THREAD_ATTRIBUTE_PARENT_PROCESS` API로 보조 앱의 부모 프로세스를 `explorer.exe`로 지정해 실행합니다. 코드 서명이 없는 배포 바이너리에서 이 API를 사용하면 일부 백신 프로그램이 오탐(False Positive)으로 감지할 수 있습니다. 의심스러운 경우 위 `build.ps1` 스크립트로 소스 코드에서 직접 빌드해 사용하실 수 있습니다.

더 자세한 내부 동작 방식과 예외 사항(동일 `.exe` 다중 실행, 트레이 앱, 다중 게임 공유, 스팀 중지 버튼 등)은 [DETAILS.md](DETAILS.md)를 참고하세요.

## 라이선스

[MIT License](LICENSE)
