import { mountPairing } from "./pairing";
import { useRef, useState, type FormEvent } from "react";
import { createRoot } from "react-dom/client";
export { mountBatchSubmission } from "./batch-submission";
export { mountAutomation } from "./automation";
export { mountBatchTools } from "./batch-inputs";
export { mountBatchProgressFilters } from "./batch-progress-filters";

type Unlock = (code: string) => Promise<void>;

function UnlockForm({ unlock }: { unlock: Unlock }) {
  const [pending, setPending] = useState(false);
  const [message, setMessage] = useState("");
  const input = useRef<HTMLInputElement>(null);

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const field = input.current;
    if (!field || pending) return;
    const code = field.value;
    field.value = "";
    setPending(true);
    setMessage("");
    try {
      await unlock(code);
    } catch (error) {
      const limited = typeof error === "object" && error !== null && "status" in error && error.status === 429;
      setMessage(limited
        ? "Too many attempts. Restart the client dashboard."
        : "The dashboard could not be unlocked. Check the code.");
      field.focus();
    } finally {
      setPending(false);
    }
  }

  return (
    <>
      <h1>Unlock your client</h1>
      <p>Enter the unlock code shown in the terminal that started this dashboard.</p>
      <form id="client-unlock-form" onSubmit={submit} aria-busy={pending}>
        <label>
          Client unlock code
          <input ref={input} type="password" id="client-unlock-code" required maxLength={64} autoComplete="off" autoFocus />
        </label>
        <button disabled={pending}>Unlock dashboard</button>
      </form>
      <p id="client-unlock-status" role="status">{message}</p>
    </>
  );
}

export function mountUnlock(container: HTMLElement, unlock: Unlock) {
  const root = createRoot(container);
  root.render(<UnlockForm unlock={unlock} />);
  return () => root.unmount();
}


// The container serves this module for both first-run pairing and the signed-in workspace.
const pairing = document.getElementById("pairing");
const progress = document.getElementById("pairing-progress");
if (pairing && progress) mountPairing(pairing, progress);

export { mountWorkspaceGuide } from "./workspace-guide";
