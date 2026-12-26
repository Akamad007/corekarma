import { useState } from "react";
import { createRoot } from "react-dom/client";
import { tourFor, type Scope } from "./guide";

type TourProps = {
  scope: Scope;
  canIssueToken: boolean;
  database: boolean;
  close(): void;
  open(page: string): void;
};

function Tour({ scope, canIssueToken, database, close, open }: TourProps) {
  const [index, setIndex] = useState(0);
  const steps = tourFor(scope, canIssueToken, database);
  const current = steps[index];
  if (!current) return null;
  const [page, label, purpose] = current;
  const last = index === steps.length - 1;
  return <section className="pool-tour" aria-label="Workspace tour" onKeyDown={event => {
    if (event.key === "Escape") close();
  }}>
    <div role="status" aria-atomic="true">
      <p className="tour-step">Workspace tour · {index + 1} of {steps.length}</p>
      <h2>{label}</h2>
      <p>{purpose}</p>
    </div>
    <div className="tour-actions">
      <button className="secondary" onClick={() => open(page)}>Open {label}</button>
      <button className="secondary" onClick={close}>Skip tour</button>
      <button className="secondary" disabled={!index} onClick={() => setIndex(index - 1)}>Back</button>
      <button onClick={() => last ? close() : setIndex(index + 1)}>{last ? "Finish tour" : "Next"}</button>
    </div>
  </section>;
}

export function mountTour(container: HTMLElement, props: TourProps) {
  const root = createRoot(container);
  root.render(<Tour {...props} />);
  return () => root.unmount();
}
