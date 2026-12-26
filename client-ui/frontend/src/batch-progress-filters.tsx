import { useState, type KeyboardEvent } from "react";
import { createRoot } from "react-dom/client";

const labels = {
  queued: "Queued",
  running: "Assigned or running",
  attention: "Needs attention",
  pickup: "Ready to collect",
} as const;
type State = keyof typeof labels;
type Filter = State | "";
type JobStates = Readonly<Record<State, boolean>>;
type Props = { selected: Filter; jobs: readonly JobStates[] | null; select: (filter: Filter) => void };
const states = Object.keys(labels) as State[];

function moveFocus(event: KeyboardEvent<HTMLButtonElement>, index: number) {
  if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
  let next;
  switch (event.key) {
    case "Home": case "PageUp": next = 0; break;
    case "End": case "PageDown": next = states.length - 1; break;
    case "ArrowUp": next = index - 1; break;
    case "ArrowDown": next = index + 1; break;
    case "ArrowLeft": case "ArrowRight": {
      const rtl = getComputedStyle(event.currentTarget).direction === "rtl";
      next = index + ((event.key === "ArrowRight") !== rtl ? 1 : -1);
      break;
    }
    default: return;
  }
  event.preventDefault();
  const buttons = event.currentTarget.parentElement?.querySelectorAll("button");
  buttons?.[(next + states.length) % states.length]?.focus();
}

function ProgressFilters({ selected, jobs, select }: Props) {
  const [tabStop, setTabStop] = useState<State>(selected || "queued");
  const counts = { queued: 0, running: 0, attention: 0, pickup: 0 };
  for (const job of jobs ?? []) {
    for (const state of states) if (job[state]) counts[state]++;
  }
  return (
    <div role="group" className="batch-states" aria-label="Filter batch by progress"
      onBlur={event => {
        if (selected && !event.currentTarget.contains(event.relatedTarget)) setTabStop(selected);
      }}>
      {states.map((state, index) => (
        <button type="button" key={state} data-batch-state={state}
          tabIndex={state === tabStop ? 0 : -1} onFocus={() => setTabStop(state)}
          onKeyDown={event => moveFocus(event, index)}
          onClick={() => select(selected === state ? "" : state)}
          aria-pressed={selected === state}
          aria-label={labels[state] + (jobs ? ", " + counts[state] : ", count unavailable")}>
          <strong>{jobs ? counts[state] : "…"}</strong><span>{labels[state]}</span>
        </button>
      ))}
    </div>
  );
}

export function mountBatchProgressFilters(container: HTMLElement, select: Props["select"]) {
  const root = createRoot(container);
  return (selected: Filter, jobs: Props["jobs"]) => {
    root.render(<ProgressFilters selected={selected} jobs={jobs} select={select} />);
  };
}
