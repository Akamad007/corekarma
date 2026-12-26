import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";

interface Receipt {
  id: string;
  name: string | null;
  created_at: string | null;
  accepted: number;
  unconfirmed: number;
  needs_changes: number;
  rejected: number;
  conflicts: number;
  withdrawn: number;
  total: number;
}

interface HistoryPage {
  receipts: Receipt[];
  next_before: string | null;
  unavailable: number;
}

export interface HistoryActions {
  list: (params: URLSearchParams, signal: AbortSignal) => Promise<HistoryPage>;
  openReceipt: (id: string) => Promise<boolean>;
  formatDate: (instant: string) => string;
}

function confirmation(row: Receipt) {
  return [
    `${row.accepted} of ${row.total} accepted`,
    row.unconfirmed && `${row.unconfirmed} unconfirmed`,
    row.rejected && `${row.rejected} rejected`,
    row.conflicts && `${row.conflicts} ID ${row.conflicts === 1 ? "conflict" : "conflicts"}`,
    row.withdrawn && `${row.withdrawn} withdrawn`,
    row.needs_changes && `${row.needs_changes} ${row.needs_changes === 1 ? "needs" : "need"} changes`,
  ].filter(Boolean).join(" · ");
}

interface Props {
  actions: HistoryActions;
  container: HTMLElement;
  revision: number;
}

const firstPage: string[] = [];

export function BatchHistory({ actions, container, revision }: Props) {
  const [expanded, setExpanded] = useState(false);
  const [query, setQuery] = useState("");
  const [status, setStatus] = useState("");
  const [cursors, setCursors] = useState(firstPage);
  const [reload, setReload] = useState(0);
  const [result, setResult] = useState<{ key: string; page: HistoryPage }>();
  const [feedback, setFeedback] = useState("");
  const [loading, setLoading] = useState(false);
  const [openError, setOpenError] = useState("");
  const search = useRef<HTMLInputElement>(null);
  const previousQuery = useRef("");
  const receiptRead = useRef(0);

  const params = new URLSearchParams();
  if (query.trim()) params.set("q", query.trim());
  if (status) params.set("status", status);
  const cursor = cursors.at(-1);
  if (cursor) params.set("before", cursor);
  const key = params.toString();
  const page = result?.key === key ? result.page : undefined;

  useEffect(() => {
    if (expanded) search.current?.focus();
  }, [expanded]);

  useEffect(() => {
    if (!expanded) return;
    const controller = new AbortController();
    setLoading(true);
    setOpenError("");
    setFeedback("Checking saved batches…");
    async function fetchPage() {
      try {
        const next = await actions.list(new URLSearchParams(key), controller.signal);
        if (controller.signal.aborted) return;
        setResult({ key, page: next });
        setFeedback(next.unavailable
          ? `${next.unavailable} saved ${next.unavailable === 1 ? "receipt could" : "receipts could"} not be read.`
          : "");
      } catch {
        if (!controller.signal.aborted) {
          setFeedback("Could not refresh batch history. Any visible receipts are from the last check. Check the pool connection and local storage, then refresh.");
        }
      } finally {
        if (!controller.signal.aborted) setLoading(false);
      }
    }
    const delay = query === previousQuery.current ? 0 : 250;
    previousQuery.current = query;
    const timer = window.setTimeout(() => void fetchPage(), delay);
    return () => {
      ++receiptRead.current;
      controller.abort();
      window.clearTimeout(timer);
    };
  }, [expanded, query, key, reload, revision, actions]);

  async function openReceipt(id: string) {
    const version = ++receiptRead.current;
    setOpenError("");
    try {
      if (await actions.openReceipt(id)) return;
    } catch {
      // Reopening is read-only and can safely be retried.
    }
    if (version === receiptRead.current) setOpenError("Could not reopen this receipt. Check the connection and try again.");
  }

  const rows = page?.receipts ?? [];
  return <>
    <button id="batch-history-toggle" className="secondary" type="button" aria-controls="batch-history"
      aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>Batch history</button>
    {createPortal(<section id="batch-history" className="flow-step" hidden={!expanded} aria-labelledby="batch-history-title">
      <div className="heading"><h2 id="batch-history-title">Saved batch receipts</h2>
        <button type="button" className="secondary" id="batch-history-refresh" onClick={() => setReload(n => n + 1)}>
          Refresh history
        </button>
      </div>
      <div className="list-tools">
        <label>Find batch<input ref={search} id="batch-history-search" type="search" maxLength={120}
          placeholder="Name, batch ID, request ID, job ID or schedule ID" value={query}
          onInput={event => { setQuery(event.currentTarget.value); setCursors(firstPage); }} /></label>
        <label>Confirmation status<select id="batch-history-status" value={status}
          onChange={event => { setStatus(event.currentTarget.value); setCursors(firstPage); }}>
          <option value="">All statuses</option><option value="unconfirmed">Unconfirmed</option>
          <option value="needs_changes">Needs attention</option><option value="fully_accepted">All accepted</option>
        </select></label>
      </div>
      <p id="batch-history-feedback" role="status" className="subtle">{openError || feedback}</p>
      <div id="batch-history-rows" className="table-wrap" aria-busy={loading} tabIndex={rows.length ? 0 : undefined}
        role={rows.length ? "region" : undefined} aria-label={rows.length ? "Saved batch receipts" : undefined}>
        {rows.length > 0 ? <table role="table">
          <thead role="rowgroup"><tr role="row">{["Batch", "Submitted", "Confirmation", "Receipt"].map(column =>
            <th role="columnheader" scope="col" key={column}>{column}</th>)}</tr></thead>
          <tbody role="rowgroup">{rows.map(row => {
            const name = row.name || "Untitled batch";
            return <tr role="row" key={row.id}>
              <td role="cell"><div className="batch-job-id"><strong>{name}</strong><code>{row.id}</code></div></td>
              <td role="cell">{row.created_at ? actions.formatDate(row.created_at) : "Date unavailable"}</td>
              <td role="cell">{confirmation(row)}</td>
              <td role="cell"><button type="button" className="secondary" aria-label={`Open receipt for ${name}, batch ${row.id}`}
                onClick={() => void openReceipt(row.id)}>Open receipt</button></td>
            </tr>;
          })}</tbody>
        </table> : page && (status || query.trim() ? "No batches match these filters." : "No saved batches for this account on this client.")}
      </div>
      <nav className="actions" aria-label="Batch history pages">
        <button type="button" id="batch-history-prev" className="secondary" disabled={loading} hidden={!cursors.length}
          onClick={() => setCursors(cursors.slice(0, -1))}>Newer batches</button>
        <button type="button" id="batch-history-next" className="secondary" disabled={loading} hidden={!page?.next_before}
          onClick={() => { if (page?.next_before) setCursors([...cursors, page.next_before]); }}>Older batches</button>
      </nav>
    </section>, container)}
  </>;
}
