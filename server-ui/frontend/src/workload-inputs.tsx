import { Fragment, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";

interface Workload {
  kind: "line-stats" | "wav-flac";
  version: number;
  title: string;
  image: string;
  publisher: string;
  license: string;
}
interface RegisteredInput { sha: string; bytes: number }
interface TaskInput { hash: string; compression: string }
interface Row extends TaskInput { id: number }
interface Options {
  templates: Workload[];
  selected: string;
  label: string;
  inputs: RegisteredInput[];
  tasks: TaskInput[];
  loadInputs(signal: AbortSignal): Promise<RegisteredInput[]>;
  openSetup?: () => void;
  changeTemplate(id: string): void;
  changeLabel(label: string): void;
  changeTasks(tasks: TaskInput[]): void;
}

const templateId = (entry: Workload) => `${entry.kind}/${entry.version}`;
const MAX_TASKS = 100;

function focusTask(row?: Element | null) {
  const picker = row?.querySelector("select");
  const input = row?.querySelector("input");
  const details = row?.querySelector("details");
  if (!input || !picker || !details) return;
  if (picker.options.length > 1 && !input.value) picker.focus();
  else {
    details.open = true;
    input.focus();
  }
}

function TaskInputRow({ row, index, inputs, compression, canRemove, edit, remove }: {
  row: Row; index: number; inputs: RegisteredInput[]; compression: boolean; canRemove: boolean;
  edit(patch: Partial<TaskInput>): void; remove(): void;
}) {
  const manual = useRef<HTMLDetailsElement>(null);
  const registered = inputs.some(input => input.sha === row.hash.trim());
  useEffect(() => {
    if (row.hash.trim() && !registered && manual.current) manual.current.open = true;
  }, [registered, row.hash]);
  return <div className="builder-task">
    <label hidden={!inputs.length}>Input for task {index + 1}
      <select value={registered ? row.hash.trim() : ""} onChange={event => {
        const hash = event.currentTarget.value;
        if (hash && manual.current) manual.current.open = false;
        edit({ hash });
      }}>
        <option value="">Choose a registered input</option>
        {inputs.map(input => <option key={input.sha} value={input.sha}>
          {input.bytes.toLocaleString()} bytes · {input.sha.slice(0, 12)}…{input.sha.slice(-6)}
        </option>)}
      </select>
    </label>
    <details ref={manual} className="builder-fingerprint">
      <summary>Paste a fingerprint for task {index + 1}</summary>
      <label>SHA-256 fingerprint for task {index + 1}
        <input value={row.hash} onInput={event => edit({ hash: event.currentTarget.value })}
          spellCheck={false} autoComplete="off" />
      </label>
      <small className="subtle">Use the full 64-character SHA-256 value from the installed client.</small>
    </details>
    {compression && <label>FLAC compression
      <input type="number" required min={0} max={8} value={row.compression}
        onInput={event => edit({ compression: event.currentTarget.value })} />
    </label>}
    {canRemove && <button type="button" className="secondary" onClick={remove}>Remove task {index + 1}</button>}
  </div>;
}

function WorkloadInputs(props: Options) {
  const [selected, setSelected] = useState(props.selected);
  const [label, setLabel] = useState(props.label);
  const [inputs, setInputs] = useState(props.inputs);
  const [rows, setRows] = useState<Row[]>(() => props.tasks.map((task, id) => ({ ...task, id })));
  const nextId = useRef(rows.length);
  const name = useRef<HTMLInputElement>(null);
  const handoff = useRef<HTMLDetailsElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const add = useRef<HTMLButtonElement>(null);
  const focusAfterEdit = useRef<"new" | "add" | null>(null);
  const lookup = useRef<AbortController | null>(null);
  const [lookupState, setLookupState] = useState<"idle" | "loading" | "error">("idle");
  const template = props.templates.find(entry => templateId(entry) === selected);
  const nameError = [...label.trim()].length > 64 || /\p{Cc}/u.test(label)
    ? "Enter up to 64 characters without control characters." : "";
  useLayoutEffect(() => { name.current?.setCustomValidity(nameError); }, [nameError]);
  useEffect(() => () => lookup.current?.abort(), []);
  useLayoutEffect(() => {
    if (focusAfterEdit.current === "new") focusTask(list.current?.lastElementChild);
    if (focusAfterEdit.current === "add") add.current?.focus();
    focusAfterEdit.current = null;
  }, [rows]);
  function changeRows(updated: Row[]) {
    setRows(updated);
    props.changeTasks(updated);
  }
  async function refreshInputs() {
    if (lookup.current) return;
    const request = new AbortController();
    lookup.current = request;
    setLookupState("loading");
    try {
      const result = await props.loadInputs(request.signal);
      if (request.signal.aborted) return;
      if (!inputs.length && result.length && handoff.current && !handoff.current.contains(document.activeElement)) {
        handoff.current.open = false;
      }
      setInputs(result);
      setLookupState("idle");
    } catch {
      if (!request.signal.aborted) setLookupState("error");
    } finally {
      lookup.current = null;
    }
  }

  const count = inputs.length;
  const inputStatus = lookupState === "loading" ? "Checking for registered inputs…"
    : lookupState === "error" ? "Could not refresh inputs. Try again. Your current selections are still here."
    : count ? `${count === 100 ? "Showing up to " : ""}${count} registered ${count === 1 ? "input" : "inputs"}. Choose one for each task.`
    : "No inputs are registered for this account yet.";
  return <>
    <legend>Workload and inputs</legend>
    <label>Workload version
      <select required value={selected} onChange={event => {
        const id = event.currentTarget.value;
        setSelected(id);
        props.changeTemplate(id);
      }}>
        {props.templates.map(entry => <option key={templateId(entry)} value={templateId(entry)}>
          {entry.title} · v{entry.version}
        </option>)}
      </select>
    </label>
    {template && <div>
      <p className="subtle">{template.title} · Version {template.version} · CPU workload</p>
      <details><summary>Executable and isolation</summary><dl className="member-kv">
        {[["Pinned image", template.image], ["Publisher", template.publisher], ["License", template.license],
          ["Isolation", "runsc-cpu-v1"], ["Network", "Disabled"]].map(([key, value]) =>
          <Fragment key={key}><dt>{key}</dt><dd>{value}</dd></Fragment>)}
      </dl></details>
    </div>}
    <label className="job-submission-name"><span>Job name <span className="subtle">Optional</span></span>
      <input id="web-job-name" name="job-name" maxLength={128} value={label} ref={name}
        aria-describedby="web-job-name-help web-job-name-error" aria-invalid={nameError ? true : undefined}
        onInput={event => {
          const value = event.currentTarget.value;
          setLabel(value);
          props.changeLabel(value);
        }} />
      <small className="subtle" id="web-job-name-help">Use up to 64 characters. Scheduled runs use the same name.</small>
      <small id="web-job-name-error" className="field-error" aria-live="polite">{nameError}</small>
    </label>
    <div className="registered-input-tools">
      <p role="status" className="subtle">{inputStatus}</p>
      <details className="input-handoff" ref={handoff} open={!props.inputs.length}>
        <summary>Register files from the installed client</summary><ol>
          <li>Open CoreKarma Node and connect it to this pool with your account.</li>
          <li>In Batch upload, open Register input files, choose your files, then select Register files.</li>
          <li>Return here and select Refresh inputs. Keep the client running so a provider can retrieve your file.</li>
        </ol>
        {props.openSetup && <button type="button" className="secondary" onClick={props.openSetup}>Open client setup</button>}
      </details>
      <button type="button" className="secondary" onClick={() => void refreshInputs()}
        aria-disabled={lookupState === "loading"}>Refresh inputs</button>
    </div>
    <div ref={list}>{rows.map((row, index) =>
      <TaskInputRow key={row.id} row={row} index={index} inputs={inputs} compression={template?.kind === "wav-flac"}
        canRemove={rows.length > 1} edit={patch => changeRows(rows.map(item => item.id === row.id ? { ...item, ...patch } : item))}
        remove={() => {
          focusAfterEdit.current = "add";
          changeRows(rows.filter(item => item.id !== row.id));
        }} />)}</div>
    <button type="button" className="secondary" ref={add} disabled={rows.length >= MAX_TASKS} onClick={() => {
      focusAfterEdit.current = "new";
      changeRows([...rows, { id: nextId.current++, hash: "", compression: "5" }]);
    }}>Add task</button>
  </>;
}

export function mountWorkloadInputs(fieldset: HTMLFieldSetElement, options: Options) {
  const root = createRoot(fieldset);
  root.render(<WorkloadInputs {...options} />);
  return {
    focusInput: (index: number) => focusTask(fieldset.querySelectorAll(".builder-task")[index]),
    unmount: () => root.unmount(),
  };
}
