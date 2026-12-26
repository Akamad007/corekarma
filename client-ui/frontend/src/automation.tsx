import { useRef, useState } from "react";
import { createRoot } from "react-dom/client";

import { configuration, type Access, type Format, type Installation } from "./mcp-config";

function TokenCommand({ installation, file, replace }: { installation: Installation; file: "monitor" | "jobs"; replace: boolean }) {
  if (installation === "native") return null;
  const action = replace ? "--replace-token" : "--save-token";
  const command = installation === "windows"
    ? `py -3 .\\desktop-mcp.py ${action} "$HOME\\${file}.token"`
    : `python3 ./desktop-mcp.py ${action} "$HOME/${file}.token"`;
  return <code className="token-command">{command}</code>;
}

function Automation() {
  const [installation, setInstallation] = useState<Installation>("docker");
  const [format, setFormat] = useState<Format>("codex");
  const [replace, setReplace] = useState(false);
  const [access, setAccess] = useState<Access>();
  const [feedback, setFeedback] = useState("");
  const change = useRef(0);
  const output = useRef<HTMLTextAreaElement>(null);

  function clear() {
    change.current++;
    setFeedback("");
    setAccess(undefined);
  }
  async function copy(next: Access) {
    const current = ++change.current;
    setAccess(next);
    setFeedback("");
    try {
      await navigator.clipboard.writeText(configuration(installation, format, next));
      if (change.current === current) setFeedback("Configuration copied.");
    } catch {
      if (change.current !== current) return;
      setFeedback("Select and copy the configuration below.");
      requestAnimationFrame(() => {
        if (change.current === current) { output.current?.focus(); output.current?.select(); }
      });
    }
  }

  return <>
    <div className="automation-settings">
      <label>Client installation<select id="automation-install" value={installation} onChange={event => {
        clear();
        setReplace(false);
        const value = event.target.value;
        setInstallation(value === "windows" || value === "native" ? value : "docker");
      }}>
        <option value="docker">Docker on macOS or Linux</option>
        <option value="windows">Docker on Windows</option>
        <option value="native">Native command-line client</option>
      </select></label>
      <label>Configuration format<select id="automation-format" value={format} onChange={event => { clear(); setFormat(event.target.value === "json" ? "json" : "codex"); }}>
        <option value="codex">Codex (config.toml)</option><option value="json">Other MCP host (JSON)</option>
      </select></label>
      {installation !== "native" && <label>Token file<select id="automation-token" value={replace ? "replace" : "save"}
        onChange={event => setReplace(event.target.value === "replace")}>
        <option value="save">Create a new file</option>
        <option value="replace">Replace an existing token</option>
      </select></label>}
    </div>
    {installation === "native" ? <p>Use the same peer directory as your running native client. Keep the token in a private file with mode 0600.</p> :
      <p>Generate a token in the pool’s <strong>Settings</strong>. It lasts up to an hour. From the installed kit folder, run the matching command
        {installation === "windows" ? " in PowerShell with Python 3.13 or later" : " in a terminal"}.
        Enter the token at the hidden prompt.</p>}
    {replace && <p role="status">Check the file path and use the same account and access level.
      Reconnect MCP to verify access, then revoke the old token in Settings. Keep your existing job IDs.</p>}
    {installation === "windows" && <p>Use the same Windows account to save and read the protected file. Windows testing is still pending.</p>}
    <div className="automation-grid">
      <section className="flow-step" aria-labelledby="automation-inspect">
        <h2 id="automation-inspect">Monitor jobs and usage</h2>
        <p>Check job status, schedules, usage and balances. This token cannot submit jobs.</p>
        <TokenCommand installation={installation} file="monitor" replace={replace} />
        <button type="button" className="secondary" data-copy-mcp="inspect" onClick={() => void copy("inspect")}>Copy monitoring configuration</button>
      </section>
      <section className="flow-step" aria-labelledby="automation-submit">
        <h2 id="automation-submit">Submit and manage jobs</h2>
        <p>Submit up to 200 jobs per batch and collect results. Confirming pickup can settle a charge.</p>
        <TokenCommand installation={installation} file="jobs" replace={replace} />
        <button type="button" className="secondary" data-copy-mcp="jobs" onClick={() => void copy("jobs")}>Copy job configuration</button>
      </section>
    </div>
    <p id="automation-feedback" role="status">{feedback}</p>
    {access && <label id="automation-config-label">
      {format === "codex" ? "Codex config.toml" : "MCP host JSON configuration"}
      <textarea id="automation-config" ref={output} rows={10} spellCheck={false} readOnly value={configuration(installation, format, access)} />
      <small>Replace the example pool address and paths. Include only the token file path. Never paste the token into this configuration.</small>
    </label>}
  </>;
}

export function mountAutomation(container: HTMLElement) {
  createRoot(container).render(<Automation />);
}
