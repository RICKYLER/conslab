import { useEffect, useState } from "react";
import { apiUrl } from "./api";
import AuthModal from "./components/AuthModal";
import DownloadHub from "./components/DownloadHub";
import FeatureBento from "./components/FeatureBento";
import Hero from "./components/Hero";
import Navbar from "./components/Navbar";
import WorkflowStepper from "./components/WorkflowStepper";
import WorkspaceTour from "./components/WorkspaceTour";
import { FALLBACK_SITE_DATA } from "./data/fallback";
import { applyLiveGitHubReleases, getInitialSiteData, mergeNewerSiteData } from "./data/github";
import { tr } from "./data/i18n";
import type {
  AuthUser,
  DesktopConnectParams,
  LangCode,
  OsId,
  SiteData,
  ThemeMode,
} from "./types";

function detectInitialLang(): LangCode {
  const param = new URLSearchParams(window.location.search).get("lang");
  if (param === "pt-BR" || param === "en") return param;
  try {
    const saved = localStorage.getItem("conslab-lang");
    if (saved === "pt-BR" || saved === "en") return saved;
  } catch {
    // ignore storage errors
  }
  const langs = navigator.languages || [navigator.language || "en"];
  for (const l of langs) {
    if (/^pt/i.test(l)) return "pt-BR";
    if (/^en/i.test(l)) return "en";
  }
  return "en";
}

function detectInitialTheme(): ThemeMode {
  try {
    const saved = localStorage.getItem("conslab-theme");
    if (saved === "light" || saved === "dark") return saved;
  } catch {
    // ignore storage errors
  }
  return "dark";
}

function detectInitialOs(): OsId {
  const ua = navigator.userAgent || "";
  if (/Mac/i.test(ua)) return "macos";
  if (/Linux/i.test(ua)) return "linux";
  return "windows";
}

function detectDesktopConnect(): DesktopConnectParams | null {
  const params = new URLSearchParams(window.location.search);
  if (params.get("connect") !== "1") return null;
  const port = Number(params.get("port"));
  const state = params.get("state") || "";
  if (!Number.isInteger(port) || port < 1024 || port > 65535 || state.length < 8) {
    return null;
  }
  return {
    port,
    state,
    switchAccount: params.get("switch") === "1",
  };
}

export default function App() {
  const [site, setSite] = useState<SiteData>(() => getInitialSiteData(FALLBACK_SITE_DATA));
  const [theme, setTheme] = useState<ThemeMode>(detectInitialTheme);
  const [lang, setLang] = useState<LangCode>(detectInitialLang);
  const [activeTourId, setActiveTourId] = useState<string>(FALLBACK_SITE_DATA.tour[0].id);
  const [activeStageId, setActiveStageId] = useState<string>(FALLBACK_SITE_DATA.workflow[0].id);
  const [selectedOs, setSelectedOs] = useState<OsId>(detectInitialOs);
  const [toastOpen, setToastOpen] = useState(false);
  const [user, setUser] = useState<AuthUser | null>(null);
  const [desktopConnect, setDesktopConnect] = useState<DesktopConnectParams | null>(
    detectDesktopConnect
  );
  const [authOpen, setAuthOpen] = useState<boolean>(() => detectDesktopConnect() !== null);
  const [authMode, setAuthMode] = useState<"login" | "register">("login");

  const t = (text: string) => tr(lang, text);

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    try {
      localStorage.setItem("conslab-theme", theme);
    } catch {
      // ignore
    }
  }, [theme]);

  useEffect(() => {
    document.documentElement.lang = lang;
    try {
      localStorage.setItem("conslab-lang", lang);
    } catch {
      // ignore
    }
  }, [lang]);

  useEffect(() => {
    let cancelled = false;
    (async () => {
      let base = getInitialSiteData(FALLBACK_SITE_DATA);
      try {
        const res = await fetch(apiUrl("/api/site"));
        if (res.ok) {
          const serverData = (await res.json()) as SiteData;
          base = mergeNewerSiteData(base, serverData);
          if (!cancelled) setSite(base);
        }
      } catch {
        // Fallback / cached data already loaded
      }
      try {
        const live = await applyLiveGitHubReleases(base);
        if (!cancelled) setSite(live);
      } catch {
        // Keep base data if GitHub API is unreachable
      }
    })();
    fetch(apiUrl("/api/auth/me"), { credentials: "include" })
      .then((res) => (res.ok ? (res.json() as Promise<{ user?: AuthUser }>) : null))
      .then((data) => {
        if (data?.user && !cancelled) setUser(data.user);
      })
      .catch(() => {
        // Not signed in or backend offline
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    if (!toastOpen) return;
    const timer = window.setTimeout(() => setToastOpen(false), 25000);
    return () => window.clearTimeout(timer);
  }, [toastOpen]);

  async function handleLogout() {
    try {
      await fetch(apiUrl("/api/auth/logout"), {
        method: "POST",
        credentials: "include",
      });
    } catch {
      // ignore network error on logout
    }
    setUser(null);
  }

  return (
    <>
      <a className="skip" href="#main">
        Skip to content
      </a>

      <Navbar
        version={site.version}
        lang={lang}
        theme={theme}
        user={user}
        t={t}
        onLangChange={setLang}
        onToggleTheme={() => setTheme((prev) => (prev === "light" ? "dark" : "light"))}
        onOpenAuth={(mode) => {
          setAuthMode(mode);
          setAuthOpen(true);
        }}
        onLogout={handleLogout}
      />

      <main id="main">
        <Hero version={site.version} stats={site.stats} t={t} />

        <WorkspaceTour
          items={site.tour}
          activeId={activeTourId}
          onSelect={setActiveTourId}
          t={t}
        />

        <FeatureBento features={site.features} t={t} />

        <WorkflowStepper
          stages={site.workflow}
          activeId={activeStageId}
          onSelect={setActiveStageId}
          t={t}
        />

        <DownloadHub
          version={site.version}
          downloads={site.downloads}
          selectedOs={selectedOs}
          onSelectOs={setSelectedOs}
          onDownloadClick={() => setToastOpen(true)}
          t={t}
        />

        <section className="sec" id="news">
          <div className="wrap">
            <div className="sec-head">
              <div>
                <p className="sec-kicker">{t("News")}</p>
                <h2>{t("Latest releases")}</h2>
              </div>
              <p>{t("Every release is built openly from source with verified installers.")}</p>
            </div>

            <div className="release-grid">
              {site.releases.map((rel) => (
                <a className="release-card" key={rel.title} href={rel.url} rel="noopener">
                  <div>
                    <span className="release-date">{rel.date_label}</span>
                    <h3>{t(rel.title)}</h3>
                    <p>{t(rel.summary)}</p>
                  </div>
                </a>
              ))}
            </div>
          </div>
        </section>

        <section className="sec" id="get-started">
          <div className="wrap">
            <div className="support-banner">
              <div>
                <h2>{t("Start editing with ConsLab")}</h2>
                <p>
                  {t(
                    "Download the desktop studio for Windows, macOS, or Linux, or create an account to sync your workspace."
                  )}
                </p>
              </div>
              <div className="dl-actions">
                <a className="btn btn-primary" href="#download">
                  {t("Download ConsLab")}
                </a>
                <button
                  type="button"
                  className="btn btn-surface"
                  onClick={() => {
                    setAuthMode("register");
                    setAuthOpen(true);
                  }}
                >
                  {t("Create Account")}
                </button>
              </div>
            </div>
          </div>
        </section>
      </main>

      <footer className="footer">
        <div className="wrap">
          <div className="footer-grid">
            <div className="footer-brand">
              <a className="brand" href="#top">
                <img src="/assets/img/conslab-logo.svg" alt="" width={26} height={26} />
                <span>ConsLab</span>
              </a>
              <p>
                {t(
                  "A fast, track-based video editor written in Rust with GPU compositing, OFX & VST3 support, and ACES color."
                )}
              </p>
            </div>

            <div className="footer-col">
              <h4>ConsLab</h4>
              <a href="#tour">{t("Tour")}</a>
              <a href="#features">{t("Features")}</a>
              <a href="#workflow">{t("Workflow")}</a>
              <a href="#download">{t("Download")}</a>
              <a href="#news">{t("News")}</a>
            </div>

            <div className="footer-col">
              <h4>{t("Account")}</h4>
              <button
                type="button"
                className="footer-link-btn"
                onClick={() => {
                  setAuthMode("login");
                  setAuthOpen(true);
                }}
              >
                {t("Sign in")}
              </button>
              <button
                type="button"
                className="footer-link-btn"
                onClick={() => {
                  setAuthMode("register");
                  setAuthOpen(true);
                }}
              >
                {t("Register")}
              </button>
            </div>
          </div>

          <div className="footer-bottom">
            <span>© {new Date().getFullYear()} ConsLab. All rights reserved.</span>
            <a className="btn btn-surface btn-small" href="#top">
              {t("Back to top")}
            </a>
          </div>
        </div>
      </footer>

      <div className="dl-toast" id="dl-toast" role="status" hidden={!toastOpen}>
        <img src="/assets/img/conslab-logo.svg" alt="" width={36} height={36} />
        <div className="toast-body">
          <strong>{t("Thanks for downloading ConsLab!")}</strong>
          <p>{t("Your download has started. Run the installer once it finishes.")}</p>
        </div>
        <button
          type="button"
          className="toast-close"
          aria-label="Close"
          onClick={() => setToastOpen(false)}
        >
          <svg viewBox="0 0 24 24" aria-hidden="true">
            <path d="M7 7l10 10M17 7 7 17" />
          </svg>
        </button>
      </div>

      <AuthModal
        open={authOpen}
        initialMode={authMode}
        user={user}
        desktopConnect={desktopConnect}
        onClose={() => {
          setAuthOpen(false);
          setDesktopConnect(null);
        }}
        onAuthenticated={(u) => setUser(u)}
        onLogout={handleLogout}
        onSwitchAccount={() => {
          setDesktopConnect((prev) => (prev ? { ...prev, switchAccount: false } : null));
        }}
      />
    </>
  );
}
