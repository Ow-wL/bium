import { useState } from "react";
import { useTranslation } from "react-i18next";
import { LanguageSelect } from "./components/LanguageSelect";
import { SettingsSaveNotice } from "./components/SettingsSaveNotice";
import { ThemeSelect } from "./components/ThemeSelect";
import { ScanPanel } from "./features/scan/ScanPanel";
import { UpdateBanner } from "./features/update/UpdateBanner";
import { DeleteLogNotice } from "./features/delete/DeleteLogNotice";
import { ProgramsPanel } from "./features/programs/ProgramsPanel";
import { UninstallLogNotice } from "./features/programs/UninstallLogNotice";
import logoUrl from "./assets/logo.svg";
import "./App.css";

/** 머리글에서 고르는 화면(v0.7 설계 U11). */
type Section = "disk" | "programs";

function App() {
  const { t } = useTranslation();
  const [section, setSection] = useState<Section>("disk");

  return (
    <div className="app">
      <header className="app-header">
        <div className="brand">
          {/* 로고 옆에 앱 이름이 있으므로 그림 자체는 읽지 않게 한다. */}
          <img src={logoUrl} alt="" width={26} height={26} />
          <h1 className="app-name">{t("app.name")}</h1>
          <nav className="segmented app-nav" aria-label={t("nav.label")}>
            {(["disk", "programs"] as const).map((key) => (
              <button
                key={key}
                type="button"
                className={section === key ? "is-active" : undefined}
                aria-current={section === key ? "page" : undefined}
                onClick={() => setSection(key)}
              >
                {t(`nav.${key}`)}
              </button>
            ))}
          </nav>
        </div>
        <div className="header-controls">
          <ThemeSelect />
          <LanguageSelect />
        </div>
      </header>
      <UpdateBanner />
      <DeleteLogNotice />
      <UninstallLogNotice />
      <SettingsSaveNotice />

      <main className="app-main">
        {/* 화면을 바꿔도 스캔 상태가 남도록 두 화면 모두 붙여 두고 감춘다. */}
        <div className="container" hidden={section !== "disk"}>
          <ScanPanel />
        </div>
        <div className="container" hidden={section !== "programs"}>
          <ProgramsPanel active={section === "programs"} />
        </div>
      </main>
    </div>
  );
}

export default App;
