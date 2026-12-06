import { useState } from "react";
import type { AuthUser, LangCode, ThemeMode } from "../types";

interface NavbarProps {
  version: string;
  lang: LangCode;
  theme: ThemeMode;
  user: AuthUser | null;
  t: (text: string) => string;
  onLangChange: (lang: LangCode) => void;
  onToggleTheme: () => void;
  onOpenAuth: (mode: "login" | "register") => void;
  onLogout: () => Promise<void>;
}

export default function Navbar({
  version,
  lang,
  user,
  t,
  onLangChange,
  onToggleTheme,
  onOpenAuth,
  onLogout,
}: NavbarProps) {
  const [menuOpen, setMenuOpen] = useState(false);
  const [langOpen, setLangOpen] = useState(false);

  return (
    <header className="nav" id="top">
      <div className="wrap nav-inner">
        <a className="brand" href="#top" aria-label="ConsLab home">
          <img src="/assets/img/conslab-logo.svg" alt="" width={28} height={28} />
          <span>ConsLab</span>
          <span className="brand-ver">v{version}</span>
        </a>

        <button
          className="menu-toggle icon-btn"
          type="button"
          aria-expanded={menuOpen}
          aria-controls="nav-links"
          aria-label="Menu"
          onClick={() => setMenuOpen((o) => !o)}
        >
          <svg viewBox="0 0 24 24" aria-hidden="true">
            <path d="M4 7h16M4 12h16M4 17h16" />
          </svg>
        </button>

        <nav id="nav-links" className={`nav-links${menuOpen ? " open" : ""}`} aria-label="Main">
          <a href="#tour" onClick={() => setMenuOpen(false)}>
            {t("Tour")}
          </a>
          <a href="#features" onClick={() => setMenuOpen(false)}>
            {t("Features")}
          </a>
          <a href="#workflow" onClick={() => setMenuOpen(false)}>
            {t("Workflow")}
          </a>
          <a href="#download" onClick={() => setMenuOpen(false)}>
            {t("Download")}
          </a>
          <a href="#news" onClick={() => setMenuOpen(false)}>
            {t("News")}
          </a>

          <div className="nav-controls">
            <div className="lang">
              <button
                className="icon-btn"
                type="button"
                aria-haspopup="true"
                aria-expanded={langOpen}
                aria-controls="lang-menu"
                aria-label="Language"
                onClick={() => setLangOpen((o) => !o)}
              >
                <svg viewBox="0 0 24 24" aria-hidden="true">
                  <circle cx="12" cy="12" r="8.5" />
                  <path d="M3.5 12h17M12 3.5c2.5 2.4 3.5 5.2 3.5 8.5s-1 6.1-3.5 8.5c-2.5-2.4-3.5-5.2-3.5-8.5s1-6.1 3.5-8.5Z" />
                </svg>
                <span>{lang === "en" ? "EN" : "PT"}</span>
              </button>
              <ul className="lang-menu" id="lang-menu" role="menu" hidden={!langOpen}>
                <li role="none">
                  <button
                    type="button"
                    role="menuitemradio"
                    aria-checked={lang === "en"}
                    onClick={() => {
                      onLangChange("en");
                      setLangOpen(false);
                    }}
                  >
                    English
                  </button>
                </li>
                <li role="none">
                  <button
                    type="button"
                    role="menuitemradio"
                    aria-checked={lang === "pt-BR"}
                    onClick={() => {
                      onLangChange("pt-BR");
                      setLangOpen(false);
                    }}
                  >
                    Português (Brasil)
                  </button>
                </li>
              </ul>
            </div>

            <button
              className="theme-toggle icon-btn"
              type="button"
              aria-label="Switch between dark and light theme"
              onClick={onToggleTheme}
            >
              <svg className="moon" viewBox="0 0 24 24" aria-hidden="true">
                <path d="M20 14.5A8 8 0 1 1 9.5 4a6.5 6.5 0 0 0 10.5 10.5Z" />
              </svg>
              <svg className="sun" viewBox="0 0 24 24" aria-hidden="true">
                <circle cx="12" cy="12" r="4" />
                <path d="M12 2.5v2M12 19.5v2M2.5 12h2M19.5 12h2M5.3 5.3l1.4 1.4M17.3 17.3l1.4 1.4M5.3 18.7l1.4-1.4M17.3 6.7l1.4-1.4" />
              </svg>
            </button>

            {user ? (
              <div className="nav-account">
                <span className="nav-user-pill" title={user.email}>
                  <span className="nav-user-dot" aria-hidden="true" />
                  {user.name}
                </span>
                <button type="button" className="btn btn-surface btn-small" onClick={onLogout}>
                  Log out
                </button>
              </div>
            ) : (
              <div className="nav-account">
                <button
                  type="button"
                  className="btn btn-surface btn-small"
                  onClick={() => onOpenAuth("login")}
                >
                  Sign in
                </button>
                <button
                  type="button"
                  className="btn btn-primary btn-small"
                  onClick={() => onOpenAuth("register")}
                >
                  Register
                </button>
              </div>
            )}
          </div>
        </nav>
      </div>
    </header>
  );
}
