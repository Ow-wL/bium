; v0.7 ④ 일회용 VM 테스트용 합성 NSIS 설치 파일(설계 7장 3층). 사용자 PC에 설치하지 않는다.
; 시스템 전체 설치(HKLM 64비트 보기 등록). 설치·제거 모두 창 없이 돈다(SilentInstall/SilentUnInstall).
; NSIS 제거 프로그램은 자기 복사본을 임시 폴더에 만들어 띄우고 곧바로 끝난다. 그 복사본이 실제로 지운다.
; 복사본은 테스트가 신호 파일(C:\bium-vm\nsis\go)을 만들 때까지(최대 60초) 지우지 않는다. 비움이 첫 프로세스만
; 기다리는 셸 실행(HKLM)에서 처음 판정이 "확인 필요"가 되고 다시 확인에서 "제거됨"이 되는 흐름(설계 9장)을
; 러너 속도와 상관없이 매번 같은 순서로 본다.
Unicode true
Name "Bium VM Test NSIS"
OutFile "bium-vm-nsis-setup.exe"
InstallDir "$PROGRAMFILES64\BiumVmNsis"
RequestExecutionLevel admin
SilentInstall silent
SilentUnInstall silent

!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\BiumVmNsis"

Section
  SetRegView 64
  SetOutPath "$INSTDIR"
  File "payload.txt"
  WriteUninstaller "$INSTDIR\uninst.exe"
  WriteRegStr HKLM "${KEY}" "DisplayName" "Bium VM Test NSIS"
  WriteRegStr HKLM "${KEY}" "Publisher" "Bium CI"
  WriteRegStr HKLM "${KEY}" "DisplayVersion" "1.0.0"
  WriteRegStr HKLM "${KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${KEY}" "UninstallString" '"$INSTDIR\uninst.exe"'
SectionEnd

Section "Uninstall"
  SetRegView 64
  StrCpy $0 0
  wait:
    IfFileExists "C:\bium-vm\nsis\go" go
    Sleep 250
    IntOp $0 $0 + 1
    IntCmp $0 240 go wait wait
  go:
  Delete "$INSTDIR\payload.txt"
  Delete "$INSTDIR\uninst.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKLM "${KEY}"
SectionEnd
