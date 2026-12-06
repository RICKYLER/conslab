import type { StatItem } from "../types";

interface HeroProps {
  version: string;
  stats: StatItem[];
  t: (text: string) => string;
}

export default function Hero({ version, stats, t }: HeroProps) {
  return (
    <section className="hero">
      <div className="wrap">
        <div className="hero-head">
          <div className="hero-kicker">
            <span className="hero-kicker-dot" aria-hidden="true" />
            <span>00:00:00:00 · ConsLab {version}</span>
          </div>
          <h1>{t("Precision video editing, built in Rust.")}</h1>
          <p className="hero-lead">
            {t(
              "A track-based timeline, keyframes and envelopes, 380+ built-in effects, OpenFX & VST3 plug-in hosts, and ACES 1.3 color management — engineered for Windows, macOS, and Linux."
            )}
          </p>
          <div className="hero-cta">
            <a className="btn btn-primary" href="#download">
              {t("Download ConsLab")}
            </a>
            <a className="btn btn-surface" href="#tour">
              {t("Explore Tour")}
            </a>
          </div>
        </div>

        <div className="studio-frame">
          <div className="studio-bar">
            <div className="studio-dots" aria-hidden="true">
              <span />
              <span />
              <span />
            </div>
            <span>Untitled.bvproj — ConsLab {version}</span>
            <span>1920×1080 · 29.97p</span>
          </div>
          <img
            src="/assets/img/screen-main.png"
            alt="ConsLab main workspace with track-based timeline, video preview, and master mixer"
            width={1600}
            height={900}
          />
        </div>

        <div className="stats-strip">
          {stats.map((s) => (
            <div className="stat-card" key={s.value}>
              <span className="stat-val">{s.value}</span>
              <span className="stat-lbl">{t(s.label)}</span>
            </div>
          ))}
        </div>
      </div>
    </section>
  );
}
