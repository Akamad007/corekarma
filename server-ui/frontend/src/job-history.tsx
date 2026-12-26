import { useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";

const filters = [
  ["", "All jobs"], ["attention", "Needs attention"], ["active", "In progress"],
  ["running", "Assigned or running"], ["queued", "Queued"], ["ready", "Ready to collect"],
  ["pickup", "Awaiting collection"], ["verified", "Has verified results"], ["stop_unconfirmed", "Stop unconfirmed"],
  ["cancelled", "Cancellation recorded"], ["immediate", "Immediate runs"], ["scheduled", "Scheduled runs"],
] as const;
type Filter = typeof filters[number][0];
type Criteria = { search: string; state: Filter; sort: "asc" | "desc" };
type Pages = (string | null)[];
interface Job {
  job: string; template: string; label: string | null; created: string;
  task_count: number | null; task_states: Record<string, number> | null;
  cancelled: boolean; ready_to_collect: number | null;
}
interface Page { jobs: Job[]; next_after: string | null }
interface Props {
  query: URLSearchParams; pages: Pages;
  list: (params: URLSearchParams, signal: AbortSignal) => Promise<Page>;
  remember: (criteria: Criteria, pages: Pages) => void;
  connected: (ok: boolean) => void;
  open: (id: string) => void;
  state: (value: string) => string;
  workload: (kind: string) => string;
  timestamp: (date: string) => string;
  finding: (job: Job) => string;
}

function criteria(search: string, status: string | null, order: string | null): Criteria {
  return { search: search.trim(), state: filters.find(([value, label]) => status === value || status === label)?.[0] ?? "",
    sort: order === "asc" ? "asc" : "desc" };
}

function status(job: Job, state: Props["state"]) {
  const counts = job.task_states ?? {};
  if (counts.termination_unconfirmed) return "Stop unconfirmed";
  if (counts.cancel_requested || (job.cancelled && (counts.leased || counts.started || counts.recovering))) return "Cancellation requested";
  if (counts.awaiting_delivery) {
    if (job.ready_to_collect === null || !Number.isSafeInteger(job.ready_to_collect)) return "Awaiting collection";
    return job.ready_to_collect > 0 ? "Ready to collect" : "Pickup unavailable";
  }
  if (counts.leased || counts.started) return "Assigned or running";
  if (counts.recovering) return state("recovering");
  if (counts.queued) return "Queued";
  if (typeof counts.accepted === "number" && counts.accepted === job.task_count) return "Results verified";
  if (counts.accepted) return "Some results verified";
  if (job.cancelled) return "Canceled";
  return Object.keys(counts).map(state).join(", ") || "Open job for status";
}

function Results({ page, restricted, actions }: { page: Page; restricted: boolean; actions: Props }) {
  return <section className="panel member-section stacked-table job-history-table"><h3>Job history</h3>
    {page.jobs.length === 0 ? <p className="subtle">{restricted ? "No jobs match. Try a different search or filter." : "No jobs have been submitted."}</p>
      : <div className="table-wrap" role="region" aria-label="Job history" tabIndex={0}>
        <table role="table"><thead role="rowgroup"><tr role="row">
          {["Workload", "Status", "Tasks", "Last dispatch finding", "Submitted", "Actions"].map(name =>
            <th key={name} role="columnheader" scope="col">{name}</th>)}
        </tr></thead><tbody role="rowgroup">{page.jobs.map(job => {
          const workload = actions.workload(job.template);
          const counts = Object.entries(job.task_states ?? {});
          return <tr key={job.job} role="row">
            <td role="cell"><div className="job-identity"><bdi className="job-display-name">{job.label || workload}</bdi>
              {job.label && <small className="subtle">{workload}</small>}</div></td>
            <td role="cell"><div className="job-table-state"><strong>{status(job, actions.state)}</strong>
              {counts.length > 1 && <small className="subtle">{counts.map(([key, n]) => n + " " + actions.state(key).toLowerCase()).join(" · ")}</small>}</div></td>
            <td role="cell">{job.task_count == null ? "Task count unavailable" : job.task_count + (job.task_count === 1 ? " task" : " tasks")}</td>
            <td role="cell"><span className="job-history-finding">{actions.finding(job)}</span></td>
            <td role="cell">{actions.timestamp(job.created)}</td>
            <td role="cell"><button className="secondary" type="button" onClick={() => actions.open(job.job)}>View job</button></td>
          </tr>;
        })}</tbody></table></div>}
  </section>;
}

interface Selection { criteria: Criteria; pages: Pages }
function initialSelection({ query, pages }: Props): Selection {
  const direct = query.get("after");
  return { criteria: criteria((query.get("q") ?? "").slice(0, 128), query.get("status"), query.get("sort")),
    pages: direct && /^[0-9a-f-]{36}$/i.test(direct) ? (pages.at(-1) === direct ? [...pages] : [direct]) : [null] };
}

function History(actions: Props) {
  const [initial] = useState(() => initialSelection(actions));
  const [selection, select] = useState(initial);
  const [loaded, setLoaded] = useState<(Selection & { page: Page }) | null>(null);
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState("");
  const [canClear, setCanClear] = useState(Boolean(initial.criteria.search || initial.criteria.state || initial.criteria.sort !== "desc"));
  const search = useRef<HTMLInputElement>(null);
  const filter = useRef<HTMLSelectElement>(null);
  const sort = useRef<HTMLSelectElement>(null);
  const results = useRef<HTMLDivElement>(null);
  const nav = useRef<HTMLElement>(null);
  const moveFocus = useRef(false);

  useEffect(() => {
    const controller = new AbortController();
    const { criteria: selected, pages } = selection;
    const params = new URLSearchParams({ sort: selected.sort });
    if (selected.search) params.set("q", selected.search);
    if (selected.state) params.set("status", selected.state);
    const cursor = pages.at(-1);
    if (cursor) params.set("after", cursor);
    setBusy(true);
    setError("");
    actions.list(params, controller.signal).then(page => {
      if (controller.signal.aborted) return;
      if (moveFocus.current && nav.current?.contains(document.activeElement)) results.current?.focus({ preventScroll: true });
      actions.remember(selected, pages);
      setLoaded({ ...selection, page });
      setBusy(false);
      actions.connected(true);
    }).catch((failure: unknown) => {
      if (controller.signal.aborted) return;
      if (failure && typeof failure === "object" && "status" in failure && (failure.status === 401 || failure.status === 403)) setLoaded(null);
      setError(failure instanceof Error ? failure.message : "Job history is unavailable. Try again.");
      setBusy(false);
      actions.connected(false);
    });
    return () => controller.abort();
  }, [selection, actions]);

  function selections() {
    return criteria(search.current?.value ?? "", filter.current?.value ?? null, sort.current?.value ?? null);
  }
  function updateClear(selected: Criteria) {
    setCanClear(Boolean(selected.search || selected.state || selected.sort !== "desc"));
  }
  function apply() {
    moveFocus.current = false;
    const selected = selections();
    updateClear(selected);
    select({ criteria: selected, pages: [null] });
  }
  function clear() {
    if (!search.current || !filter.current || !sort.current) return;
    search.current.value = filter.current.value = "";
    sort.current.value = "desc";
    apply();
    search.current.focus();
  }
  function turn(pages: Pages) {
    if (busy || !loaded) return;
    moveFocus.current = true;
    select({ criteria: loaded.criteria, pages });
  }
  const restricted = Boolean(loaded?.criteria.search || loaded?.criteria.state);
  const count = loaded?.page.jobs.length ?? 0;
  const feedback = busy ? "Loading jobs…" : error ? error + (loaded ? " Showing the last loaded jobs." : "") :
    restricted ? (count ? `Showing ${count} matching ${count === 1 ? "job" : "jobs"}` : "No matching jobs") : "";
  const asc = loaded?.criteria.sort === "asc";
  return <>
    <form role="search" aria-label="Search account jobs" className="record-context job-history-controls"
      onSubmit={event => { event.preventDefault(); apply(); }}>
      <input type="search" ref={search} aria-label="Search account jobs" placeholder="Job name, workload or ID" maxLength={128}
        defaultValue={initial.criteria.search} onInput={() => updateClear(selections())}/>
      <select ref={filter} aria-label="Filter account jobs" defaultValue={initial.criteria.state} onChange={apply}>
        {filters.map(([value, label]) => <option key={value} value={value}>{label}</option>)}</select>
      <select ref={sort} aria-label="Sort account jobs" defaultValue={initial.criteria.sort} onChange={apply}>
        <option value="desc">Newest first</option><option value="asc">Oldest first</option></select>
      <button className="primary" type="submit">Search jobs</button>
      <button className="secondary" type="button" disabled={!canClear} onClick={clear}>Clear filters</button>
    </form>
    <p className="subtle job-history-feedback" role="status">{feedback}</p>
    <div tabIndex={-1} ref={results} aria-busy={busy}>{loaded && <Results page={loaded.page} restricted={restricted} actions={actions}/>}</div>
    <nav ref={nav} className="pages" aria-label="Job history pages">
      {loaded && loaded.pages.length > 1 ? <button type="button" className="secondary" aria-disabled={busy} onClick={() => turn(loaded.pages.slice(0,-1))}>{asc ? "Older jobs" : "Newer jobs"}</button>
        : loaded?.pages.at(-1) && <button type="button" className="secondary" aria-disabled={busy} onClick={() => turn([null])}>First page</button>}
      {loaded?.page.next_after && <button type="button" className="secondary" aria-disabled={busy} onClick={() => turn([...loaded.pages, loaded.page.next_after])}>{asc ? "Newer jobs" : "Older jobs"}</button>}
      {error && !loaded && <button type="button" className="secondary" onClick={apply}>{selection.pages.at(-1) ? "First page" : "Retry search"}</button>}
    </nav>
  </>;
}

export function mountJobHistory(container: HTMLElement, actions: Props) {
  const root = createRoot(container);
  root.render(<History {...actions}/>);
  return () => root.unmount();
}
