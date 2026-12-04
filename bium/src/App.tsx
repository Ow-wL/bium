import { useTranslation } from "react-i18next";
import { LanguageSelect } from "./components/LanguageSelect";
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
        <p className="placeholder">{t("home.comingSoon")}</p>
      </main>
    </div>
  );
}

export default App;
