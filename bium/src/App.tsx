import { useTranslation } from "react-i18next";
import { LanguageSelect } from "./components/LanguageSelect";
import { ScanPanel } from "./features/scan/ScanPanel";
import "./App.css";

function App() {
  const { t } = useTranslation();

  return (
    <div className="app">
      <header className="app-header">
        <h1 className="app-name">{t("app.name")}</h1>
        <LanguageSelect />
      </header>

      <main className="app-main">
        <p className="tagline">{t("app.tagline")}</p>
        <ScanPanel />
      </main>
    </div>
  );
}

export default App;
