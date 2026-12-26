import { useEffect, useLayoutEffect, useRef, useState, type FormEvent } from "react";
import { createPortal } from "react-dom";
import { createRoot } from "react-dom/client";

const steps = [
  ["unlock", "Unlock this client"],
  ["details", "Verify your pool and account"],
  ["peer", "Register this client"],
] as const;

type Step = typeof steps[number][0];
type Field = "url" | "ca" | "token" | "provider";
type Focus = Field | "code" | "connection-title" | "check-status";
type Panel = "loading" | "unlock" | "details" | "checking" | "starting_peer" | "retry_peer" | "offline";
type Notice = { text: string; field?: Field };
type Submission = { url: string; ca: string; token: string; provider: string | null };

const titles: Record<Panel, string> = {
  loading: "Checking the local client",
  unlock: "Unlock this client",
  details: "Verify your pool and account",
  checking: "Verifying your account",
  starting_peer: "Registering client",
  retry_peer: "Try connecting again",
  offline: "Cannot reach this client",
};

function isField(value: unknown): value is Field {
  return value === "url" || value === "ca" || value === "token" || value === "provider";
}

function request(path: "/session-ready" | "/unlock-client" | "/setup", body?: Submission | { code: string }, signal?: AbortSignal) {
  const timeout = AbortSignal.timeout(body ? 32_000 : 8_000);
  return fetch(path, {
    method: body ? "POST" : "GET",
    redirect: "error",
    cache: "no-store",
    signal: signal ? AbortSignal.any([timeout, signal]) : timeout,
    headers: { "X-Pool-Session": "1", ...(body && { "Content-Type": "application/json" }) },
    body: body && JSON.stringify(body),
  });
}

function Pairing({ progress }: { progress: HTMLElement }) {
  const [panel, setPanel] = useState<Panel>("loading");
  const [notice, setNotice] = useState<Notice>({ text: "Checking this browser’s session…" });
  const [retry, setRetry] = useState(false);
  const [pending, setPending] = useState(false);
  const [awaitingStatus, setAwaitingStatus] = useState(false);
  const [check, setCheck] = useState(0);
  const [focus, setFocus] = useState<{ id: Focus } | null>(null);
  const details = useRef<HTMLFormElement>(null);
  const providerSettings = useRef<HTMLDetailsElement>(null);

  useLayoutEffect(() => {
    if (!focus) return;
    if (focus.id === "provider" && providerSettings.current) providerSettings.current.open = true;
    document.getElementById(focus.id)?.focus();
  }, [focus]);

  useEffect(() => {
    const controller = new AbortController();
    const started = Date.now();
    let lastPanel: Panel | undefined;
    let delay = 700;
    let timer: number | undefined;
    function show(next: Panel, text: string, target: Focus | null) {
      setAwaitingStatus(false);
      setPanel(next);
      setNotice({ text });
      if (target && lastPanel !== next) setFocus({ id: target });
      lastPanel = next;
    }
    function schedule() {
      if (Date.now() - started >= 150_000) {
        setNotice({ text: "The client is taking longer than expected. Check its status again or open client logs." });
        setRetry(true);
        return;
      }
      timer = window.setTimeout(() => { void readSession(false); }, delay);
      delay = Math.min(4_000, delay * 1.5);
    }
    async function readSession(first: boolean) {
      try {
        const response = await request("/session-ready", undefined, controller.signal);
        if (controller.signal.aborted) return;
        if (response.status === 401) {
          show("unlock", "", "code");
          return;
        }
        if (!response.ok) throw Error();
        const state: unknown = await response.json();
        if (controller.signal.aborted) return;
        if (typeof state !== "object" || state === null) throw Error();
        if ("unlocked" in state && state.unlocked === true) {
          // Change the query so the browser fetches the newly available
          // workspace at the same path. A fragment alone keeps setup open.
          window.location.replace("/?tour=workspace");
          return;
        }
        if (!("phase" in state)) throw Error();
        switch (state.phase) {
          case "details":
            show("details", "", "url");
            return;
          case "retry_peer": {
            const form = details.current;
            const url = form?.elements.namedItem("url");
            const ca = form?.elements.namedItem("ca");
            const target = !(url instanceof HTMLInputElement && url.value) ? "url"
              : ca instanceof HTMLInputElement && ca.files?.length ? "token" : "ca";
            show("retry_peer", "The pool verified your account, but peer registration did not finish. Check your network and pool relay settings, then enter the connection details again.", target);
            return;
          }
          case "checking":
            show("checking", "Checking the pool address, certificate, and account.", "connection-title");
            break;
          case "starting_peer":
            show("starting_peer", "Your account is verified. Waiting for the pool to confirm the peer connection.", "connection-title");
            break;
          default:
            throw Error();
        }
        schedule();
      } catch {
        if (controller.signal.aborted) return;
        if (first) {
          show("offline", "Check that the Docker client is running, then try again.", "connection-title");
          setRetry(true);
        } else {
          setNotice({ text: "The local client stopped responding. Reconnecting…" });
          schedule();
        }
      }
    }
    setRetry(false);
    void readSession(true);
    return () => {
      controller.abort();
      window.clearTimeout(timer);
    };
  }, [check]);

  function issue(text: string, field?: Field) {
    setNotice({ text, field });
    setFocus({ id: field ?? "connection-title" });
  }

  async function unlock(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const field = event.currentTarget.elements.namedItem("code");
    if (!(field instanceof HTMLInputElement) || pending) return;
    const code = field.value.trim();
    field.value = "";
    setPending(true);
    try {
      const result = await request("/unlock-client", { code });
      if (result.ok) {
        setCheck(n => n + 1);
      } else {
        setNotice({ text: result.status === 429 ? "Too many attempts. Restart the client for a new code." : "Unlock failed. Check the code printed in your terminal." });
        setFocus({ id: "code" });
      }
    } catch {
      setNotice({ text: "Cannot reach the local client. Check that it is still running." });
      setFocus({ id: "code" });
    } finally {
      setPending(false);
    }
  }

  async function connect(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (pending || awaitingStatus) return;
    const form = event.currentTarget;
    const data = new FormData(form);
    const ca = data.get("ca");
    const token = String(data.get("token") ?? "").trim();
    const provider = String(data.get("provider") ?? "").trim();
    const url = String(data.get("url") ?? "").trim();
    if (!(ca instanceof File) || !ca.name || ca.size > 32768) return issue("Select one PEM certificate up to 32 KiB.", "ca");
    if (!/^[a-f0-9]{64}$/.test(token)) return issue("Paste the 64-character consumer token from the pool website.", "token");
    if (provider && !/^[a-f0-9]{64}$/i.test(provider)) return issue("Use the 64-character verified provider public key.", "provider");
    const tokenField = form.elements.namedItem("token");
    if (tokenField instanceof HTMLInputElement) tokenField.value = "";
    setPending(true);
    setRetry(false);
    setNotice({ text: "Verifying the pool and your account…" });
    try {
      const result = await request("/setup", { url, ca: await ca.text(), token, provider: provider || null });
      if (result.ok || result.status === 401 || result.status === 409) {
        setAwaitingStatus(true);
        setCheck(n => n + 1);
      } else if (result.status === 400) {
        const rejection: unknown = await result.json();
        if (typeof rejection === "object" && rejection !== null && "error" in rejection && typeof rejection.error === "string") {
          issue(rejection.error, "field" in rejection && isField(rejection.field) ? rejection.field : undefined);
        } else throw Error();
      } else {
        setNotice({ text: "The client could not save the connection. Check local client logs and try again." });
      }
    } catch {
      setAwaitingStatus(true);
      setNotice({ text: "No confirmation received. Check the connection status before trying again." });
      setRetry(true);
      setFocus({ id: "check-status" });
    } finally {
      setPending(false);
    }
  }

  const active: Step | null = panel === "unlock" ? "unlock" : panel === "starting_peer" ? "peer"
    : ["checking", "details", "retry_peer"].includes(panel) ? "details" : null;
  const invalid = (field: Field) => notice.field === field ? { "aria-invalid": true, "aria-errormessage": "message" } as const : {};
  return <>
    {createPortal(steps.map(([step, title]) =>
      <li key={step} id={`step-${step}`} aria-current={active === step ? "step" : undefined}>{title}</li>), progress)}
    <h2 id="connection-title" tabIndex={-1}>{titles[panel]}</h2>
    <p id="message" role="status" aria-live="polite">{notice.text}</p>
    <form id="unlock" hidden={panel !== "unlock"} onSubmit={unlock} aria-busy={pending && panel === "unlock"}>
      <label>Client unlock code<input id="code" name="code" type="password" required autoComplete="off" spellCheck={false} maxLength={64} aria-describedby="unlock-help" /></label>
      <p id="unlock-help" className="subtle">Copy the unlock code from the terminal that started CoreKarma Node.</p>
      <button id="unlock-submit" disabled={pending}>Unlock client</button>
    </form>
    <form id="setup" ref={details} hidden={panel !== "details" && panel !== "retry_peer"} onSubmit={connect} aria-busy={pending && panel !== "unlock"}
      onInput={event => { if (event.target instanceof HTMLInputElement && event.target.name === notice.field) setNotice({ text: "" }); }}>
      <label>Pool server address<input id="url" name="url" type="url" required maxLength={2048} placeholder="https://pool.example.org:9443" aria-describedby="url-help" {...invalid("url")} /></label>
      <p id="url-help" className="subtle">Use the HTTPS address your pool operator provided. The server must be reachable from Docker.</p>
      <label>Pool CA certificate<input id="ca" name="ca" type="file" required accept=".pem,.crt,.cer" aria-describedby="ca-help" {...invalid("ca")} /></label>
      <p id="ca-help" className="subtle">Choose the public PEM certificate from your operator.</p>
      <label>Consumer token<input id="token" name="token" type="password" required autoComplete="off" spellCheck={false} maxLength={64} aria-describedby="token-help" {...invalid("token")} /></label>
      <p id="token-help" className="subtle">
        Sign in to the pool website with your customer password. In <strong>Settings</strong>, select{" "}
        <strong>Submit and manage jobs</strong> and choose <strong>Generate client token</strong>.
        Paste the token here. If you can’t issue one, ask your pool operator for a job token.
        Monitoring tokens cannot pair a desktop.
      </p>
      <details id="provider-settings" ref={providerSettings}><summary>Authorize a provider to read job inputs</summary>
        <label>Verified provider public key<input id="provider" name="provider" maxLength={64} spellCheck={false} aria-describedby="provider-help" {...invalid("provider")} /></label>
        <p id="provider-help" className="subtle">Enter a key only for a provider you trust with these files. Saving a key replaces your local list. Leave it blank to keep the current list.</p>
      </details>
      <button id="connect" disabled={pending || awaitingStatus}>Connect to pool</button>
    </form>
    <button id="check-status" type="button" className="secondary" hidden={!retry} onClick={() => setCheck(n => n + 1)}>Check connection again</button>
  </>;
}

export function mountPairing(container: HTMLElement, progress: HTMLElement) {
  createRoot(container).render(<Pairing progress={progress} />);
}
