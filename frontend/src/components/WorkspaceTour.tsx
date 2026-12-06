import type { TourItem } from "../types";

interface WorkspaceTourProps {
  items: TourItem[];
  activeId: string;
  onSelect: (id: string) => void;
  t: (text: string) => string;
}

export default function WorkspaceTour({ items, activeId, onSelect, t }: WorkspaceTourProps) {
  const active = items.find((item) => item.id === activeId) ?? items[0];

  return (
    <section className="sec" id="tour">
      <div className="wrap">
        <div className="sec-head">
          <div>
            <p className="sec-kicker">{t("Workspace")}</p>
            <h2>{t("Every tool in one coherent studio")}</h2>
          </div>
          <p>
            {t(
              "Switch panels on the fly — from timeline effects and GLSL transitions to color wheels and multi-bus audio mixing."
            )}
          </p>
        </div>

        <div className="tour-grid">
          <div className="tour-tabs" role="tablist" aria-label="Workspace tour">
            {items.map((item, idx) => (
              <button
                key={item.id}
                type="button"
                role="tab"
                className="tour-tab"
                aria-selected={item.id === active.id}
                onClick={() => onSelect(item.id)}
              >
                <span>{t(item.label)}</span>
                <span className="tour-tab-num">0{idx + 1}</span>
              </button>
            ))}
          </div>

          <div className="tour-stage" role="tabpanel">
            <img src={active.image} alt={active.alt} width={1600} height={900} />
            <div className="tour-caption">{t(active.caption)}</div>
          </div>
        </div>
      </div>
    </section>
  );
}
