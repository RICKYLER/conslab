import type { FeatureItem } from "../types";

interface FeatureBentoProps {
  features: FeatureItem[];
  t: (text: string) => string;
}

export default function FeatureBento({ features, t }: FeatureBentoProps) {
  return (
    <section className="sec" id="features">
      <div className="wrap">
        <div className="sec-head">
          <div>
            <p className="sec-kicker">{t("Capabilities")}</p>
            <h2>{t("Engineered for real post-production")}</h2>
          </div>
          <p>
            {t(
              "No bloated wrappers. Native GPU compositing, sample-accurate audio, and open plug-in standards."
            )}
          </p>
        </div>

        <div className="bento-grid">
          {features.map((feat, idx) => (
            <article
              key={feat.title}
              className={`bento-card${idx === 0 || idx === 3 ? " wide" : ""}`}
            >
              <span className="bento-index">0{idx + 1}</span>
              <h3>{t(feat.title)}</h3>
              <p>{t(feat.description)}</p>
            </article>
          ))}
        </div>
      </div>
    </section>
  );
}
