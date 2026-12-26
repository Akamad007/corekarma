import { createRoot } from "react-dom/client";
import { useEffect, useRef, useState, type FormEvent } from "react";
import { allow, change, rowAction, type Row, type Table } from "./database-policy";

type Actions = {
  request: (path: string, method?: string, token?: null, body?: unknown) => Promise<Response>;
  navigate: (page: string) => void;
  history: (table: string) => void;
};
type Page = { rows: Row[]; has_more: boolean };
const base = "/console/admin/database";
const recordPath = (table: Table) => base + "/" + encodeURIComponent(table.name);
const shortcuts = [
  ["customers", "Customers", /account|member|token|session|admission|password|oidc/],
  ["capacity", "Fleet", /node|provider|capacity|machine/],
  ["catalog", "Workloads", /catalog|workload|template/],
  ["jobs", "Jobs", /job|task|attempt|schedule|occurrence/],
  ["billing", "Billing", /ledger|credit|payment|wallet|hold|purchase/],
] as const;

function Editor({ table, row, request, exit }: Pick<Actions,"request"> & {
  table: Table; row: Row | null; exit: (result?: string) => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const pending = useRef(false);
  const [busy,setBusy] = useState(false);
  const [error,setError] = useState("");
  const member = table.name === "pool_members";
  const revoke = allow(table,"revoke");
  const token = table.name === "tokens";
  useEffect(() => { dialog.current?.showModal(); }, []);
  function close(result?: string) {
    dialog.current?.close();
    exit(result);
  }

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (pending.current) return;
    let body;
    try {
      body = change(table, new FormData(event.currentTarget), row);
    } catch (e) {
      setError((e as Error).message);
      return;
    }
    pending.current = true;
    setBusy(true);
    setError("");
    const response = await request(recordPath(table), "POST", null, body).catch(() => null);
    if (!dialog.current) return;
    if (response?.status === 204) {
      close(revoke ? "Access revoked." : row ? "Row deleted." : "Row added.");
    } else if (response?.status === 409) {
      close("Conflict. Review the latest rows before trying again.");
    } else if ([400, 403, 404, 422, 429].includes(response?.status ?? 0)) {
      pending.current = false;
      setBusy(false);
      setError(response?.status === 403 ? "Access denied. Check your sign-in and select a regular customer account." :
        response?.status === 429 ? "Too many requests. Wait and try again." :
        "Change rejected. Check the account ID, values and reason.");
    } else {
      close("Change unconfirmed. Check the audit log before trying again.");
    }
  }

  return <dialog id="database-editor" ref={dialog} aria-labelledby="database-editor-title"
    aria-describedby="database-impact"
    onCancel={event => { event.preventDefault(); if (!pending.current) close(); }}>
    <form onSubmit={save} autoComplete="off" aria-busy={busy}>
      <h2 id="database-editor-title">{revoke ? token ? "Revoke client token" : "Revoke browser session"
        : (row ? "Delete " : "Add ") + (member ? "pool membership" : "admission limits")}</h2>
      <p id="database-impact">{revoke ? (token ? "Invalidates this token and signs out all sessions using it."
        : "Signs out this browser session only. Client tokens stay valid.") + " Jobs and nodes continue."
        : member
        ? row ? "Removal stops active exchange attempts in this pool." : "Membership lets this account participate in the pool under its policies."
        : row ? "Deletion restores defaults of 10,000 outstanding tasks and 128 schedules." : "These limits apply to new requests for this account."}</p>
      {row ? <dl>{table.columns.filter(c => c.redacted === false).map(c =>
        <div key={c.name}><dt>{c.name}</dt><dd>{row.values[c.name]}</dd></div>)}</dl> :
        <>
          <label>Account ID<input name={member ? "account" : "tenant"} required placeholder="Account UUID"
            pattern="[a-fA-F0-9]{8}(-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}" /></label>
          {member ? <label>Pool<input name="pool" required maxLength={128} pattern={"[a-z0-9._\\-]+"} />
            <small>Lowercase letters, digits, dots, underscores and hyphens.</small></label> :
            <>
              <label>Outstanding tasks<input name="outstanding_tasks" type="number" required min={1} max={1000000} defaultValue={10000} /></label>
              <label>Schedules<input name="schedules" type="number" required min={1} max={10000} defaultValue={128} /></label>
            </>}
        </>}
      <label>Reason for change<textarea name="reason" required minLength={8} maxLength={240} rows={3} />
        <small>Recorded in the audit log. Use 8 to 240 characters on one line. Keep credentials out.</small></label>
      <div role="alert">{error}</div>
      <div className="actions">
        <button type="button" className="secondary" disabled={busy} onClick={() => close()}>Cancel</button>
        <button type="submit" disabled={busy}>{busy ? "Saving…" : revoke ? "Confirm revocation" : row ? "Confirm deletion" : "Add row"}</button>
      </div>
    </form>
  </dialog>;
}

function Database({ request, navigate, history, refresh }: Actions & { refresh: number }) {
  const [tables,setTables] = useState<Table[]>([]);
  const [selected,select] = useState("");
  const [page,setPage] = useState(1);
  const [data,setData] = useState<Page>();
  const [error,setError] = useState("");
  const [notice,setNotice] = useState("");
  const [editor,edit] = useState<Row | null>();
  const [reload,retry] = useState(0);
  const status = useRef<HTMLParagraphElement>(null);
  const table = tables.find(t => t.name === selected) ?? tables[0];
  const shortcut = shortcuts.find(([, , pattern]) => pattern.test(table?.name ?? ""));
  const visible = table?.columns.filter(c => c.redacted === false) ?? [];
  const hidden = table?.columns.filter(c => c.redacted) ?? [];
  const loading = !data && !error;
  const rowControls = table && (allow(table,"delete") || allow(table,"revoke"));

  useEffect(() => {
    let current = true;
    setError("");
    setData(undefined);
    async function load() {
      const path = table ? recordPath(table) + "?page=" + page : base;
      const response = await request(path);
      if (!response.ok) throw Error();
      const result = await response.json();
      if (!current) return;
      if (table) setData(result);
      else if (result.tables.length) setTables(result.tables);
      else setError("No tables available.");
    }
    load().catch(() => { if (current) setError("Unable to load records. Retry or check your administrator session."); });
    return () => { current = false; };
  }, [table, page, request, refresh, reload]);

  function go(name: string, number: number) {
    setData(undefined);
    setPage(number);
    select(name);
    setNotice("");
  }
  function exit(result?: string) {
    edit(undefined);
    if (result) {
      setData(undefined);
      setNotice(result);
      retry(n => n + 1);
      status.current?.focus();
    }
  }

  return <section className="panel database-browser" aria-label="Database tables">
    <div className="toolbar">
      <label>Table<select id="database-table" value={table?.name ?? ""} disabled={!table}
        onChange={event => go(event.target.value,1)}>
        {tables.map(t => <option key={t.name}>{t.name}</option>)}
      </select></label>
      <div className="actions">
        <button id="database-history" className="secondary" disabled={!table} onClick={() => table && history(table.name)}>Table history</button>
        {table && allow(table,"add") && <button id="database-add" disabled={!data} onClick={() => edit(null)}>Add row</button>}
      </div>
    </div>
    {table && <>
      <div className="db-access">
        <strong>{allow(table,"add") || rowControls ? "Changes require a reason" : "Read only"}</strong>
        {shortcut ? <button className="secondary" onClick={() => navigate(shortcut[0])}>Open {shortcut[1]}</button>
          : <span>Protected records follow server policy.</span>}
      </div>
      {hidden.length > 0 && <details><summary>{hidden.length} redacted columns</summary>
        {hidden.map(c => c.name).join(", ")}</details>}
    </>}
    <p id="database-status" tabIndex={-1} ref={status} role="status">
      {notice} {error || (loading ? "Loading…" : "Page " + page + " · " + data?.rows.length + " rows")}
    </p>
    {error && <button onClick={() => retry(n => n + 1)}>Retry</button>}
    {data && table && <>
      {data.rows.length ? <div className="table-wrap" tabIndex={0} role="region" aria-label={table.name}>
        <table id="database-rows">
          <thead><tr>
            {visible.map(c => <th scope="col" key={c.name}>{c.name}<small>{c.type}</small></th>)}
            {rowControls && <th scope="col">Action</th>}
          </tr></thead>
          <tbody>{data.rows.map((row,i) => {
            const action = rowAction(table,row);
            const label = action === "revoke" ? "Revoke" : "Delete";
            return <tr key={i}>
              {visible.map(c => <td key={c.name}>{row.values[c.name] ?? <em>NULL</em>}</td>)}
              {rowControls && <td>{action ? <button data-db-delete={action === "delete" ? "" : undefined}
                data-db-revoke={action === "revoke" ? "" : undefined} className="secondary"
                aria-label={label + " row " + (i+1)} onClick={() => edit(row)}>{label}</button> : "Read only"}</td>}
            </tr>;
          })}</tbody>
        </table>
      </div> : <p>No rows on this page.</p>}
    </>}
    {table && <div className="pages">
      <button className="secondary" id="database-previous" disabled={loading || page === 1} onClick={() => go(table.name,page-1)}>Previous</button>
      <button className="secondary" id="database-next" disabled={!data?.has_more} onClick={() => go(table.name,page+1)}>Next</button>
    </div>}
    {table && editor !== undefined && <Editor table={table} row={editor} request={request} exit={exit} />}
  </section>;
}

export function mountDatabase(host: HTMLElement, actions: Actions) {
  const root = createRoot(host);
  let revision = 0;
  const refresh = () => root.render(<Database {...actions} refresh={++revision} />);
  refresh();
  return {refresh, close:() => root.unmount()};
}
