import type { WorkflowStage } from "../types";

interface WorkflowStepperProps {
  stages: WorkflowStage[];
  activeId: string;
  onSelect: (id: string) => void;
  t: (text: string) => string;
}

export default function WorkflowStepper({
  stages,
  activeId,
  onSelect,
  t,
}: WorkflowStepperProps) {
  const active = stages.find((s) => s.id === activeId) ?? stages[0];

  return (
    <section className="sec" id="workflow">
      <div className="wrap">
        <div className="sec-head">
          <div>
            <p className="sec-kicker">{t("Workflow")}</p>
            <h2>{t("From rough cut to final master")}</h2>
          </div>
          <p>
            {t(
              "Four focused stages keep your timeline fast and predictable from ingest to final render."
            )}
          </p>
        </div>

        <div className="wf-steps" role="tablist" aria-label="Workflow stages">
          {stages.map((stage, idx) => (
            <button
              key={stage.id}
              type="button"
              role="tab"
              className="wf-step"
              aria-selected={stage.id === active.id}
              onClick={() => onSelect(stage.id)}
            >
              <span className="wf-step-num">STAGE 0{idx + 1}</span>
              <strong>{t(stage.title)}</strong>
            </button>
          ))}
        </div>

        <div className="wf-panel" role="tabpanel">
          <img src={active.image} alt={active.alt} width={1280} height={720} />
          <div className="wf-copy">
            <h3>{t(active.title)}</h3>
            <p>{t(active.description)}</p>
          </div>
        </div>
      </div>
    </section>
  );
}
