import type { Messages } from "./ko";

// 영어 문구. `satisfies Messages`가 ko.ts와 키 구조를 비교해
// 빠진 키나 ko.ts에 없는 키가 있으면 컴파일 오류를 낸다.
export const en = {
  app: {
    name: "Bium",
    tagline: "A disk cleaner that shows what fills your PC and frees space safely",
  },
  language: {
    label: "Language",
  },
  home: {
    comingSoon: "Folder scanning is on the way.",
  },
} satisfies Messages;
