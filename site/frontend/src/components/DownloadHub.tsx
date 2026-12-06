import type { OsDownload, OsId } from "../types";

interface DownloadHubProps {
  version: string;
  downloads: OsDownload[];
  selectedOs: OsId;
  onSelectOs: (os: OsId) => void;
  onDownloadClick: () => void;
  t: (text: string) => string;
}

export default function DownloadHub({
  version,
  downloads,
  selectedOs,
  onSelectOs,
  onDownloadClick,
  t,
}: DownloadHubProps) {
  const active = downloads.find((d) => d.id === selectedOs) ?? downloads[0];

  return (
    <section className="sec" id="download">
      <div className="wrap">
        <div className="sec-head">
          <div>
            <p className="sec-kicker">{t("Download")}</p>
            <h2>{t(`Get ConsLab ${version}`)}</h2>
          </div>
          <p>
            {t(
              "Built for Windows, macOS, and Linux — with automatic in-app updates."
            )}
          </p>
        </div>

        <div className="dl-tabs" role="tablist" aria-label="Operating system">
          {downloads.map((d) => (
            <button
              key={d.id}
              type="button"
              role="tab"
              className="dl-tab"
              aria-selected={d.id === active.id}
              onClick={() => onSelectOs(d.id)}
            >
              {d.title}
            </button>
          ))}
        </div>

        <div className="dl-card" role="tabpanel">
          <div>
            <span className="dl-chip">{t(active.chip)}</span>
            <h3>{active.title}</h3>
            <p>{t(active.description)}</p>
          </div>

          <div className="dl-actions">
            {active.actions.map((act) => (
              <a
                key={act.label}
                className={`btn ${act.primary ? "btn-primary" : "btn-surface"}`}
                href={act.href}
                rel="noopener"
                onClick={() => {
                  if (act.is_download) onDownloadClick();
                }}
              >
                {t(act.label)}
              </a>
            ))}
          </div>
        </div>
      </div>
    </section>
  );
}
