# <img src="docs/design/logo/bium-logo.svg" alt="" width="40" align="top"> 비움 (Bium)

PC 저장 공간을 빠르게 파악하고, 안전하게 비우는 Windows 디스크 정리 도구입니다.

A Windows disk cleaner that shows what fills your PC and frees space safely. (English summary at the bottom.)

> 지금은 **v0.7**입니다. 폴더를 스캔해 용량을 보여주고, 정리할 만한 파일과 중복 파일을 찾고, 고른 파일을 **휴지통으로** 보냅니다(영구 삭제는 하지 않습니다). 중복 파일은 남길 파일을 하나 고르고 나머지를 휴지통으로 보낼 수 있습니다. **설치된 프로그램 목록**을 보고 그 프로그램의 제거 프로그램을 실행할 수 있습니다(제거 뒤 남은 파일 정리는 아직 없습니다). 폴더 삭제는 아직 없습니다.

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

- 결과 화면의 **중복 파일** 탭에서 내용이 완전히 같은 파일을 찾습니다(v0.4). 크기 → 앞부분 해시 → 전체 해시(blake3) 순으로 좁히고, 낭비되는 용량이 큰 묶음부터 보여 줍니다. 최소 크기(기본 1 MB)를 고를 수 있고, 하드 링크는 중복으로 세지 않습니다.
- 고른 파일을 **휴지통으로 보냅니다**(v0.5). 아래 "휴지통으로 보내기"를 참고하세요.
- 중복 묶음에서 **남길 파일을 고르고 나머지를 휴지통으로** 보냅니다(v0.6). 아래 "중복 파일 정리"를 참고하세요.
- 머리글의 **프로그램** 화면에서 설치된 프로그램을 보고, 고른 프로그램의 **제거 프로그램을 실행**합니다(v0.7). 아래 "프로그램 제거"를 참고하세요.

![정리 추천 탭: 위에는 임시 폴더·다운로드·휴지통 용량 카드, 아래에는 C:\Program Files에서 가장 큰 파일 목록과 주의 표시](docs/images/recommend.png)

앞으로의 계획(폴더 삭제, 제거 뒤 잔여물 정리)은 [docs/SPEC.md](docs/SPEC.md) 3장에 있습니다.

## 휴지통으로 보내기 (v0.5)

- 용량 지도 목록의 파일 행과 정리 추천의 세 목록에서 파일을 체크하고 **휴지통으로 보내기**를 누릅니다. 아무것도 미리 체크되어 있지 않고, 전체 선택도 없습니다.
- 확인 창에서 옮길 파일 목록(경로·크기·수정 시각)과 합계를 보여 주고, 확인을 받은 뒤에만 옮깁니다. 진행 중에는 남은 항목을 취소할 수 있고, 끝나면 항목별 결과(옮김, 실패와 이유, 확인 필요)를 보여 줍니다. 옮긴 파일은 다시 스캔하지 않아도 목록과 용량에서 빠집니다.
- **휴지통 이동만** 씁니다. 휴지통으로 보낼 수 없으면 그 파일은 그대로 두고 실패로 알립니다. 영구 삭제로 바꾸지 않습니다.
- **지울 수 없는 것**(체크 상자가 꺼지고 이유가 보입니다):
  - 폴더와 링크(v0.5는 개별 파일만)
  - Windows, Program Files, ProgramData, 다른 사용자의 프로필, 사용자별 프로그램 설치 위치, 휴지통·System Volume Information·부팅·복구 위치, 이 앱의 폴더 안의 파일
  - 동기화 폴더(OneDrive 등) 안의 파일, 이 PC에 내려받지 않은 클라우드 파일, 동기화 폴더인지 확인할 수 없는 파일
  - 로컬 고정 NTFS 드라이브가 아닌 곳(네트워크, USB 같은 이동식, 가상 드라이브, `subst`로 만든 드라이브)
  - 시스템 속성 파일, 하드 링크가 여러 개인 파일, 경로가 260자 이상이거나 경로 중간에 링크·정션이 있는 파일
  - 휴지통 설정상 휴지통을 거치지 않고 바로 지워질 파일(휴지통을 끈 드라이브, 휴지통 최대 크기보다 큰 파일, 관련 정책이 켜진 경우)
- 확인 창을 띄울 때 읽은 파일 상태(파일 ID, 크기, 수정 시각)와 옮기기 직전 상태가 다르면 옮기지 않습니다. 옮긴 뒤에는 휴지통에 들어간 파일이 승인한 파일과 같은지 다시 확인하고, 결과를 확인할 수 없거나 다른 파일이 옮겨졌으면 **확인 필요**로 알리고 남은 항목을 멈춥니다.
- 되살리기: Windows 휴지통에서 **복원**하면 원래 위치로 돌아갑니다(파일 ID도 그대로). 앱은 폴더 변화를 감시하지 않으므로, 복원한 파일은 **다시 스캔해야** 앱의 목록과 용량에 나타납니다. 휴지통을 비우거나 휴지통이 가득 차 Windows가 오래된 항목을 지우면 되살릴 수 없습니다.
- **삭제 기록**: 옮기기 전과 후에 항목마다 한 줄씩 `%LOCALAPPDATA%\io.github.ow-wl.bium\deletions.jsonl`에 남깁니다(이전 기록은 `deletions.1.jsonl` 하나). 앱이 옮기는 중에 꺼지면 다음 시작 때 결과를 모르는 항목을 알려 줍니다. 결과 창의 **삭제 기록 열기**로 찾을 수 있습니다. 앱을 제거할 때 "애플리케이션 데이터 삭제하기"를 켜 두면 함께 지워집니다.

### 남는 위험

여러 겹으로 막지만, 다음은 완전히 막지 못합니다.

1. 옮기기 직전 확인과 실제 이동 사이의 아주 짧은 순간에 다른 프로그램이 파일을 바꿔치기하면 다른 파일이 휴지통으로 갈 수 있습니다. 옮긴 뒤 대조로 잡아 **확인 필요**로 알리고 그 자리에서 멈춥니다(지워지지 않고 휴지통에 있습니다).
2. Windows의 휴지통 API(`ITransferSource::RecycleItem`)가 "휴지통으로 못 보내면 원본을 둔다"는 것은 실험으로 확인한 동작이며 문서로 약속된 것이 아닙니다. 알려진 경우는 미리 막고, 릴리즈마다 일회용 VM에서 실제 휴지통으로 시험하며, 예상 밖 결과는 첫 항목에서 멈춥니다. 그래도 Windows 업데이트로 동작이 바뀌면 멈추기 전 한 항목을 잃을 수 있습니다.
3. 스캔 뒤 크기와 수정 시각까지 같은 다른 파일로 바뀐 경우는 구분하지 못합니다.
4. Windows에 등록하지 않는 동기화·백업 프로그램의 폴더는 알아내지 못합니다.

## 중복 파일 정리 (v0.6)

- 중복 파일 탭에서 묶음을 고르면 파일 목록에 **남김**(하나만 고름)과 **삭제**(체크) 칸이 생깁니다. 아무것도 미리 골라져 있지 않습니다.
  - 남길 파일을 먼저 골라야 체크할 수 있고, 남길 파일은 체크할 수 없습니다. 그래서 한 묶음의 파일을 모두 지우는 선택은 할 수 없습니다. 남길 파일을 바꾸면 체크가 모두 풀립니다.
  - 한 번에 **한 묶음**만 정리합니다. 다른 묶음을 고르면 선택이 사라집니다.
- 남길 파일도 지울 파일과 같은 조건을 통과해야 합니다(휴지통 설정만 빼고). 위 "지울 수 없는 것"에 해당하는 파일(보호 경로, 동기화 폴더, 이동식 드라이브, 하드 링크 등)은 남길 파일로도 고를 수 없습니다. 남길 사본이 동기화나 드라이브 분리로 사라지지 않게 하려는 것입니다.
- 확인 창 맨 위에 남길 파일(경로·크기·수정 시각)을 보여 줍니다. 스캔 뒤 남길 파일이 바뀌었으면 이유를 보이고 아무것도 옮기지 않습니다.
- 실행 직전에 **남길 파일 전체를 다시 읽어** 해시가 묶음의 해시와 같은지 확인합니다. 다르거나 읽을 수 없으면 아무것도 옮기지 않습니다. 확인한 뒤에는 실행이 끝날 때까지 남길 파일을 다른 프로그램이 쓰거나 지울 수 없게 열어 둡니다. 파일을 하나 옮길 때마다 남길 파일이 같은 자리에 그대로 있는지 다시 보고, 아니면 그 자리에서 멈춥니다.
- 지울 파일은 휴지통 보내기와 같은 확인에 더해, 중복을 찾을 때의 파일 ID·변경 시각과 같은지 봅니다.
- 정리가 끝나면 옮긴 파일을 중복 결과에서 빼서 다시 찾지 않아도 됩니다. 결과를 확신할 수 없으면 중복 결과를 지우고 다시 찾으라고 안내합니다.

### 남는 위험 (중복 파일 정리)

1. 남길 파일의 내용 변경과 삭제는 막지만, 남길 파일이 든 **상위 폴더의 이름이 바뀌는 것**은 다음 파일을 옮기기 전에만 알아챕니다. 그 사이 옮겨진 한 파일은 휴지통에 있어 되살릴 수 있습니다. (이 PC와 일회용 VM 모두에서 Windows는 남길 파일을 열어 둔 동안 상위 폴더 이름 바꾸기를 거절했습니다.)
2. 같은 내용인지는 파일의 기본 데이터(내용)를 blake3 해시로만 비교합니다. 대체 데이터 스트림, 속성, 권한은 비교하지 않고, 해시 충돌은 고려하지 않습니다.
3. 지울 파일은 다시 읽지 않고 파일 ID와 변경 시각으로만 그대로인지 봅니다. 변경 시각을 일부러 되돌리는 프로그램이 내용을 바꾸면 알아채지 못합니다. 그 파일도 휴지통으로 가므로 되살릴 수 있습니다.

## 프로그램 제거 (v0.7)

- 머리글에서 **프로그램**으로 바꾸면 Windows에 등록된 프로그램(`Uninstall` 등록 3곳: 64비트·32비트 시스템 전체, 현재 사용자)을 이름·게시자·버전·설치 날짜·크기·등록 위치와 함께 보여 줍니다. 업데이트와 시스템 구성 요소는 뺍니다. 읽기만 합니다.
- **제거**를 누르면 확인 창에 등록된 게시자(서명으로 확인한 값이 아님), 설치 위치, 실행할 명령 전문을 보여 줍니다. 처음 초점은 **취소**입니다.
- 비움은 파일이나 레지스트리를 직접 지우지 않습니다. 그 프로그램이 등록한 **제거 프로그램**을 실행할 뿐이고, 무엇을 지울지는 제거 프로그램이 정합니다.
  - Windows Installer(MSI) 프로그램은 제품이 실제로 설치돼 있는지 확인한 뒤 비움이 만든 `msiexec /x {제품 코드} /norestart`로 실행합니다(등록된 명령을 그대로 쓰지 않습니다).
  - 그 밖의 프로그램은 등록된 제거 명령(`UninstallString`)에서 실행 파일과 인수를 엄격한 규칙으로 나눌 수 있고, 실행 파일이 로컬 드라이브의 일반 `.exe`일 때만 실행합니다. 조용히 제거하는 명령은 쓰지 않습니다.
  - 규칙에 맞지 않으면(대리 실행기, 모호한 경로 등) 실행하지 않고 Windows 설정의 **설치된 앱**을 열어 줍니다.
- 현재 사용자 설치는 비움과 같은 권한으로만 실행하고, 관리자 권한이 필요하다고 하면 설정 화면으로 안내합니다. 시스템 전체 설치는 Windows가 필요할 때 **그 제거 프로그램에만** 관리자 확인(UAC)을 띄웁니다. 비움을 관리자 권한으로 실행했다면 제거를 막습니다. 한 번에 하나만 제거하고, 제거 중에는 앱 업데이트 설치를 미룹니다.
- 실행 직전에 등록 값과 실행 파일이 확인 창을 띄울 때와 같은지 다시 보고, 다르면 실행하지 않습니다. 실행 파일은 확인한 뒤 실행할 때까지 다른 프로그램이 바꾸지 못하게 열어 둡니다.
- 제거 프로그램이 끝나면 결과를 보여 줍니다.
  - **제거됨**: 제거 프로그램(현재 사용자 설치는 그것이 띄운 프로세스까지)이 끝났고, 그 등록이 사라졌습니다. MSI는 종료 코드 0이고 Windows Installer도 설치 안 됨이라고 답해야 합니다.
  - **다시 시작 필요**(MSI 3010·1641), **취소**(MSI 1602, 관리자 확인 거절), **실패**(그 밖의 MSI 오류, 실행하지 못함). 취소·실패는 등록이 나중에 사라져도 "제거됨"으로 바꾸지 않습니다.
  - **확인하지 못함**: 그 밖 모두(등록이 남음, 끝났는지 모름 등). 제거 프로그램 창을 다 마친 뒤 **다시 확인**을 누르면 그때 빠졌던 증거(프로세스가 끝남, 등록이 사라짐)가 생겼을 때만 "제거됨"으로 바꿉니다.
- 실행 전·후를 `%LOCALAPPDATA%\io.github.ow-wl.bium\uninstalls.jsonl`에 기록합니다(등록 값, 실행 파일, 설치 폴더 정보, 결과). 제거 중 앱이 꺼졌으면 다음 시작 때 "확인 필요"로 알립니다.

### 남는 위험 (프로그램 제거)

1. 제거 프로그램은 그 프로그램의 것입니다. 무엇을 지울지(다른 프로그램과 함께 쓰는 파일 포함)는 제거 프로그램이 정하고, 비움은 막거나 되돌리지 못합니다.
2. "제거됨"은 비움이 실행한 제거 프로그램이 끝난 뒤 그 등록이 사라진 것을 본 것입니다. 등록만 지우고 파일을 남기는 제거 프로그램도 "제거됨"이 됩니다. 등록을 남기는 제거 프로그램은 "확인하지 못함"으로 남습니다.
3. 시스템 전체 설치의 제거 프로그램은 첫 프로세스만 기다립니다. 자기 복사본을 띄우고 바로 끝나는 제거 프로그램(NSIS 등)은 처음에 "확인하지 못함"으로 보이고, 다 끝난 뒤 **다시 확인**으로 갱신됩니다(일회용 VM에서 확인한 동작).
4. 확인과 실행 사이에 실행 파일이 바뀌는 틈은 줄였지만, 실행 API가 경로를 받으므로 없앤 것은 아닙니다.
5. 대리 실행기(`rundll32` 등) 차단은 알려진 이름만 거릅니다.
6. 앱 업데이트와 제거가 겹치지 않게 하는 것은 이 창의 보통 화면 흐름에서만 보장됩니다. 겹쳐서 비움이 꺼지더라도 제거 프로그램은 따로 계속 돌고, 다음 시작 때 "확인 필요"로 알립니다.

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

- v0.1 ~ v0.4는 읽기 전용입니다. 삭제는 v0.5부터이며, 휴지통 이동만 사용합니다. 실패해도 영구 삭제로 넘어가지 않습니다.
  (이 원칙은 앱이 사용자의 파일을 정리하는 기능에 대한 것입니다. Bium 자신의 제거 프로그램이 위 "제거"에 적은 자기 폴더를 지우는 것은 별개입니다.)
- 앱 전체를 관리자 권한으로 실행하지 않습니다.
- 화면은 파일 경로가 아니라 항목 ID만 Rust 쪽에 넘깁니다.
- 모든 삭제는 Rust의 단일 함수를 거치고, 그 함수가 보호 경로·드라이브·휴지통 설정·파일 상태를 다시 확인합니다.

## 기술 구성

- [Tauri 2](https://tauri.app/) + Rust: 스캔, 집계, 조회, 설정 저장
- Tauri updater 플러그인: 앱 안 자동 업데이트(서명 확인)
- [windows-sys](https://github.com/microsoft/windows-rs): 드라이브 사용량, 다운로드·임시 폴더 위치(Known Folder API), 휴지통 크기 조회, 탐색기로 폴더 열기, 삭제 전 파일·볼륨·동기화 폴더 확인
- [windows](https://github.com/microsoft/windows-rs): 휴지통 이동(Shell의 `ITransferSource::RecycleItem`)에만 쓴다. 영구 삭제 API는 쓰지 않는다
- [blake3](https://github.com/BLAKE3-team/BLAKE3): 중복 파일의 내용 해시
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

테스트: `bium/src-tauri`에서 `cargo test`. 테스트는 임시 폴더만 만들고 읽으며, 실제 휴지통을 쓰지 않습니다(휴지통 호출은 가짜 단계로 시험). 실제 휴지통과 휴지통 설정을 쓰는 통합 테스트는 GitHub Actions 일회용 VM에서만 돕니다(`.github/workflows/delete-vm.yml`, 릴리즈 전 필수).

## 라이선스

[MIT](LICENSE)

앱에 포함한 Pretendard 글꼴은 SIL Open Font License 1.1을 따릅니다. 전문은 [`bium/src-tauri/licenses/Pretendard-OFL.txt`](bium/src-tauri/licenses/Pretendard-OFL.txt)에 있고, 설치 폴더의 `licenses\`에도 함께 설치됩니다.

설치 스크립트 템플릿(`bium/src-tauri/windows/installer.nsi`)은 Tauri의 기본 템플릿을 고친 것이며, 원본의 MIT 라이선스 고지를 [`bium/src-tauri/windows/LICENSE-tauri-MIT`](bium/src-tauri/windows/LICENSE-tauri-MIT)에 함께 둡니다.

## English summary

Bium is a Windows disk cleaner built with Tauri 2, Rust, and React. **v0.7 adds the installed-programs list and runs a program's own uninstaller; deletion (since v0.5) goes to the Recycle Bin only.** It scans a drive or folder and shows a treemap colored by file type above a size-sorted folder list, with progress, cancellation, a list of unreadable folders, and Korean/English UI. Click a folder in the treemap or the list to open it, and use **Show in File Explorer** to reveal the selected item. The **Cleanup suggestions** tab (v0.3) shows how much space temp folders, Downloads, and the Recycle Bin take, and lists the largest files, files not modified for a long time, and large files in temp folders, with caution labels for system and program locations. Nothing is selected or deleted automatically. It does not follow symlinks or junctions and does not download cloud-only files. The **Duplicate files** tab (v0.4) finds files with identical content (size, then a partial hash, then a full BLAKE3 hash), ignoring hard links.

- Send to Recycle Bin (v0.5): check files in the folder list or the suggestion lists, review them in a confirmation dialog, and Bium moves them to the Recycle Bin with `ITransferSource::RecycleItem`. It never falls back to permanent deletion. Folders, links, system and program locations, sync folders (OneDrive etc.), non-local or removable drives, and files the Recycle Bin settings would delete permanently are blocked with a reason. Each file is rechecked right before the move and verified in the Recycle Bin afterwards; anything unexpected is reported as "needs check" and the batch stops. Files restored from the Recycle Bin reappear in Bium after the next scan (Bium does not watch folders). Every move is logged to `%LOCALAPPDATA%\io.github.ow-wl.bium\deletions.jsonl`. Remaining risks: a file swapped in the instant between the final check and the move can be recycled instead (detected and reported), and the API's keep-the-original-on-failure behavior is observed rather than documented (tested on a disposable VM before every release).
- Uninstall programs (v0.7): the **Programs** view lists entries from the three Windows `Uninstall` registry locations (read-only, without updates and system components). Bium never deletes files or registry keys itself; it runs the program's registered uninstaller after a confirmation dialog that shows the full command. MSI products are uninstalled with Bium's own `msiexec /x {product code} /norestart` after checking the product is installed; other commands run only if the executable and arguments can be split by strict rules and the file is a plain local `.exe`, otherwise Bium opens Windows Settings → Installed apps. Per-user entries run with Bium's own rights (child processes are tracked with a Job Object); machine-wide entries use `ShellExecuteExW`, so UAC appears only for that uninstaller. Bium refuses to uninstall while running elevated, runs one uninstall at a time, and rechecks the registry entry and the executable (held open) right before launching. Results: **Removed** (the uninstaller finished and the registration is gone; for MSI also exit code 0 and not installed), **Restart required**, **Cancelled**, **Failed**, or **Not confirmed** — **Check again** upgrades only when the missing evidence appears. Everything is logged to `uninstalls.jsonl`. Tested on a disposable VM with real MSI and NSIS packages before every release. Remaining risks: the uninstaller decides what it deletes; "Removed" means the registration disappeared, not that every file is gone; machine-wide uninstallers that relaunch a copy of themselves show "Not confirmed" until you check again; the swap window between the final check and the launch is narrowed, not closed.
- Duplicate cleanup (v0.6): in a duplicate group, pick the one file to keep, then check the copies to recycle. One group at a time; nothing is preselected, and the keeper can never be checked. The keeper must pass the same safety rules as a file to delete. Right before the move, Bium re-hashes the whole keeper and compares it with the group hash, holds it open so other programs cannot write or delete it, and checks that it is still in place before each move; any failure stops the batch. Recycled copies are removed from the duplicate results without a new search. Remaining risks: renaming the keeper's parent folder is only caught before the next move (Windows refused it in our tests while the keeper was open), only the main data stream is compared, and the copies to delete are checked by file ID and change time rather than re-read.

- Install: download `Bium_<version>_x64-setup.exe` from Releases. It installs per user without admin rights. The installer is not code-signed, so SmartScreen may warn you: choose **More info** → **Run anyway**, or build from source.
- Uninstall: Windows Settings → Apps → Bium. "Delete the application data" is pre-checked when you uninstall from Windows Settings or run `uninstall.exe`, so everything the app created is removed, and the data folder is deleted permanently, not moved to the Recycle Bin (uncheck it to keep your data). Uninstalls started from inside the installer, such as upgrades, keep app data by default.
- Performance: about 37–115 seconds for 2.45 million entries on an NVMe SSD (parallel directory reading with up to 8 threads; timing varies a lot between runs), about 600 MiB peak memory for the whole app.
- License: MIT. The bundled Pretendard font is under the SIL Open Font License 1.1 (`bium/src-tauri/licenses/Pretendard-OFL.txt`, also installed under `licenses\`).
- The installer and uninstaller follow the Windows display language (Korean or English).
- Since v0.1.2: choose System, Light, or Dark theme; the theme and language are saved in `%LOCALAPPDATA%\io.github.ow-wl.bium\settings.json`. On start, Bium checks GitHub Releases for a new version once. It downloads only when you click **Update now**, verifies the update signature, then installs and reopens. These are the app's only network requests.
