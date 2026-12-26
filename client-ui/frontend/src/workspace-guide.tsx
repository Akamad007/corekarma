import { useLayoutEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { checklist, registrationStatus, tour, type Progress } from "./getting-started";

type Options = { start: boolean; navigate: (view: string) => void };

function WorkspaceGuide({ start, navigate, progress }: Options & {progress: Progress}) {
  const [index, setIndex] = useState(start ? 0 : -1);
  const [expanded, setExpanded] = useState<boolean>();
  const title = useRef<HTMLHeadingElement>(null);
  const replay = useRef<HTMLButtonElement>(null);
  const moving = useRef(false);
  const step = tour[index];
  const tasks = checklist(progress);
  const done = tasks.filter(task => task[3]).length;
  const unknown = tasks.some(task => task[3] === undefined);
  const last = index === tour.length - 1;

  function move(next: number) {
    moving.current = true;
    setIndex(next);
  }
  useLayoutEffect(() => {
    if (!moving.current) return;
    moving.current = false;
    (index < 0 ? replay : title).current?.focus();
  }, [index]);

  return <aside className="workspace-guide" aria-label="Getting started">
    {step && <div className="tour-step" onKeyDown={event => {
      if (event.key === "Escape") move(-1);
    }}>
      <div>
        <span className="guide-kicker">Workspace tour · {index + 1} of {tour.length}</span>
        <h2 tabIndex={-1} ref={title}>{step[2]}</h2>
        <p>{step[3]}</p>
      </div>
      <div className="actions">
        <button type="button" onClick={() => move(last ? -1 : index + 1)}>{last ? "Finish tour" : "Next"}</button>
        {index > 0 && <button type="button" className="secondary" onClick={() => move(index - 1)}>Back</button>}
        <button type="button" className="secondary" onClick={() => navigate(step[0])}>Open {step[1]}</button>
        {!last && <button type="button" className="guide-link" onClick={() => move(-1)}>Skip tour</button>}
      </div>
    </div>}
    <div className="guide-bar">
      <h2>Getting started</h2>
      <span className="subtle" role="status">{unknown ? "Progress unconfirmed" : done + " of " + tasks.length + " complete"}</span>
      <div className="actions">
        {!step && <button type="button" className="secondary" ref={replay} onClick={() => move(0)}>Workspace tour</button>}
        <button type="button" className="secondary" aria-controls="client-todos"
          aria-expanded={expanded ?? progress.jobs === 0}
          onClick={() => setExpanded(!(expanded ?? progress.jobs === 0))}>Checklist</button>
      </div>
    </div>
    <div id="client-todos" hidden={!(expanded ?? progress.jobs === 0)}>
      <ol>
        {tasks.map(([name, why, view, complete]) => <li key={view}>
          <span className="guide-status" data-done={complete}>{complete === undefined ? "Unknown" : complete ? "Done" : "To do"}</span>
          <div><button type="button" className="guide-link" onClick={() => navigate(view)}>{name}</button>
          <small>{why}</small></div>
        </li>)}
      </ol>
      <div className="guide-optional">
        <strong>Optional · Earn credits</strong> <span className="subtle">{registrationStatus(progress.activity)}</span>
        <p>To earn 10 credits once, offer approved, online capacity to another active pool member during sharing hours. Enable contribution credits with your operator. One bonus per account and host. Earlier grants exclude another award. Further earnings require accepted jobs for others.</p>
        <button type="button" className="secondary" onClick={() => navigate("provider-setup")}>Set up a provider</button>
      </div>
    </div>
  </aside>;
}

export function mountWorkspaceGuide(container: HTMLElement, options: Options) {
  const root = createRoot(container);
  return (progress: Progress) => root.render(<WorkspaceGuide {...options} progress={progress} />);
}
