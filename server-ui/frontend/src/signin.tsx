import { useLayoutEffect, useRef, useState, type FormEvent } from "react";
import { createRoot } from "react-dom/client";

type Mode = "password" | "token" | "signup" | "invite";
type Authentication =
  | { mode: "password" | "signup"; username: string; password: string }
  | { mode: "invite"; username: string; password: string; invitation: string }
  | { mode: "token"; method: "api" | "oidc"; token: string };

type EntryState = {
  admin: boolean;
  signup: boolean;
  feedback: string;
  handoff: string;
  reset: number;
};

type Actions = {
  authenticate: (credentials: Authentication) => Promise<void>;
  openSession: () => Promise<void>;
};

const modes = {
  password: { option: "Password", title: "Sign in", description: "Use the credentials for this pool.", form: "password-login", action: "Sign in" },
  token: { option: "Access token", title: "Sign in with a token", description: "Use a scoped token issued for this pool.", form: "login", action: "Sign in" },
  signup: { option: "Create account", title: "Create your account", description: "Create a customer account on this pool.", form: "signup", action: "Create account" },
  invite: { option: "Accept invite", title: "Accept your invitation", description: "Enter the details shared by your pool operator.", form: "accept-invitation", action: "Accept invitation" },
} satisfies Record<Mode, { option: string; title: string; description: string; form: string; action: string }>;

function Credentials({ mode, pending }: { mode: Mode; pending: boolean }) {
  if (mode === "token") {
    return <>
      <label htmlFor="method">Credential type</label>
      <select id="method" name="method" disabled={pending}>
        <option value="api">Pool API token</option>
        <option value="oidc">Identity provider access token</option>
      </select>
      <label htmlFor="secret">Access token</label>
      <input id="secret" name="token" type="password" required maxLength={16384} spellCheck={false}
        autoComplete="off" readOnly={pending} data-auth-secret />
    </>;
  }
  const usernameId = { password: "username", signup: "new-username", invite: "invite-user" }[mode];
  const passwordId = { password: "password", signup: "new-password", invite: "invite-password" }[mode];
  return <>
    <label htmlFor={usernameId}>{mode === "invite" ? "Invited username" : "Username"}</label>
    <input id={usernameId} name="username" required minLength={mode === "signup" ? 3 : undefined}
      maxLength={128} autoCapitalize="none" spellCheck={false} autoComplete="username" readOnly={pending} />
    {mode === "invite" && <>
      <label htmlFor="invite-code">Invitation code</label>
      <input id="invite-code" name="invitation" type="password" required minLength={64} maxLength={64}
        autoComplete="off" spellCheck={false} readOnly={pending} data-auth-secret />
    </>}
    <label htmlFor={passwordId}>{mode === "invite" ? "Choose a password" : "Password"}</label>
    <input id={passwordId} name="password" type="password" required maxLength={1024}
      minLength={mode === "password" ? undefined : 15}
      autoComplete={mode === "password" ? "current-password" : "new-password"}
      aria-describedby={mode === "password" ? undefined : "password-length"} readOnly={pending} data-auth-secret />
    {mode !== "password" && <small id="password-length">Use at least 15 characters.</small>}
  </>;
}

function SignIn({ admin, signup, feedback, handoff, authenticate, openSession }: EntryState & Actions) {
  const [selected, setSelected] = useState<Mode>("password");
  const [pending, setPending] = useState<"auth" | "handoff" | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const busy = useRef(false);
  const handoffMessage = useRef<HTMLParagraphElement>(null);
  const restoreFocus = useRef<HTMLElement | null>(null);
  const mode = admin || (selected === "signup" && !signup) ? "password" : selected;
  const screen = admin ? {
    ...modes.password, title: "Administration", action: "Sign in as administrator",
    description: "Use your pool administrator password. Signing in changes the session in other tabs.",
  } : modes[mode];

  useLayoutEffect(() => {
    if (handoff) handoffMessage.current?.focus({ preventScroll: true });
  }, [handoff]);
  useLayoutEffect(() => {
    if (!pending && restoreFocus.current) {
      restoreFocus.current.focus({ preventScroll: true });
      restoreFocus.current = null;
    }
  }, [pending]);

  async function run(kind: "auth" | "handoff", action: () => Promise<void>, retry?: HTMLElement | null) {
    if (busy.current) return;
    busy.current = true;
    setPending(kind);
    setMessage("");
    try {
      await action();
    } catch (error) {
      restoreFocus.current = retry ?? null;
      const disconnected = error instanceof TypeError || (error instanceof DOMException && error.name === "TimeoutError");
      if (disconnected && kind === "auth" && (mode === "signup" || mode === "invite")) {
        setMessage("The pool did not confirm account creation. Try signing in with the password you chose before trying again.");
      } else {
        setMessage(error instanceof Error && !disconnected ? error.message : "The pool could not be reached. Try again.");
      }
    } finally {
      busy.current = false;
      setPending(null);
    }
  }

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy.current) return;
    const form = event.currentTarget;
    const data = new FormData(form);
    const value = (name: string) => String(data.get(name) ?? "");
    const secrets = form.querySelectorAll<HTMLInputElement>("[data-auth-secret]");
    for (const input of secrets) input.value = "";
    let credentials: Authentication;
    if (mode === "token") {
      credentials = { mode, method: value("method") === "oidc" ? "oidc" : "api", token: value("token").trim() };
    } else {
      const account = { username: value("username"), password: value("password") };
      credentials = mode === "invite" ? { mode, ...account, invitation: value("invitation") } : { mode, ...account };
    }
    void run("auth", () => authenticate(credentials), secrets[0]);
  }

  return <>
    <h2 id="auth-title">{screen.title}</h2>
    <div id="session-handoff" hidden={!handoff}>
      <p id="session-handoff-message" className="feedback" role="status" tabIndex={-1} ref={handoffMessage}>{handoff}</p>
      <button id="open-current-session" type="button" disabled={pending !== null}
        onClick={event => void run("handoff", openSession, event.currentTarget)}>
        {pending === "handoff" ? "Opening session…" : "Open current session"}
      </button>
    </div>
    <p id="auth-description">{screen.description}</p>
    {!admin && <div className="auth-options" role="radiogroup" aria-label="Sign-in options">
      {(Object.keys(modes) as Mode[]).map(option => (
        <label key={option} className="button secondary" hidden={option === "signup" && !signup}>
          <input type="radio" name="signin-mode" id={`use-${option}`} value={option}
            checked={mode === option} disabled={pending !== null || (option === "signup" && !signup)}
            onChange={() => { setSelected(option); setMessage(""); }} />
          {modes[option].option}
        </label>
      ))}
    </div>}
    <form key={mode} id={screen.form} onSubmit={submit} aria-busy={pending === "auth"}>
      <Credentials mode={mode} pending={pending !== null} />
      <button disabled={pending !== null}>{pending === "auth" ? "Contacting pool…" : screen.action}</button>
    </form>
    <p id="auth-feedback" className="feedback" role="status">{message ?? feedback}</p>
    {admin && <a href="/">Return to the pool console</a>}
  </>;
}

export function mountSignIn(container: HTMLElement, actions: Actions) {
  const root = createRoot(container);
  return (state: EntryState | null) => root.render(state && <SignIn key={state.reset} {...state} {...actions} />);
}

export { mountInvitations } from "./invitations";
export { mountJobHistory } from "./job-history";
export { mountWorkloadInputs } from "./workload-inputs";
export { mountSpendingLimits } from "./spending-limits";
export { mountTour } from "./tour";
export { mountDatabase } from "./database";
export { checklistFor } from "./guide";
