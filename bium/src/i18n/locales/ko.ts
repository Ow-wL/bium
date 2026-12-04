// 한국어 문구. 키 구조의 기준이다.
// 새 문구는 여기에 먼저 추가하고, en.ts에 같은 키를 추가한다(빠지면 컴파일 오류가 난다).
export const ko = {
  app: {
    name: "비움",
    tagline: "PC 저장 공간을 빠르게 파악하고, 안전하게 비우는 디스크 정리 도구",
  },
  language: {
    label: "언어",
  },
  home: {
    comingSoon: "폴더 스캔 기능을 준비하고 있습니다.",
  },
};

// 모든 언어 파일이 따라야 하는 키 구조. 값은 모두 string이다.
export type Messages = typeof ko;
