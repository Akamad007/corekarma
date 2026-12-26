import { useRef, useState, type FormEvent } from "react";
import { createRoot } from "react-dom/client";
import { ReviewDetails, type ReviewFormatting } from "./batch-review";

import { prepareBatch, type ReviewedFile, type ReviewFile } from "./review-file";

interface SubmissionState {
  sending: boolean;
  upload: { digest: string; missing: boolean } | null;
}

interface BatchActions extends ReviewFormatting {
  review: ReviewFile;
  submit: (bytes: Blob, digest: string, name: string) => Promise<void>;
  viewBalances: () => void;
}

const label = (count: number) => count === 1 ? "request" : "requests";

function BatchForm({ actions, state }: { actions: BatchActions; state: SubmissionState }) {
  const [selection, setSelection] = useState<ReviewedFile>();
  const [summary, setSummary] = useState("Select a file to review its request count and spending caps.");
  const [pending, setPending] = useState(false);
  const picker = useRef<HTMLInputElement>(null);
  const fileName = useRef<HTMLInputElement>(null);
  const namedFor = useRef<File | undefined>(undefined);
  const review = useRef<AbortController | undefined>(undefined);
  const submitting = useRef(false);

  async function selectFile(file: File | undefined) {
    review.current?.abort();
    const controller = new AbortController();
    review.current = controller;
    setSelection(undefined);
    if (!file) {
      setSummary("Choose a JSON file.");
      return;
    }
    if (fileName.current && file !== namedFor.current) {
      fileName.current.value = Array.from(file.name.replace(/\.json$/i, "")).slice(0, fileName.current.maxLength).join("");
      namedFor.current = file;
    }
    setSummary("Validating batch file…");
    try {
      const reviewed = await prepareBatch(file, controller.signal, actions.review);
      if (controller.signal.aborted) return;
      const { result } = reviewed;
      const ready = result.total - result.invalid.length;
      setSelection(reviewed);
      setSummary(`${result.total} ${label(result.total)} reviewed · ${ready} passed file validation`);
    } catch (error) {
      if (!controller.signal.aborted) setSummary(error instanceof Error ? error.message : "Could not review the batch. Select the file again.");
    }
  }

  const ready = selection ? selection.result.total - selection.result.invalid.length : 0;
  const resuming = state.upload?.missing && selection?.digest === state.upload.digest;
  const busy = pending || state.sending;
  const disabled = busy || !ready || Boolean(state.upload && !resuming);
  const submitLabel = resuming ? "Resume same upload" : state.upload
    ? state.upload.missing ? "Select original batch file" : "Check receipt first"
    : selection && ready && ready !== selection.result.total ? `Submit ${ready} valid ${label(ready)}` : "Submit batch";

  async function send(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (disabled || submitting.current || !selection || picker.current?.files?.[0] !== selection.file) return;
    if (!window.confirm(`Send ${ready} of ${selection.result.total} requests with the displayed spending caps? The coordinator checks funds and admission for each request.`)) return;
    submitting.current = true;
    setPending(true);
    try {
      await actions.submit(selection.bytes, selection.digest, fileName.current?.value.trim() ?? "");
    } catch (error) {
      setSummary(error instanceof Error ? error.message : "Could not confirm submission. Check the saved receipt before retrying.");
    } finally {
      submitting.current = false;
      setPending(false);
    }
  }

  return <form id="batch-form" className="flow-step" onSubmit={send}>
    <h2>Upload a batch</h2>
    <p>Use one JSON file for up to 200 independent jobs or schedules. Each entry has its own inputs, resource limits, and spending cap.</p>
    <label className="batch-file">Choose batch file (.json)<input type="file" ref={picker} id="batch-file" accept="application/json,.json" required disabled={busy}
      onInputCapture={event => void selectFile(event.currentTarget.files?.[0])} /></label>
    <label className="batch-name">Batch name (optional)<input type="text" id="batch-name" maxLength={80} autoComplete="off" disabled={busy} ref={fileName} /></label>
    <p className="subtle">Your pool account can see the batch name and request references. This client keeps the batch file for retries.</p>
    <p id="batch-summary" role="status">{summary}</p>
    <div id="batch-review" hidden={!selection}>{selection && <ReviewDetails key={selection.digest} review={selection.result} fmt={actions} viewBalances={actions.viewBalances} />}</div>
    <button type="submit" id="batch-submit" disabled={disabled}>{submitLabel}</button>
  </form>;
}

export function mountBatchSubmission(container: HTMLElement, actions: BatchActions, state: SubmissionState) {
  const root = createRoot(container);
  const update = (next: SubmissionState) => root.render(<BatchForm actions={actions} state={next} />);
  update(state);
  return update;
}
