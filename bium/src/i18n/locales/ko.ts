// 한국어 문구. 키 구조의 기준이다.
// 새 문구는 여기에 먼저 추가하고, en.ts에 같은 키를 추가한다(빠지면 컴파일 오류가 난다).
// 수에 따라 형태가 바뀌는 영어 복수형을 피하려고 "파일 수: 1,234"처럼 이름: 값 형식을 쓴다.
export const ko = {
  app: {
    name: "비움",
    tagline: "PC 저장 공간을 빠르게 파악하고, 안전하게 비우는 디스크 정리 도구",
  },
  language: {
    label: "언어",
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
};

// 모든 언어 파일이 따라야 하는 키 구조. 값은 모두 string이다.
export type Messages = typeof ko;
