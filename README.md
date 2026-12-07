# <img src="docs/design/logo/bium-logo.svg" alt="" width="40" align="top"> 비움 (Bium)

PC 저장 공간을 빠르게 파악하고, 안전하게 비우는 Windows 디스크 정리 도구입니다.

A Windows disk cleaner that shows what fills your PC and frees space safely. (English summary at the bottom.)

> 지금은 **v0.3**(읽기 전용)입니다. 폴더를 스캔해 용량을 보여주고 정리할 만한 파일을 찾아 주지만, 파일을 지우는 기능은 아직 없습니다.

![C:\Program Files를 스캔한 결과 화면: 위에는 파일 종류별 색으로 칠한 트리맵, 아래에는 크기순 폴더 목록](docs/images/scan-result.png)

## 할 수 있는 일

- 드라이브나 폴더를 골라 스캔하고, 폴더별 용량과 파일 수를 크기순으로 봅니다.
- 위에는 트리맵(사각형 크기 = 용량), 아래에는 크기순 목록이 함께 나옵니다(v0.2). 트리맵의 칸은 파일 종류(영상, 이미지, 오디오, 문서, 압축·디스크 이미지, 프로그램)별로 색이 다르고, 마우스를 올리면 이름, 크기, 현재 폴더와 전체 대비 비율이 보입니다.
- 트리맵이나 목록에서 폴더를 눌러 안으로 들어가고, 위치 표시줄로 돌아옵니다. 항목이 수십만 개인 폴더도 끊기지 않습니다.
- 트리맵에서 고른 항목은 목록에서도 표시되고(깊은 곳의 파일이면 그 파일을 품은 폴더 행), **탐색기에서 위치 보기**로 Windows 탐색기에서 그 항목을 선택한 채 엽니다(v0.2).
- 스캔 중에는 확인한 파일 수, 경과 시간, (드라이브 전체일 때) 어림 진행률을 보여주고 언제든 취소할 수 있습니다.
- 권한이 없어 읽지 못한 폴더는 건너뛰고, 그 목록과 이유를 따로 보여줍니다. 이런 결과는 "일부만 집계"로 표시합니다.
- 심볼릭 링크·정션은 따라가지 않고, 이 PC에 내려받지 않은 클라우드(OneDrive 등) 파일은 내려받지 않습니다.
- 한국어와 영어를 지원합니다(처음에는 Windows 표시 언어를 따르고, 고른 언어를 기억합니다).
- 테마를 시스템 설정 따르기·밝게·어둡게 중에서 고를 수 있습니다(v0.1.2).
- 결과 화면의 **정리 추천** 탭에서 정리할 만한 파일을 모아 봅니다(v0.3).
  - 임시 폴더(내 임시 폴더, Windows 임시 폴더), 다운로드, 휴지통이 차지하는 용량을 위치별 카드로 보여주고, 폴더(또는 휴지통)를 탐색기에서 엽니다.
  - 목록 세 가지: 스캔 범위에서 가장 큰 파일, 오래 수정되지 않은 파일(6개월·1년·2년·3년 이상, 50 MB 이상), 임시 폴더에서 찾은 큰 파일. 각각 최대 100개를 크기순으로 보여주고, 조건에 맞는 전체 개수와 합계도 함께 알려 줍니다.
  - Windows, Program Files, ProgramData 안의 파일과 시스템 속성 파일에는 주의 표시를 붙입니다. 표시가 없다고 지워도 안전하다는 뜻은 아닙니다.
  - 추천은 목록일 뿐입니다. 아무것도 자동으로 고르거나 지우지 않고, **탐색기에서 위치 보기**로 직접 확인하게 합니다.
- 새 버전이 나오면 앱이 알려 주고, **지금 업데이트**를 누르면 받아서 설치한 뒤 다시 열립니다(v0.1.2부터). 아래 "업데이트와 네트워크"를 참고하세요.

![정리 추천 탭: 위에는 임시 폴더·다운로드·휴지통 용량 카드, 아래에는 C:\Program Files에서 가장 큰 파일 목록과 주의 표시](docs/images/recommend.png)

앞으로의 계획(중복 파일, 휴지통 삭제, 프로그램 제거와 잔여물 정리)은 [docs/SPEC.md](docs/SPEC.md) 3장에 있습니다.

## 설치

1. [Releases](https://github.com/Ow-wL/bium/releases)에서 `Bium_<버전>_x64-setup.exe`를 내려받아 실행합니다.
2. 관리자 권한 없이 현재 사용자 계정에만 설치됩니다(`%LOCALAPPDATA%\Bium`).

요구 사항: Windows 10 이상(64비트). 화면 표시에 쓰는 WebView2 런타임은 Windows 10/11에 대부분 이미 들어 있고, 없으면 설치 중에 내려받습니다.

### Windows 보호 경고(SmartScreen)가 뜨는 이유

이 설치 파일은 코드 서명을 하지 않았습니다. 코드 서명 인증서는 유료이고, 개인 포트폴리오 프로젝트라 사용하지 않았습니다. 그래서 처음 실행할 때 "Windows의 PC 보호" 창이 뜰 수 있습니다.

- 창에서 **추가 정보** → **실행**을 누르면 설치가 진행됩니다.
- 걱정된다면 이 저장소의 소스 코드로 직접 빌드할 수 있습니다(아래 "직접 빌드").

## 업데이트와 네트워크

- 앱은 시작할 때 GitHub Releases의 `latest.json`을 한 번 받아 새 버전이 있는지 확인합니다. 앱의 네트워크 통신은 이 확인과, 사용자가 **지금 업데이트**를 눌렀을 때의 설치 파일 다운로드뿐입니다. 버전·설정·사용 기록 같은 정보는 보내지 않습니다(GitHub 서버에는 일반 웹 요청처럼 IP 주소와 시각이 남습니다).
- 받은 설치 파일은 앱에 들어 있는 공개 키로 서명을 확인한 뒤에만 실행합니다. 낮은 버전으로는 업데이트하지 않습니다.
- 업데이트 설치는 앱 데이터(설정)를 지우지 않습니다.
- v0.1.1 이하에는 이 기능이 없어 v0.1.2는 Releases에서 직접 받아 설치해야 합니다.
- 설정(테마, 언어)은 `%LOCALAPPDATA%\io.github.ow-wl.bium\settings.json`에 저장합니다.

## 제거

Windows 설정 → 앱(또는 제어판의 프로그램 제거)에서 **Bium**을 제거합니다.

- Windows 설정·제어판에서 제거하거나 설치 폴더의 `uninstall.exe`를 직접 실행하면, 제거 화면의 **애플리케이션 데이터 삭제하기**(영어 화면에서는 "Delete the application data")가 미리 체크되어 있습니다. 설치·제거 화면은 Windows 표시 언어에 따라 한국어 또는 영어로 나옵니다. 켜 둔 채 제거하면 설치 폴더, 앱 데이터 폴더(`%LOCALAPPDATA%\io.github.ow-wl.bium`, 있으면 `%APPDATA%\io.github.ow-wl.bium`도), 시작 메뉴 바로가기, 제어판 항목이 모두 사라집니다. 앱 데이터 폴더는 휴지통을 거치지 않고 바로 지워집니다. 남기고 싶으면 체크를 끄면 됩니다.
- 설치 프로그램 안에서 이전 버전을 제거할 때(새 버전 설치의 "설치하기 전에 제거하기", 같은 버전 재설치 화면의 "Bium 제거하기")는 체크가 꺼진 채로 시작해 앱 데이터를 남기는 것이 기본입니다.
- 명령줄로 조용히 제거할 때(`uninstall.exe /S`)는 앱 데이터를 남기고, `/DELETEAPPDATA`를 함께 주면 지웁니다.
- 백그라운드 서비스나 시작 프로그램은 등록하지 않습니다.

## 성능

측정 환경: Windows 11, 16 논리 코어, NVMe SSD, Defender 실시간 보호 켜짐, 일반 사용자 권한, release 빌드.

| 대상 | 항목 수 | 스캔 시간 | 앱 전체 최대 메모리 |
|---|---|---|---|
| C: 드라이브 전체 | 약 245만 개(폴더 41만, 파일 204만) | 약 37 ~ 115초 | 약 600 MiB |

- 시간의 대부분은 Windows가 폴더 목록을 만들어 주는 작업입니다. 그래서 폴더 읽기를 여러 스레드(최대 8개)로 나눴습니다. 같은 시기에 잰 한 스레드 스캔(약 129초)보다 약 3.5배 빨랐습니다(37초).
- 같은 PC에서도 날과 실행에 따라 시간이 3배까지 달라졌습니다(37초, 107초, 114초 등). 원인은 아직 확인하지 못했습니다.
- 메모리는 Private Bytes 합계입니다. 앱 본체(bium.exe)가 약 400 MiB(스캔 결과 포함), 화면을 그리는 WebView2 프로세스들이 약 200 MiB입니다. 스캔 전 대기 상태는 약 175 MiB입니다.
- 측정 방법과 기록은 [docs/PROGRESS.md](docs/PROGRESS.md)의 "성능 측정"에 있습니다.

## 안전 원칙

이 앱은 최종적으로 사용자의 파일을 지우는 도구가 되므로, 처음부터 다음 원칙을 지킵니다([docs/SPEC.md](docs/SPEC.md) 5장).

- v0.1 ~ v0.4는 읽기 전용입니다. 삭제는 v0.5부터이며, 휴지통 이동만 사용합니다.
  (이 원칙은 앱이 사용자의 파일을 정리하는 기능에 대한 것입니다. Bium 자신의 제거 프로그램이 위 "제거"에 적은 자기 폴더를 지우는 것은 별개입니다.)
- 앱 전체를 관리자 권한으로 실행하지 않습니다.
- 화면은 파일 경로가 아니라 항목 ID만 Rust 쪽에 넘깁니다.

## 기술 구성

- [Tauri 2](https://tauri.app/) + Rust: 스캔, 집계, 조회, 설정 저장
- Tauri updater 플러그인: 앱 안 자동 업데이트(서명 확인)
- [windows-sys](https://github.com/microsoft/windows-rs): 드라이브 사용량, 다운로드·임시 폴더 위치(Known Folder API), 휴지통 크기 조회, 탐색기로 폴더 열기. 파일을 바꾸는 API는 쓰지 않는다
- React + TypeScript + Vite: 화면
- [d3-hierarchy](https://github.com/d3/d3-hierarchy): 트리맵 배치(squarify). 그릴 항목은 Rust가 크기순으로 골라 보낸다(지금 폴더의 1% 이상, 두 단계까지)
- react-i18next: 한국어·영어
- 글꼴: [Pretendard](https://github.com/orioncactus/pretendard) 1.3.9(앱에 포함)

구조와 설계 결정의 이유는 [docs/PROGRESS.md](docs/PROGRESS.md)와 [docs/SPEC.md](docs/SPEC.md)의 결정 기록에 정리했습니다.

## 직접 빌드

필요한 것: Node.js(LTS), Rust(stable), [Tauri의 Windows 사전 준비](https://tauri.app/start/prerequisites/)(Microsoft C++ Build Tools, WebView2).

```powershell
cd bium
npm ci
npm run tauri dev      # 개발 모드 실행
npx tauri build --no-sign   # 설치 파일 빌드 (src-tauri/target/release/bundle/nsis/)
```

`--no-sign`은 자동 업데이트용 서명을 건너뜁니다. 서명은 릴리즈 워크플로가 저장소 Secrets의 개인 키로 합니다.

테스트: `bium/src-tauri`에서 `cargo test`. 테스트는 임시 폴더만 만들고 읽습니다.

## 라이선스

[MIT](LICENSE)

앱에 포함한 Pretendard 글꼴은 SIL Open Font License 1.1을 따릅니다. 전문은 [`bium/src-tauri/licenses/Pretendard-OFL.txt`](bium/src-tauri/licenses/Pretendard-OFL.txt)에 있고, 설치 폴더의 `licenses\`에도 함께 설치됩니다.

설치 스크립트 템플릿(`bium/src-tauri/windows/installer.nsi`)은 Tauri의 기본 템플릿을 고친 것이며, 원본의 MIT 라이선스 고지를 [`bium/src-tauri/windows/LICENSE-tauri-MIT`](bium/src-tauri/windows/LICENSE-tauri-MIT)에 함께 둡니다.

## English summary

Bium is a Windows disk cleaner built with Tauri 2, Rust, and React. **v0.3 is read-only**: it scans a drive or folder and shows a treemap colored by file type above a size-sorted folder list, with progress, cancellation, a list of unreadable folders, and Korean/English UI. Click a folder in the treemap or the list to open it, and use **Show in File Explorer** to reveal the selected item. The **Cleanup suggestions** tab (v0.3) shows how much space temp folders, Downloads, and the Recycle Bin take, and lists the largest files, files not modified for a long time, and large files in temp folders, with caution labels for system and program locations. Nothing is selected or deleted automatically. It does not follow symlinks or junctions and does not download cloud-only files.

- Install: download `Bium_<version>_x64-setup.exe` from Releases. It installs per user without admin rights. The installer is not code-signed, so SmartScreen may warn you: choose **More info** → **Run anyway**, or build from source.
- Uninstall: Windows Settings → Apps → Bium. "Delete the application data" is pre-checked when you uninstall from Windows Settings or run `uninstall.exe`, so everything the app created is removed, and the data folder is deleted permanently, not moved to the Recycle Bin (uncheck it to keep your data). Uninstalls started from inside the installer, such as upgrades, keep app data by default.
- Performance: about 37–115 seconds for 2.45 million entries on an NVMe SSD (parallel directory reading with up to 8 threads; timing varies a lot between runs), about 600 MiB peak memory for the whole app.
- License: MIT. The bundled Pretendard font is under the SIL Open Font License 1.1 (`bium/src-tauri/licenses/Pretendard-OFL.txt`, also installed under `licenses\`).
- The installer and uninstaller follow the Windows display language (Korean or English).
- Since v0.1.2: choose System, Light, or Dark theme; the theme and language are saved in `%LOCALAPPDATA%\io.github.ow-wl.bium\settings.json`. On start, Bium checks GitHub Releases for a new version once. It downloads only when you click **Update now**, verifies the update signature, then installs and reopens. These are the app's only network requests.
