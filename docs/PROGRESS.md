# 진행 상황

> 작업을 마칠 때마다 이 문서를 갱신한다. 마지막 갱신: 2026-12-05

## 현재 상태

- **단계**: v0.1 진행 중. 개발 환경 구축과 빈 앱 실행 확인까지 끝났다(아래 1, 2, 4단계).
- **코드**: `bium/` 하위 폴더에 Tauri 2 + React + TypeScript 기본 템플릿이 있다. 아직 템플릿 화면 그대로다.
- **Git**: 저장소 루트는 `C:\work\RustProject`(문서 + `bium/`)이고 기본 브랜치는 `main`이다. 원격은 공개 저장소 https://github.com/Ow-wL/bium 이다. `docs/ai-engineering-trends.md`는 개인 학습 자료라 `.gitignore`로 제외했다.
- **명세**: `docs/SPEC.md` 초안 v0.2. GPT 교차 검토를 한 차례 반영했다.

## 개발 환경 (2026-12-05 확인)

| 항목 | 상태 |
|---|---|
| Rust | rustup 1.29.3, rustc/cargo 1.100.1, 툴체인 `stable-x86_64-pc-windows-msvc`. winget(`Rustlang.Rustup`)으로 설치 |
| C++ 빌드 도구 (MSVC) | 설치됨 (Visual Studio Community 2022와 2026), Windows SDK 10.0.22621 / 10.0.26100 |
| WebView2 런타임 | 158.0.4370.45 |
| Node.js / npm | v22.15.0 / 11.6.4 |
| Git / GitHub CLI | 2.49.0 / 2.102.0 |
| Tauri | `@tauri-apps/cli`·`@tauri-apps/api` 2.13.0, Rust `tauri` 2.13.0, `create-tauri-app` 4.7.5로 생성 |
| 화면 | React 19, TypeScript 6.0, Vite 8 |

`npx tauri info`에서 모든 필수 항목이 통과했다. `cargo build`(첫 빌드 약 1분 48초), `npm run build`, `npm run tauri dev`(창 표시) 모두 성공했다.

프로젝트 설정 메모:

- 앱 식별자(`identifier`)는 `io.github.ow-wl.bium`이다. 설정 폴더 위치(`%APPDATA%\io.github.ow-wl.bium` 등)가 이 값으로 정해지므로 릴리즈 후에는 바꾸지 않는다.
- `tauri.conf.json`의 `bundle.targets`가 기본값 `"all"`이다(NSIS .exe와 MSI 모두 생성, MSI는 VBSCRIPT 기능 필요). 자동 릴리즈 단계(10번)에서 어떤 설치 형식을 낼지 정한다.
- 템플릿에 들어 있는 `tauri-plugin-opener`는 v0.2의 "파일 탐색기에서 열기"(F-VIZ-6)에 쓸 수 있어 남겨 두었다.

참고: 이 PC에는 Python과 PowerShell 7(`pwsh`)이 없다. 스크립트가 필요하면 Node.js나 Windows PowerShell 5.1을 쓴다.

## 다음 할 일: v0.1 (폴더 스캔 + 크기순 목록 + 자동 릴리즈)

완료 기준: 드라이브를 골라 스캔하면 폴더별 용량이 크기순으로 나오고, 태그 푸시로 .exe가 GitHub Releases에 올라간다. 기능 명세는 `docs/SPEC.md` 4.1(F-SCAN-1 ~ 7)이다.

1. ~~**Rust 설치**~~ 완료 (2026-12-05, winget으로 rustup 설치)
2. ~~**프로젝트 생성**~~ 완료 (2026-12-05, 사용자 결정에 따라 하위 폴더 `bium/`에 생성)
3. ~~**Git 초기화**~~ 완료 (2026-12-05, 루트에 저장소와 `.gitignore` 생성). 첫 커밋은 사용자 요청 시에 한다.
4. ~~**빈 앱 실행 확인**~~ 완료 (2026-12-05, 창 표시 확인, `CLAUDE.md` "명령어" 작성)
5. **다국어 구조**: 화면 문구를 한국어·영어 파일로 분리하는 구조를 먼저 잡는다(F-COM-1).
6. **스캔 로직 (Rust)**: `walkdir`로 폴더를 순회해 폴더별 논리 크기와 파일 수를 계산한다. 링크는 따라가지 않고, 접근 거부 폴더는 건너뛰어 기록한다.
7. **진행 상황과 취소**: 백그라운드 스레드에서 스캔하고, 빈도를 제한한 진행 이벤트를 화면에 보낸다. 취소를 지원한다.
8. **목록 화면**: 폴더를 크기순으로 보여준다. 긴 목록은 보이는 부분만 그린다. 부분 결과 표시를 포함한다.
9. **성능 측정**: 실제 드라이브에서 스캔 시간과 메모리 사용량을 재고, 결과를 README와 `docs/SPEC.md` 6장에 적는다.
10. **자동 릴리즈**: (GitHub 저장소는 2026-12-05에 생성됨) 태그 푸시 시 설치 파일을 빌드해 Releases에 올리는 GitHub Actions를 구성한다.
11. **설치·제거 점검**: 설치 → 실행 → 제거 후 설치 폴더, 설정 폴더, 시작 메뉴, 제어판 항목이 남지 않는지 확인한다(`docs/SPEC.md` 6장).
12. **README**: 소개, 스크린샷, 설치 방법, Windows 보호 경고 안내, 측정한 성능 수치를 적는다.

v0.1에서는 파일을 지우는 코드를 작성하지 않는다.

## 미정 사항

`docs/SPEC.md` 8장에 있다. v0.1을 시작하는 데 필요한 결정은 모두 끝났다. v0.1 시작 시 남아 있던 결정(프로젝트 폴더 구조, Git 저장소 루트, GitHub 공개 시점)도 모두 정했다.

## 작업 기록

| 날짜 | 내용 |
|---|---|
| 2026-12-05 | 아이디어 선정(디스크 용량 분석 + 중복 탐색 + 프로그램 제거). 인터뷰로 컨셉과 기능 명세서 작성, GPT 교차 검토 반영. 삭제 기능을 v0.5로 미룸. 잔여물·레지스트리 삭제를 제한적으로 포함하기로 결정. 앱 이름을 비움(Bium)으로 결정. 개발 환경 확인, 인수인계 문서 작성 |
| 2026-12-05 | 개발 환경 구축: winget으로 Rust 설치(1.100.1), `create-tauri-app`으로 `bium/`에 React + TypeScript 프로젝트 생성, `npm install`, `cargo build`, `npm run tauri dev`로 창 표시 확인. `CLAUDE.md` 명령어 작성. Git 저장소를 프로젝트 루트에 만들고(`main`), 루트 `.gitignore` 추가. 공개 GitHub 저장소 `Ow-wL/bium` 생성, 첫 커밋·푸시. 커밋 메시지 규칙(`타입: 한글 내용`)을 `CLAUDE.md`에 기록 |
