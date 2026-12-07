// 한국어 문구. 키 구조의 기준이다.
// 새 문구는 여기에 먼저 추가하고, en.ts에 같은 키를 추가한다(빠지면 컴파일 오류가 난다).
// 수에 따라 형태가 바뀌는 영어 복수형을 피하려고 "파일 수: 1,234"처럼 이름: 값 형식을 쓴다.
export const ko = {
  app: {
    name: "비움",
    tagline: "PC 저장 공간을 빠르게 파악하고, 안전하게 비우는 디스크 정리 도구",
  },
  common: {
    close: "닫기",
  },
  language: {
    label: "언어",
  },
  theme: {
    label: "테마",
    system: "시스템 설정",
    light: "밝게",
    dark: "어둡게",
  },
  update: {
    available: "새 버전 {{version}}이 나왔습니다.",
    install: "지금 업데이트",
    later: "나중에",
    downloading: "{{version}} 내려받는 중…",
    scanRunning: "스캔이 끝난 뒤에 업데이트할 수 있습니다. 업데이트하면 앱이 잠시 닫힙니다.",
    installing: "서명을 확인하고 설치를 시작합니다. 앱이 잠시 닫혔다가 다시 열립니다.",
    failed: "업데이트하지 못했습니다. 다시 시도하거나 GitHub Releases에서 설치 파일을 받으세요.",
    retry: "다시 시도",
  },
  settings: {
    saveFailed: "설정을 저장하지 못했습니다. 지금 화면에는 적용됐지만, 다음에 실행하면 이전 설정으로 열립니다.",
  },
  scan: {
    pick: "폴더 선택해서 스캔",
    pickTitle: "스캔할 폴더 또는 드라이브 선택",
    cancel: "취소",
    cancelling: "취소하는 중…",
    idleHint: "용량을 확인할 폴더나 드라이브(C:\\ 등)를 선택하세요.",
    running: "스캔 중: {{path}}",
    runningDetached: "스캔이 진행 중입니다. 끝나면 결과가 표시됩니다.",
    filesScanned: "확인한 파일 수: {{n}}",
    progressLabel: "스캔 진행률(어림값)",
    estimatedProgress: "약 {{percent}} · {{size}} / 사용 중 {{total}} (드라이브 사용량 기준 어림값)",
    elapsed: "경과 시간: {{time}}",
    resultTitle: "스캔 결과",
    totalSize: "총 용량",
    fileCount: "파일 수",
    partialCancelled: "중간에 취소되어 일부만 집계한 결과입니다.",
    partialSkipped: "읽지 못한 항목이 {{n}}개 있어 일부만 집계한 결과입니다.",
    logicalSizeNote:
      "용량은 파일 크기의 합계입니다. 실제 디스크 사용량이나 지웠을 때 확보되는 공간과 다를 수 있습니다.",
    errorCode: "오류 코드: {{code}}",
    errors: {
      cancelled: "스캔을 취소했습니다.",
      notFound: "폴더를 찾을 수 없습니다.",
      notADirectory: "폴더가 아닙니다. 폴더나 드라이브를 선택하세요.",
      rootIsLink:
        "다른 위치를 가리키는 링크(심볼릭 링크, 정션) 폴더는 스캔하지 않습니다. 원래 폴더를 선택하세요.",
      rootIsCloudOnly: "이 PC에 내려받아져 있지 않은 클라우드 폴더는 스캔하지 않습니다.",
      accessDenied: "이 폴더에 접근할 권한이 없습니다.",
      alreadyRunning: "이미 스캔 중입니다. 끝나거나 취소한 뒤에 다시 시작하세요.",
      other: "스캔 중 문제가 발생했습니다.",
    },
  },
  list: {
    location: "현재 위치",
    itemCount: "항목 {{n}}개",
    name: "이름",
    size: "크기",
    share: "비율",
    files: "파일 수",
    loading: "불러오는 중…",
    empty: "빈 폴더입니다.",
    emptyIncomplete: "읽은 항목이 없습니다. 이 폴더는 끝까지 읽지 못했습니다.",
    incompleteNotice: "이 폴더에는 끝까지 읽지 못한 부분이 있어, 크기가 실제보다 작게 나올 수 있습니다.",
    badgeIncomplete: "일부만 집계",
    badgeLink: "링크",
    badgeCloud: "클라우드",
    errors: {
      staleScan: "이 스캔 결과는 더 이상 없습니다. 다시 스캔하세요.",
      invalidNode: "항목을 찾을 수 없습니다.",
      other: "목록을 불러오지 못했습니다.",
    },
  },
  viz: {
    loading: "트리맵을 그리는 중…",
    empty: "표시할 용량이 없습니다.",
    restLabel: "작은 항목 {{n}}개",
    ofFolder: "현재 폴더의 {{percent}}",
    ofTotal: "전체의 {{percent}}",
    clickToOpen: "누르면 이 폴더로 들어갑니다",
    clickToSelect: "누르면 선택합니다",
    legend: "색 범례",
    folder: "폴더",
    link: "링크",
    rest: "작은 항목 묶음",
    categories: {
      video: "영상",
      image: "이미지",
      audio: "오디오",
      document: "문서",
      archive: "압축·디스크 이미지",
      program: "프로그램",
      other: "기타 파일",
    },
  },
  selection: {
    label: "선택한 항목",
    current: "현재 폴더",
    reveal: "탐색기에서 위치 보기",
    revealing: "여는 중…",
    errors: {
      notFound: "항목이 사라졌습니다. 다시 스캔하세요.",
      changed: "스캔한 뒤 이 항목이나 상위 폴더가 바뀌어(예: 링크로 바뀜) 열지 않았습니다. 다시 스캔하세요.",
      failed: "파일 탐색기에서 열지 못했습니다.",
    },
  },
  skipped: {
    title: "읽지 못한 항목 ({{n}})",
    prev: "이전",
    next: "다음",
    range: "{{from}}–{{to}} / {{total}}",
    reasons: {
      accessDenied: "접근 거부",
      notFound: "스캔 중 사라짐",
      cloudNotLocal: "클라우드 전용",
      other: "기타 오류",
    },
  },
};

// 모든 언어 파일이 따라야 하는 키 구조. 값은 모두 string이다.
export type Messages = typeof ko;
