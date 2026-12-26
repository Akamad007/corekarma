import { useRef, useState, type FormEvent } from "react";
import { createRoot } from "react-dom/client";
import { BatchHistory, type HistoryActions } from "./batch-history";

type InputReceipt = { file: string; input_sha256: string };
type InputResult = InputReceipt | { file: string; error: string };

interface InputActions {
  registerInput: (file: File) => Promise<unknown>;
  downloadHashes: (receipts: InputReceipt[]) => void;
}

function isReceipt(row: InputResult): row is InputReceipt {
  return "input_sha256" in row;
}

function BatchInputs({ registerInput, downloadHashes }: InputActions) {
  const picker = useRef<HTMLInputElement>(null);
  const inFlight = useRef(false);
  const [pending, setPending] = useState(false);
  const [status, setStatus] = useState("");
  const [records, setRecords] = useState<InputResult[]>([]);

  async function register(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (inFlight.current) return;
    const files = Array.from(picker.current?.files ?? []);
    setRecords([]);
    if (!files.length || files.length > 200) {
      setStatus("Choose between 1 and 200 input files.");
      return;
    }
    inFlight.current = true;
    setPending(true);
    const results: InputResult[] = [];
    try {
      for (const file of files) {
        setStatus(`Registering ${results.length + 1} of ${files.length}…`);
        try {
          const data = await registerInput(file);
          if (!data || typeof data !== "object" || !("sha256" in data)
            || typeof data.sha256 !== "string" || !/^[0-9a-f]{64}$/.test(data.sha256)) {
            throw new Error("The client returned an invalid input hash. Register this file again.");
          }
          results.push({ file: file.name, input_sha256: data.sha256 });
        } catch (error) {
          results.push({ file: file.name, error: error instanceof Error ? error.message : "Registration failed. Try this file again." });
        }
      }
      setRecords(results);
      setStatus(`${results.filter(isReceipt).length} of ${files.length} files registered.`);
    } finally {
      setPending(false);
      inFlight.current = false;
    }
  }

  const registered = records.filter(isReceipt);
  return <form id="batch-input-form" onSubmit={register}>
    <label>Input files<input id="batch-input-files" type="file" multiple required disabled={pending} ref={picker} /></label>
    <div className="actions">
      <button type="submit" className="secondary" disabled={pending}>Register files</button>
      <button type="button" className="secondary" id="batch-input-digests" hidden={!registered.length}
        onClick={() => downloadHashes(registered)}>Download input hashes</button>
    </div>
    <p id="batch-input-status" role="status">{status}</p>
    <div id="batch-input-results" className="table-wrap" aria-busy={pending} role={records.length ? "region" : undefined}
      aria-label={records.length ? "Input registration results" : undefined} tabIndex={records.length ? 0 : undefined}>
      {records.length > 0 && <table>
        <thead><tr><th scope="col">File</th><th scope="col">Input SHA-256 or error</th></tr></thead>
        <tbody>{records.map((row, index) => <tr key={index}><td>{row.file}</td>
          <td>{isReceipt(row) ? <code>{row.input_sha256}</code> : row.error}</td></tr>)}</tbody>
      </table>}
    </div>
  </form>;
}

export function mountBatchTools(toggle: HTMLElement, history: HTMLElement, inputs: HTMLElement, actions: InputActions & HistoryActions) {
  createRoot(inputs).render(<BatchInputs {...actions} />);
  const root = createRoot(toggle);
  let revision = 0;
  const render = () => root.render(<BatchHistory actions={actions} container={history} revision={revision++} />);
  render();
  return { refreshHistory: render };
}
