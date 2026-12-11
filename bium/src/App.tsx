import { useTranslation } from "react-i18next";
import { LanguageSelect } from "./components/LanguageSelect";
import { SettingsSaveNotice } from "./components/SettingsSaveNotice";
import { ThemeSelect } from "./components/ThemeSelect";
import { ScanPanel } from "./features/scan/ScanPanel";
import { UpdateBanner } from "./features/update/UpdateBanner";
import { DeleteLogNotice } from "./features/delete/DeleteLogNotice";
import logoUrl from "./assets/logo.svg";
import "./App.css";

function App() {
  const { t } = useTranslation();

  return (
    <div className="app">
      <header className="app-header">
        <div className="brand">
          {/* 로고 옆에 앱 이름이 있으므로 그림 자체는 읽지 않게 한다. */}
          <img src={logoUrl} alt="" width={26} height={26} />
          <h1 className="app-name">{t("app.name")}</h1>
        </div>
        <div className="header-controls">
          <ThemeSelect />
          <LanguageSelect />
        </div>
      </header>
      <UpdateBanner />
      <DeleteLogNotice />
      <SettingsSaveNotice />

      <main className="app-main">
        <div className="container">
          <ScanPanel />
        </div>
      </main>
    </div>
  );
}

export default App;
