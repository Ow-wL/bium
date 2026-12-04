import type { Messages } from "../i18n/locales/ko";

// i18next의 t 함수가 ko.ts의 키만 받도록 타입을 등록한다.
// 없는 키를 쓰면 `npm run build`(tsc)에서 오류가 난다.
declare module "i18next" {
  interface CustomTypeOptions {
    defaultNS: "translation";
    resources: {
      translation: Messages;
    };
  }
}
