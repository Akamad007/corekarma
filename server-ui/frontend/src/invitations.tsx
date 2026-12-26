import { useEffect, useRef, useState, type FormEvent } from "react";
import { createRoot } from "react-dom/client";

const endpoint = "/console/admin/invitations";
const pageSize = 20;
const states = ["pending", "accepted", "expired", "revoked"] as const;
type State = typeof states[number];
type Invitation = { id: string; username: string; expires: string; state: State };
type Issued = { username: string; code: string; expires: string };
type Request = (path: string, method?: "GET" | "POST", body?: { username: string } | Record<string, never>) => Promise<Response>;

function object(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}
function hasExpiry(value: Record<string, unknown>): value is Record<string, unknown> & { expires: string; username: string } {
  return typeof value.expires === "string" && Number.isFinite(Date.parse(value.expires)) && typeof value.username === "string";
}
function invitation(value: unknown): value is Invitation {
  return object(value) && hasExpiry(value) && typeof value.id === "string"
    && /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i.test(value.id)
    && states.some(state => state === value.state);
}
function issued(value: unknown): value is Issued {
  return object(value) && hasExpiry(value) && typeof value.code === "string" && /^[0-9a-f]{64}$/.test(value.code);
}

function Invitations({ request, revision }: { request: Request; revision: number }) {
  const [rows, setRows] = useState<Invitation[] | null>(null);
  const [updating, setUpdating] = useState(true);
  const [listError, setListError] = useState("");
  const [change, refresh] = useState(0);
  const [page, setPage] = useState(0);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const [secret, setSecret] = useState<Issued | null>(null);
  const [confirmation, setConfirmation] = useState<{ row: Invitation; action: "revoke" | "replace" } | null>(null);
  const name = useRef<HTMLInputElement>(null);
  const code = useRef<HTMLInputElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const trigger = useRef<HTMLButtonElement | null>(null);
  const locked = useRef(false);
  const active = useRef(false);

  useEffect(() => {
    active.current = true;
    name.current?.focus();
    return () => { active.current = false; };
  }, []);
  useEffect(() => {
    if (secret) code.current?.focus();
  }, [secret]);
  useEffect(() => {
    if (confirmation) cancel.current?.focus();
  }, [confirmation]);
  useEffect(() => {
    let current = true;
    setUpdating(true);
    setListError("");
    async function load() {
      try {
        const response = await request(endpoint);
        if (!response.ok) throw new Error();
        const result: unknown = await response.json();
        if (!Array.isArray(result) || result.length > 100 || !result.every(invitation)) throw new Error();
        if (current) {
          setRows(result);
          setPage(n => Math.min(n, Math.max(0, Math.ceil(result.length / pageSize) - 1)));
        }
      } catch {
        if (current) setListError("Invitation history could not refresh. Check your connection and try again.");
      } finally {
        if (current) setUpdating(false);
      }
    }
    void load();
    return () => { current = false; };
  }, [request, revision, change]);

  async function mutate(username: string, revokeId?: string) {
    if (locked.current) return;
    locked.current = true;
    setBusy(true);
    setConfirmation(null);
    setSecret(null);
    setMessage("");
    try {
      const response = revokeId
        ? await request(endpoint + "/" + encodeURIComponent(revokeId) + "/revoke", "POST", {})
        : await request(endpoint, "POST", { username });
      if (!active.current) return;
      if (!response.ok) {
        if (response.status === 400 || response.status === 409) {
          setMessage(revokeId ? "Refresh history to check whether this invitation is still pending."
                              : "Check the username and whether an account already exists.");
          return;
        }
        if (response.status === 403) {
          setMessage("Administrator access is required to change invitations.");
          return;
        }
        throw new Error();
      }
      const result: unknown = await response.json();
      if (!active.current) return;
      if (revokeId) {
        if (!object(result) || typeof result.changed !== "boolean") throw new Error();
        setMessage(result.changed ? `Invitation for ${username} revoked.` : "The invitation was already unavailable.");
        name.current?.focus();
      } else {
        if (!issued(result)) throw new Error();
        setSecret(result);
        setPage(0);
      }
      refresh(n => n + 1);
    } catch {
      if (active.current) {
        setMessage("The change could not be confirmed. Refresh history before issuing another code.");
        refresh(n => n + 1);
      }
    } finally {
      locked.current = false;
      if (active.current) setBusy(false);
    }
  }
  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const username = name.current?.value.trim().toLowerCase();
    if (!username || !event.currentTarget.reportValidity()) return;
    const pending = rows?.find(row => row.username === username && row.state === "pending");
    if (pending) {
      trigger.current = event.currentTarget.querySelector("button");
      setConfirmation({ row: pending, action: "replace" });
    } else void mutate(username);
  }

  return <>
    <section className="panel" aria-labelledby="invite-title">
      <h2 id="invite-title">Invite a customer</h2>
      <form id="invite-form" className="actions" onSubmit={submit}>
        <label>Customer username <input id="invite-name" ref={name} required minLength={3} maxLength={96}
          pattern={"[A-Za-z0-9._\\-]{3,96}"} title="Use 3 to 96 letters, numbers, periods, underscores or hyphens."
          autoComplete="off" spellCheck={false} /></label>
        <button type="submit" disabled={busy || confirmation !== null}>Create invitation</button>
      </form>
      <p className="subtle">Share the code privately. It expires in 24 hours and can be used once.</p>
      <div id="invite-once" hidden={!secret}>
        <label>Invitation code <input id="invite-issued-code" ref={code} readOnly value={secret?.code ?? ""} autoComplete="off" /></label>
        <p id="invite-expiry">{secret && `For ${secret.username}. Expires ${new Date(secret.expires).toLocaleString()}.`}</p>
        <button type="button" id="invite-clear" className="secondary" onClick={() => { setSecret(null); name.current?.focus(); }}>Hide code</button>
      </div>
      <p role="status" className="feedback">{message}</p>
    </section>
    <section className="panel" aria-labelledby="invitation-history-title">
      <div className="toolbar">
        <h2 id="invitation-history-title">Invitation history</h2>
        <button type="button" className="secondary" disabled={updating || busy} onClick={() => refresh(n => n + 1)}>Refresh history</button>
      </div>
      {confirmation && <div className="panel" role="group" aria-labelledby="invite-confirm">
        <p id="invite-confirm">{confirmation.action === "revoke" ? "Revoking" : "Replacing"} the code for <strong>{confirmation.row.username}</strong> invalidates the current code.</p>
        <div className="actions">
          <button type="button" ref={cancel} className="secondary" onClick={() => {
            setConfirmation(null);
            requestAnimationFrame(() => { if (active.current) trigger.current?.focus(); });
          }}>Keep current code</button>
          <button type="button" onClick={() => void mutate(confirmation.row.username, confirmation.action === "revoke" ? confirmation.row.id : undefined)}>
            {confirmation.action === "revoke" ? "Revoke invitation" : "Issue replacement"}
          </button>
        </div>
      </div>}
      <p role="status" className="subtle">{listError || (updating ? "Loading invitation history…" :
        rows?.length ? `Showing ${page * pageSize + 1}–${Math.min((page + 1) * pageSize, rows.length)} of ${rows.length}${rows.length === 100 ? " most recent invitations" : ""}.` : "")}</p>
      <div id="invitation-history" className="table-wrap stacked-table" aria-busy={updating}>
        {rows !== null && (rows.length === 0 ? <p>No invitations. Create one to let a customer set a password.</p> :
          <table aria-labelledby="invitation-history-title">
            <thead><tr>{["Username", "Status", "Expires", "Actions"].map(title => <th key={title} scope="col">{title}</th>)}</tr></thead>
            <tbody>{rows.slice(page * pageSize, (page + 1) * pageSize).map(row => <tr key={row.id}>
              <th scope="row">{row.username}</th>
              <td><span className="badge" data-tone={row.state === "accepted" ? "good" : row.state === "revoked" ? "bad" : "neutral"}>{row.state[0]?.toUpperCase()}{row.state.slice(1)}</span></td>
              <td className="invitation-expiry"><time dateTime={row.expires}>{new Date(row.expires).toLocaleString()}</time></td>
              <td className="invitation-actions"><div className="actions">{row.state !== "accepted" && <button type="button" className="secondary" disabled={busy}
                aria-label={`Reissue code for ${row.username}`} onClick={event => {
                  trigger.current = event.currentTarget;
                  if (row.state === "pending") setConfirmation({ row, action: "replace" });
                  else void mutate(row.username);
                }}>Reissue code</button>}
                {row.state === "pending" && <button type="button" className="secondary" disabled={busy}
                  aria-label={`Revoke invitation for ${row.username}`} onClick={event => {
                    trigger.current = event.currentTarget;
                    setConfirmation({ row, action: "revoke" });
                  }}>Revoke</button>}</div></td>
            </tr>)}</tbody>
          </table>)}
      </div>
      {rows && rows.length > pageSize && <div className="actions" aria-label="Invitation pages">
        <button type="button" className="secondary" disabled={page === 0} onClick={() => setPage(n => n - 1)}>Previous invitations</button>
        <button type="button" className="secondary" disabled={(page + 1) * pageSize >= rows.length} onClick={() => setPage(n => n + 1)}>Next invitations</button>
      </div>}
    </section>
  </>;
}

export function mountInvitations(container: HTMLElement, request: Request) {
  const root = createRoot(container);
  let revision = 0;
  const refresh = () => root.render(<Invitations request={request} revision={++revision} />);
  refresh();
  return { refresh, close: () => root.unmount() };
}
