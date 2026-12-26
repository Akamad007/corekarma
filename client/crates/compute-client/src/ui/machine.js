"use strict";
(() => {
const el = id => document.getElementById(id);
const make = (tag,text,cls) => {
  const element = document.createElement(tag);
  if (text != null) element.textContent = text;
  if (cls) element.className = cls;
  return element;
};
const names = {overview:"This machine",resources:"Resources",running:"Running here",availability:"Availability",
  policy:"Allowed jobs",diagnostics:"Diagnostics",settings:"Settings"};
const stateNames = {enabled:"Accepting eligible work",paused:"Paused by you",draining:"Draining",
  stopped:"Admission stopped",in_progress:"In progress locally",report_pending:"Finished · report pending",
  termination_unconfirmed:"Stop unconfirmed",reconciliation_pending:"Awaiting local cleanup"};
const clock = value => value ? new Date(value).toLocaleString(undefined,{dateStyle:"medium",timeStyle:"short"}) : "Not reported";
  function sharingTime(time) {
    const instant = Date.parse(time);
    const suffix = /(?:([+-])(\d{2}):(\d{2})|Z)$/.exec(time);
    if (!Number.isFinite(instant) || !suffix) return "Time unavailable";
    const minutes = suffix[1]
      ? (suffix[1] === "-" ? -1 : 1) * (Number(suffix[2])*60 + Number(suffix[3]))
      : 0;
    // Display the supervisor's offset even if the browser has older zone rules.
    const wall = new Date(instant + minutes*60_000);
    const local = wall.toLocaleString(undefined,{
      month:"short",day:"numeric",hour:"numeric",minute:"2-digit",timeZone:"UTC",
      ...(wall.getUTCSeconds() ? {second:"2-digit"} : {}),
    });
    return local + (minutes ? " UTC" + suffix[0] : " UTC");
  }
  function windowChange(s) {
    const next = s.next_change_local ?? s.next_change;
    if (next) return (s.inside_hours ? "Closes " : "Opens ") + sharingTime(next);
  if (s.date_exception_active && s.policy.windows.length) return "No sharing window opens in the next 7 days";
    return s.policy.windows.length ? "No change in the next 7 days" : "No sharing hours configured";
  }
const weekdays = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const daySeconds = 86400;
const clockSeconds = time => {
  if (!time) return NaN;
  const [hours, minutes, seconds = 0] = time.split(":").map(Number);
  return hours * 3600 + minutes * 60 + seconds;
};
function windowBounds(window) {
  const start = clockSeconds(window.start), end = clockSeconds(window.end);
  const rawEnd = end <= start ? end + daySeconds : end;
  return {
    rawStart: start, rawEnd,
    start: start + (window.clip?.opens_after_seconds ?? 0),
    end: rawEnd - (window.clip?.closes_before_seconds ?? 0),
  };
}
function windowClock(seconds) {
  const clock = seconds % daySeconds;
  return [Math.floor(clock / 3600), Math.floor(clock / 60) % 60, clock % 60]
    .map(value => String(value).padStart(2, "0")).join(":");
}
const hourFormats = [undefined, "2-digit"].map(second =>
  new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit", second, timeZone: "UTC" }));
function windowLabel(seconds) {
  const text = hourFormats[Number(seconds % 60 !== 0)].format(new Date((seconds % daySeconds) * 1000));
  return text + (seconds >= daySeconds ? " (next day)" : "");
}
const number = value => value == null ? "Unknown" : value.toLocaleString();
const controls = document.querySelectorAll("[data-machine]");
const menu = document.querySelector(".navigation-toggle");
menu.onclick = () => menu.setAttribute("aria-expanded", String(menu.getAttribute("aria-expanded") === "false"));
el("machine-navigation").addEventListener("keydown", event => {
  if (event.key !== "Escape" || menu.getAttribute("aria-expanded") !== "true") return;
  menu.setAttribute("aria-expanded", "false");
  menu.focus();
});
let snapshot;
let page = "overview";
let poll;
let failed = 0;
let consoleUnreachable = false;
let commandPending = false;
let session;
let generation = 0;
const policyDrafts = new Map();
const feedback = (text, statusError = false) => {
  const notice = el("machine-feedback");
  notice.textContent = text;
  notice.toggleAttribute("data-status-error", statusError);
};
async function request(path,body) {
  const activeSession = session;
  const headers = {"X-Pool-Session":"1"};
  if (body !== undefined) headers["Content-Type"] = "application/json";
  let response;
  try {
    response = await fetch("/machine/"+path,{
      method:body ? "POST":"GET",headers,body:body ? JSON.stringify(body):undefined,
      cache:"no-store",signal:AbortSignal.timeout(15_000),
    });
  } catch {
    const error = Error("The local console did not respond. If it expired, restart it from the terminal and open the new address.");
    error.code = "console_unreachable";
    throw error;
  }
  if (!response.ok) {
    let detail;
    try { detail = await response.json(); } catch { /* Service unavailable. */ }
    const error = Error(detail?.error ?? "The local console is unavailable.");
    error.code = detail?.code;
    error.status = response.status;
    if (response.status === 401 && activeSession && activeSession === session) lock(error.message);
    throw error;
  }
  return response.json();
}
function lock(message) {
  session = undefined;
  ++generation;
  clearTimeout(poll);
  snapshot = undefined;
  policyDrafts.clear();
  failed = 0;
  consoleUnreachable = false;
  el("machine-data").replaceChildren();
  el("machine-admission").replaceChildren();
  el("machine-stop").disabled = true;
  el("machine-workspace").hidden = true;
  el("machine-unlock").hidden = false;
  el("machine-contact").textContent = "Local access locked";
  feedback(message);
  el("machine-code").focus();
}
function control(label,run,css="secondary") {
  const button=make("button",label,css);
  button.type="button";
  button.onclick=async () => {
    try { await run(); } catch (error) { feedback(error.message); }
  };
  return button;
}
function panel(title, ...children) {
  const section=make("section",null,"machine-panel");
  section.append(make("h2",title),...children);
  return section;
}
function values(pairs) {
  const list=make("dl",null,"usage-breakdown");
  for (const [label,value] of pairs) list.append(make("dt",label),make("dd",value));
  return list;
}
function table(title, columns, rows, empty) {
  if (!rows.length) return panel(title,make("p",empty,"subtle"));
  const box=make("div",null,"table-wrap");
  box.tabIndex=0;
  box.setAttribute("role","region");
  box.setAttribute("aria-label",title);
  const t=make("table");
  const header=t.createTHead().insertRow();
  for (const label of columns) {
    const cell=make("th",label);
    cell.scope="col";
    header.append(cell);
  }
  const tbody=t.createTBody();
  for (const row of rows) {
    const tr=tbody.insertRow();
    for (const value of row) tr.insertCell().textContent=value;
  }
  box.append(t);
  return panel(title,box);
}
function coordinatorContact(s) {
  const contact = s.last_coordinator_contact;
  const age = Date.parse(s.sampled_at) - Date.parse(contact);
  if (!Number.isFinite(age) || age < 0) return {label:"Unconfirmed", detail:"No recent contact could be confirmed."};
  return {label:age > 45_000 ? "Contact delayed" : "Recent contact", detail:"Last contact " + clock(contact)};
}

  const runtimeHelp = {
    workload_image:["Workload image unavailable","Ask the host administrator to run compute-agent doctor and stage each approved image by its exact digest. Sharing can resume after the next successful check."],
    unsupported_host:["Linux host required","Use a Linux provider host with cgroup v2 and a qualified CPU runtime."],
    sharing_policy:["Sharing configuration needs review","Review the choices under Resources. Ask the host administrator to check the policy if the saved limits cannot be verified."],
    engine_unavailable:["Docker Engine unavailable","Check the host’s Docker Engine service and the supervisor’s access to its local socket."],
    isolation_profile:["CPU sandbox configuration differs","Ask the host administrator to verify the running Docker sandbox, AppArmor, built-in seccomp, and cgroup v2 configuration."],
    runtime_files:["Runtime files could not be verified","Ask the host administrator to restore the approved gVisor runtime and sidecars and verify their pinned digests."],
    qualification:["CPU qualification missing or out of date","Re-run the documented CPU qualification on this host and refresh status. The qualification is tied to this boot, Docker Engine, and runtime files."],
    cgroup_controllers:["Workload controllers unavailable","Ask the host administrator to check cgroup v2 CPU, memory, and process controllers."],
    resource_inventory:["Host limits could not be read","Ask the host administrator to check access to the host CPU and memory inventory."],
    timed_out:["Runtime check timed out","Refresh status. If checks still time out, inspect the local supervisor and Docker Engine on this host."],
  };
  function runtimeDiagnostic(s) {
    if (failed || !s) return ["Unconfirmed","A current supervisor response is needed to verify the CPU runtime.","warning"];
    if (s.local_mode === "stopped" || s.runtime_issue === "skipped_stopped") {
      return ["Check skipped while stopped","The supervisor skips runtime inspection while all work is stopped.","neutral"];
    }
    if (s.runtime?.profiles?.length) {
      return ["CPU runtime verified",`Verified profiles: ${s.runtime.profiles.join(", ")}. Local sharing policy and capacity still determine eligibility.`,"good"];
    }
    const [label, detail] = Object.hasOwn(runtimeHelp, s.runtime_issue)
      ? runtimeHelp[s.runtime_issue]
      : ["Runtime setup required","Run the host diagnostics command below to identify the missing runtime prerequisite."];
    return [label,detail,"warning"];
  }
  function readiness(s) {
  if (consoleUnreachable) return ["Current state unknown",
    "The browser could not reach the local console. Refresh, or restart the console from the terminal if it expired.",
    "warning", "refresh"];
  if (failed || !s) return ["Current state unknown", "The local supervisor did not respond. Refresh status to check whether this machine can accept work.", "warning", "refresh"];
  if (s.local_mode === "stopped") {
    const pending = stopsPending(s);
    if (s.attempt_journals?.unreadable) return ["Stop unconfirmed", "New jobs are blocked. The supervisor cannot confirm every attempt has stopped while some local records are unreadable.", "bad", "diagnostics"];
    return pending
      ? ["Stop unconfirmed", `New jobs are blocked. ${pending === 1 ? "1 local attempt still needs" : `${pending} local attempts still need`} stop confirmation.`, "bad", "running"]
      : ["Stopped", "New jobs are blocked. Resume accepting jobs from the controls below when you are ready.", "neutral"];
  }
  if (s.attempt_journals?.unreadable && s.local_mode !== "paused") return ["Attempt records need attention", "The supervisor cannot read some local records. Sharing capacity may be limited while these records are unresolved.", "warning", "diagnostics"];
  if (s.attempt_journals?.unreconciled && s.local_mode !== "paused") return ["Reconciling local attempts", "New jobs wait while the supervisor checks containers and resource reservations from prior attempts.", "warning", "diagnostics"];
  if (s.local_mode === "draining") {
    return s.tasks.some(task => task.state === "in_progress")
      ? ["Finishing current work", "New jobs are blocked while existing work finishes.", "warning", "running"]
      : ["Drained · admission paused", "Local execution has finished. The worker can remain connected to report results.", "neutral"];
  }
  if (s.local_mode === "paused") return ["Paused", "New jobs are paused. Current work can finish.", "neutral"];
  if (s.invalid_selection) return ["Sharing choices need review", "The saved sharing choices are outside the supervisor’s current limits. Review them in Resources.", "warning", "resources"];
  if (s.disk?.ready === false) return ["Low disk space", `Free space on the CoreKarma disk before starting jobs. This machine requires at least ${number(s.disk.minimum_free_gib)} GiB free.`, "warning", "resources"];
  if (s.policy.paused) return ["Paused by policy", "The local supervisor policy blocks new jobs. Review the policy before trying to resume.", "warning", "policy"];
    if (!s.inside_hours) return [s.date_exception_active ? "Dates off in effect" : "Outside sharing hours", (s.next_change
      ? "Next sharing window opens " + sharingTime(s.next_change_local ?? s.next_change)
      : windowChange(s)) + ".", "neutral", "availability"];
  if (s.capacity_check?.matches_offer === false) return ["Capacity mismatch",
    "The offered resources exceed what this machine detected. Lower the offer in Resources.", "warning", "resources"];
  if (!s.runtime?.profiles?.length) return ["Runtime setup required", runtimeDiagnostic(s)[1], "warning", "diagnostics"];
  const policy = s.policy;
  if (!policy.pools.length || !policy.organizations.length || !policy.templates.length ||
      !policy.profiles.some(profile => s.runtime.profiles.includes(profile)) || !policy.assets.length) {
    return ["Local permissions block new jobs", "Review the allowed pools, accounts, workloads, billing assets and runtime profiles.", "warning", "policy"];
  }
  if (!policy.assets.includes("contribution")) {
    return ["Credit sharing disabled", "The hub requires contribution credits for new jobs. Ask the machine administrator to enable contribution credits in the local policy.", "warning", "policy"];
  }
  const contact = coordinatorContact(s);
  if (contact.label !== "Recent contact") return ["Waiting for coordinator contact",
    contact.detail + " Check the worker connection in Diagnostics.", "warning", "diagnostics"];
  if (s.tasks.length >= policy.concurrency) {
    return ["All worker slots in use", "A slot may stay occupied until the coordinator acknowledges the attempt report.", "neutral", "running"];
  }
  return ["Accepting eligible work", "New jobs must match this machine’s sharing policy and available resources.", "good", "resources"];
}

const readinessActions = {
  refresh:"Refresh status", running:"View local attempts", resources:"Review resources",
  policy:"Review allowed jobs", availability:"View sharing hours", diagnostics:"Open diagnostics",
};

function updateReadiness() {
  const [title, detail, tone, action] = readiness(snapshot);
  const badge = el("machine-mode");
  if (badge.textContent !== title) badge.textContent = title;
  badge.dataset.tone = tone;
  badge.classList.toggle("visually-hidden",page === "overview");
  const panel = el("machine-readiness");
  panel.hidden = page !== "overview";
  panel.dataset.tone = tone;
  el("machine-readiness-title").textContent = title;
  el("machine-readiness-detail").textContent = detail;
  const button = el("machine-readiness-action");
  if (!action && document.activeElement === button) el("machine-title").focus({preventScroll:true});
  button.hidden = !action;
  if (action) {
    button.textContent = readinessActions[action];
    button.onclick = action === "refresh" ? () => refresh() : () => {
      document.querySelector(`[data-machine="${action}"]`).click();
    };
  }
  const stats = el("machine-overview-stats");
  el("machine-admission").hidden = !snapshot;
  machineGuide.hidden = page !== "overview" && !machineGuide.open;
  stats.hidden = page !== "overview" || !snapshot;
  if (stats.hidden) return;
  const s = snapshot;
  const contact = coordinatorContact(s);
  el("machine-running-count").textContent = number(s.tasks.filter(task => task.state === "in_progress").length);
  el("machine-slot-usage").textContent = `${s.tasks.length} of ${s.policy.concurrency} worker slots in use`;
  el("machine-window-state").textContent = failed ? "Unknown" :
    s.date_exception_active ? "Dates off in effect" : s.inside_hours ? "Open" : "Closed";
    el("machine-window-next").textContent = failed ? "Refresh for current sharing hours" : windowChange(s);
    const deadline = el("machine-window-deadline");
    deadline.hidden = failed || !s.finish_by_local || Date.parse(s.finish_by_local) === Date.parse(s.next_change_local);
    if (!deadline.hidden) deadline.textContent = "New jobs must finish by " + sharingTime(s.finish_by_local);
  el("machine-coordinator-state").textContent = failed ? "Unconfirmed" : contact.label;
  el("machine-coordinator-contact").textContent = failed ? "Last local snapshot is stale." : contact.detail;
}
function stopsPending(data) {
  return data?.tasks.filter(task => task.state === "termination_unconfirmed").length ?? 0;
}

function journalDiagnostic(s) {
  if (!s || failed || !s.attempt_journals) return ["Status unavailable", "Refresh to check local attempt records.", "neutral"];
  const {acknowledged, unreadable, unreconciled} = s.attempt_journals;
  if (unreadable) return ["Records need attention", `${number(unreadable)} unreadable ${unreadable === 1 ? "record" : "records"}. Other readable attempts can still report results. Ask the host administrator to inspect the supervisor logs and preserve the records.`, "warning"];
  if (unreconciled) return ["Reconciling local attempts", `${number(unreconciled)} ${unreconciled === 1 ? "attempt still needs" : "attempts still need"} local cleanup confirmation. New launches are paused while cleanup retries.`, "warning"];
  if (acknowledged) return ["Cleanup pending", `${number(acknowledged)} acknowledged ${acknowledged === 1 ? "attempt is" : "attempts are"} still recorded locally. The supervisor removes the remaining records automatically after the replay window closes.`, "neutral"];
  return ["No unreadable records", "The supervisor found no unreadable attempt entries or acknowledged attempts awaiting cleanup.", "good"];
}
function running() {
  return table("Local attempts",["Job","Workload","State","CPU reserved","Memory reserved","GPUs"],
    snapshot.tasks.map(t=>[t.job,t.template,stateNames[t.state]??t.state,t.resources.cpu_millis/1000+" cores",
      number(t.resources.ram_mib)+" MiB",t.gpu_uuids.join(", ") || "None"]),
    "No attempts are journaled on this machine.");
}
function sharing() {
  const p=snapshot.policy;
  const layout=snapshot.selection?.cpu_workers;
  return panel("Sharing policy",values([
    ["Task slots",p.concurrency],
    ...(p.gpu_uuids.length ? [["Concurrent GPU tasks", Math.min(p.concurrency, p.limits.gpus, p.gpu_uuids.length)]] : []),
    [layout ? "CPU per slot" : "CPU limit",number(p.limits.cpu_millis/1000)+" cores"],
    [layout ? "RAM per slot" : "Memory limit",number(p.limits.ram_mib)+" MiB"],
    ["Free disk to start",snapshot.disk
      ? `${number(snapshot.disk.available_mib / 1024)} GiB available · ${snapshot.disk.minimum_free_gib ? number(snapshot.disk.minimum_free_gib) + " GiB minimum" : "Default safety reserve"}`
      : "Unknown"],
    [layout ? "Temporary space per slot" : "Temporary disk limit",number(p.limits.scratch_mib)+" MiB"],["GPU selection",p.gpu_uuids.length ? p.gpu_uuids.join(", "):"No GPUs selected"],
    ["Eligible pools",p.pools.join(", ") || "None"],["Allowed accounts",p.organizations.length],
  ]));
}
function admission() {
  const actions=make("div",null,"actions");
  const pause=control("Pause new jobs",() => change("pause"));
  const drain=control("Drain current work",() => change("drain"));
  const admissionRevision=snapshot.admission_revision;
  const resume=control("Resume accepting jobs",() => change("resume",{admission_revision:admissionRevision}),"primary");
  pause.disabled=snapshot.local_mode==="paused" || snapshot.local_mode==="stopped";
  drain.disabled=snapshot.local_mode==="draining" || snapshot.local_mode==="stopped";
  resume.disabled=!admissionRevision || snapshot.local_mode==="enabled" || stopsPending(snapshot);
  actions.append(pause,drain,resume);
  return actions;
}
// Replace the live panels without detaching any editor that still has a draft.
function replacePanels(parent, panels) {
  const retained = new Set(panels);
  for (const child of [...parent.children]) {
    if (!retained.has(child)) child.remove();
  }
  let next = parent.firstElementChild;
  for (const item of panels) {
    if (item === next) next = next.nextElementSibling;
    else parent.insertBefore(item, next);
  }
}
function updateSavedPolicyPanel(panel, draft) {
  replacePanels(draft.panel, [...panel.children, draft.editor]);
  return draft.panel;
}
function updatePolicyDrafts() {
  for (const draft of policyDrafts.values()) {
    const stale = draft.conflict || snapshot?.selection_revision !== draft.revision ||
      snapshot?.policy_sha256 !== draft.policyHash;
    draft.save.disabled = stale || Boolean(failed);
    const message = stale
      ? "Sharing choices changed while you were editing. Discard this draft to review the latest choices."
      : failed ? "Status is unavailable. Refresh before saving your draft." : "Unsaved changes.";
    if (draft.notice.textContent !== message) draft.notice.textContent = message;
  }
}
function trackPolicyDraft(panel, editor, form, save, status) {
  const notice = make("p", null, "subtle");
  notice.setAttribute("role", "status");
  const discard = control("Discard draft", () => {
    policyDrafts.delete(editor.id);
    render();
    (el(editor.id)?.querySelector("summary, input") ?? el("machine-title")).focus();
  });
  notice.hidden = discard.hidden = true;
  save.before(notice);
  const actions = make("div", null, "actions");
  save.replaceWith(actions);
  actions.append(save, discard);
  form.addEventListener("input", () => {
    if (!policyDrafts.has(editor.id)) {
      policyDrafts.set(editor.id, {
        panel, editor, save, notice, conflict:false,
        revision:status.selection_revision, policyHash:status.policy_sha256,
      });
      notice.hidden = discard.hidden = false;
    }
    updatePolicyDrafts();
  });
}
function gpuTaskLimit(ceiling, selectedCount, requested) {
  const cap = Math.min(32, ceiling.limits.gpus, ceiling.concurrency);
  const maximum = Number.isInteger(cap) && cap > 0 ? Math.min(cap, selectedCount) : 0;
  // Adding another device never raises a saved limit. Selecting the first
  // card enables a single slot, and clearing all cards disables GPU work.
  const limit = Math.min(maximum, Number.isInteger(requested) && requested > 0 ? requested : 1);
  return {maximum, limit};
}
function gpuTaskSelector(group, ceiling, saved) {
  const label = make("label", "Concurrent GPU tasks");
  const select = make("select");
  select.name = "concurrent_gpus";
  const hint = make("p", null, "subtle");
  hint.id = "gpu-task-guide";
  select.setAttribute("aria-describedby", hint.id);
  label.append(select);
  group.append(label, hint);
  let previous;
  return count => {
    const {maximum, limit} = gpuTaskLimit(ceiling, count, previous == null ? saved : Number(select.value));
    if (previous !== maximum) {
      select.replaceChildren();
      for (let i = 1; i <= maximum; i++) select.append(new Option(String(i), String(i)));
      select.value = String(limit);
      label.hidden = select.disabled = !maximum;
      hint.textContent = maximum
        ? `Up to ${maximum} at once with your selected GPUs and local limits. Each task uses one whole GPU. All tasks share the CPU, memory and disk limits above.`
        : "Select a GPU for approved jobs. Leave all GPUs unchecked for CPU only.";
      previous = maximum;
    }
    return limit;
  };
}
function sharingEditor() {
  const draft = policyDrafts.get("sharing-choices-edit");
  if (draft) return draft.panel;
  const s=snapshot;
  const baseline = s.ceiling;
  if (!baseline) return make("p","The supervisor did not report a policy you can edit.");
  if (typeof s.selection_revision !== "string") {
    return make("p","The supervisor did not provide a sharing revision. Refresh the machine status and check the supervisor version before editing.");
  }
  const selected = !s.invalid_selection ? s.selection : null;
  const form = make("form",null,"flow");
  const limit = (key,label,min) => {
    const wrap=make("label",label);
    const input=make("input");
    input.type="number";
    input.name=key;
    input.min=min;
    input.max=baseline.limits[key];
    input.value=(selected?.limits ?? s.policy.limits)[key];
    input.required=true;
    wrap.append(input);
    return wrap;
  };
  const grid=make("div",null,"form-grid");
  grid.append(limit("cpu_millis","CPU (millicores)",1),limit("ram_mib","Memory (MiB)",16),limit("scratch_mib","Temporary disk (MiB)",1));
  const disk = make("label","Minimum free disk before starting (GiB)");
  const minimum = make("input");
  minimum.type = "number";
  minimum.name = "minimum_free_disk_gib";
  minimum.min = s.disk_minimum_floor_gib ?? 0;
  minimum.max = 4294967295;
  minimum.required = true;
  minimum.value = selected?.minimum_free_disk_gib ?? minimum.min;
  disk.append(minimum);
  grid.append(disk);
  form.append(grid);
  form.append(make("p",s.disk
    ? `${number(s.disk.available_mib / 1024)} GiB currently free on the CoreKarma disk. The minimum protects free space in addition to each job’s temporary disk limit.`
    : "This minimum applies to the disk holding CoreKarma’s local state.", "subtle"));
  const workerCeiling = Math.min(64, baseline.concurrency);
  const workers = make("fieldset", null, "flow-step");
  workers.append(make("legend", "Parallel CPU workers"));
  const toggle = document.createElement("input");
  toggle.type = "checkbox"; toggle.name = "parallel_workers";
  toggle.checked = Boolean(selected?.cpu_workers);
  toggle.disabled = workerCeiling < 2;
  const toggleLabel = make("label", null, "choice");
  toggleLabel.append(toggle, make("span", "Enable CPU worker slots"));
  workers.append(toggleLabel, make("p", `A slot runs one task. This machine can share up to ${workerCeiling} slots under its administrator policy.`, "subtle"));
  const slotGrid = make("div", null, "form-grid");
  const workerKeys = ["count", "cpu_millis", "ram_mib", "scratch_mib"];
  for (const [key, title, min, fallback, max] of [
    ["count", "Worker count", 1, Math.min(2, workerCeiling), workerCeiling],
    ["cpu_millis", "CPU per worker (millicores)", 1, 500, baseline.limits.cpu_millis],
    ["ram_mib", "RAM per worker (MiB)", 16, 1024, baseline.limits.ram_mib],
    ["scratch_mib", "Temporary space per worker (MiB)", 1, 8, baseline.limits.scratch_mib],
  ]) {
    const label = make("label", title);
    const input = document.createElement("input");
    input.type = "number"; input.name = "worker_" + key;
    input.min = min; input.max = max; input.required = true;
    input.value = selected?.cpu_workers?.[key] ?? Math.min(fallback, max);
    label.append(input);
    slotGrid.append(label);
  }
  workers.append(slotGrid);
  form.append(workers);

  const choices=(name,label,available,checked) => {
    const list=make("fieldset",null,"flow-step choice-list");
    list.append(make("legend",label));
    for (const [id,title] of available) {
      const row=make("label",null,"choice");
      const input=make("input");
      input.type="checkbox";
      input.name=name;
      input.value=id;
      input.checked=checked.includes(id);
      row.append(input,make("span",title));
      list.append(row);
    }
    if (!available.length) list.append(make("p","None authorized by your local administrator.","subtle"));
    return list;
  };
  const asChoices = list => list.map(value => [value,value]);
  form.append(choices("pools","Pools",asChoices(baseline.pools), selected?.pools ?? s.policy.pools));
  form.append(choices("templates","Workload versions",asChoices(baseline.templates), selected?.templates ?? s.policy.templates));
  const allowedGpus = gpuTaskLimit(baseline, baseline.gpu_uuids.length, 1).maximum ? baseline.gpu_uuids : [];
  const checkedGpus = s.invalid_selection ? [] : selected?.gpu_uuids ?? s.policy.gpu_uuids;
  const gpuGroup = choices("gpu_uuids","GPU devices",asChoices(allowedGpus),checkedGpus);
  const gpuLimit = allowedGpus.length
    ? gpuTaskSelector(gpuGroup, baseline, (selected?.limits ?? s.policy.limits).gpus)
    : () => 0;
  form.append(gpuGroup);
  const windows = selected?.windows ?? baseline.windows.map((_, index) => index);
  form.append(control("Manage weekly hours", () => document.querySelector('[data-machine="availability"]').click()));
  const preview = make("p",null,"subtle");
  preview.setAttribute("aria-live","polite");
  const read = () => {
    const fields=new FormData(form);
    const gpu_uuids=fields.getAll("gpu_uuids");
    return {policy_sha256:s.policy_sha256,
      limits:{cpu_millis:Number(fields.get("cpu_millis")),ram_mib:Number(fields.get("ram_mib")),
        scratch_mib:Number(fields.get("scratch_mib")),gpus:gpuLimit(gpu_uuids.length)},
      minimum_free_disk_gib:Number(fields.get("minimum_free_disk_gib")),
      pools:fields.getAll("pools"),templates:fields.getAll("templates"),gpu_uuids,
      windows,
      window_overrides:selected?.window_overrides ?? [],
      date_exceptions:s.selection?.date_exceptions ?? [],
      cpu_workers: toggle.checked ? Object.fromEntries(workerKeys.map(key => [key, Number(fields.get("worker_" + key))])) : null};
  };
  function summarize() {
    slotGrid.hidden = !toggle.checked;
    for (const input of slotGrid.querySelectorAll("input")) input.disabled = !toggle.checked;
    const next = read();
    const layout = next.cpu_workers;
    toggle.setCustomValidity("");
    if (layout) {
      if (next.gpu_uuids.length) toggle.setCustomValidity("Clear the GPU selection to use CPU slots.");
      else if (workerKeys.slice(1).some(key => layout.count * layout[key] > next.limits[key])) {
        toggle.setCustomValidity("Worker CPU, RAM and temporary space must fit the sharing limits.");
      }
      preview.textContent = `${layout.count} slots reserve ${layout.count * layout.cpu_millis / 1000} CPU cores, ${number(layout.count * layout.ram_mib)} MiB RAM and ${number(layout.count * layout.scratch_mib)} MiB temporary space. ${toggle.validationMessage}`;
    } else {
      const gpu = next.limits.gpus
        ? `${next.gpu_uuids.length} selected, up to ${next.limits.gpus} active at once.`
        : "None selected.";
      preview.textContent = `Share up to ${next.limits.cpu_millis/1000} CPU cores and ${number(next.limits.ram_mib)} MiB memory in ${next.pools.join(", ") || "no pools"}, across ${next.windows.length} selected windows. GPUs · ${gpu} Existing work can finish.`;
    }
  }
  form.oninput=summarize;
  const save=make("button","Save sharing choices");
  save.type = "submit";
  form.append(preview,save);
  summarize();
  form.onsubmit=async event=>{
    event.preventDefault();
    const selection=read();
    if (!confirm(preview.textContent + " Apply these choices to future work?")) return;
    await change("save_sharing",{update:{expected_revision:s.selection_revision,selection}},section);
  };
  const section = panel("Choose resources, pools and sharing hours",
    make("p",s.invalid_selection ? "The administrator policy changed. Sharing stays paused until you save a new selection."
      : "Choose a subset of resources and permissions approved on this host. Save choices before resuming admission.","subtle"),form);
  section.id = "sharing-choices-edit";
  trackPolicyDraft(section, section, form, save, s);
  return section;
}
function weeklyWindow(window, index, selected, restricted) {
  const bounds = windowBounds(window);
  const effective = windowBounds({ ...window, clip: restricted?.clip ?? window.clip });
  const fieldset = make("fieldset", null, "flow-step weekly-window");
  fieldset.append(make("legend", "Window " + (index + 1)));
  fieldset.append(make("p", "Approved hours · " + windowLabel(bounds.start) + " to " + windowLabel(bounds.end), "subtle"));
  const dayList = make("div", null, "weekly-days");
  const selectedDays = restricted?.weekdays ?? window.weekdays;
  const inputs = window.weekdays.map(day => {
    const input = document.createElement("input");
    input.type = "checkbox";
    input.value = day;
    input.checked = selected && selectedDays.includes(day);
    const label = make("label", null, "choice");
    label.append(input, make("span", weekdays[day - 1]));
    dayList.append(label);
    return input;
  });
  const timing = make("div", null, "form-grid weekly-times");
  function timeField(label, seconds) {
    const group = make("div");
    const wrapper = make("label", label);
    const input = make("input");
    input.type = "time";
    input.step = "1";
    input.required = true;
    input.value = windowClock(seconds);
    const hint = make("small", null, "subtle");
    hint.id = "weekly-time-" + index + "-" + label.toLowerCase();
    input.setAttribute("aria-describedby", hint.id);
    wrapper.append(input);
    group.append(wrapper, hint);
    timing.append(group);
    return { input, hint };
  }
  const opens = timeField("Opens", effective.start);
  const closes = timeField("Closes", effective.end);
  const note = make("p", null, "weekly-note");
  fieldset.append(make("span", "Window days", "weekly-label"), dayList, timing, note);
  const read = () => {
    const days = inputs.filter(input => input.checked).map(input => Number(input.value));
    const openingClock = clockSeconds(opens.input.value);
    const closingClock = clockSeconds(closes.input.value);
    const start = openingClock < bounds.rawStart ? openingClock + daySeconds : openingClock;
    const end = closingClock <= bounds.rawStart ? closingClock + daySeconds : closingClock;
    const valid = start >= bounds.start && end <= bounds.end && start < end &&
      Number.isInteger(start) && Number.isInteger(end);
    const message = !days.length ? "Window off" : valid ? "" : "Choose opening and closing times within the approved hours.";
    opens.input.disabled = closes.input.disabled = !days.length;
    opens.input.setCustomValidity(days.length && !valid ? message : "");
    opens.hint.textContent = start >= daySeconds ? "Next day" : "";
    closes.hint.textContent = end >= daySeconds ? "Next day" : "";
    note.textContent = message;
    note.classList.toggle("validation-error", Boolean(days.length && !valid));
    return {
      weekdays: days,
      clip: { opens_after_seconds: start - bounds.rawStart, closes_before_seconds: bounds.rawEnd - end },
    };
  };
  read();
  fieldset.addEventListener("input", read);
  return { fieldset, read };
}
function currentSharingSelection(s) {
  return s.selection ?? {
    policy_sha256: s.policy_sha256, limits: s.policy.limits, pools: s.policy.pools, templates: s.policy.templates,
    gpu_uuids: s.policy.gpu_uuids, windows: s.ceiling.windows.map((_, index) => index),
  };
}
function availabilityEditor(s, panel) {
  const baseline = s.ceiling;
  if (failed) return null;
  if (!baseline || !baseline.windows.length || typeof s.selection_revision !== "string") {
    return make("p", "Editing requires weekly hours configured by the machine administrator.", "subtle");
  }
  if (s.invalid_selection) {
    return make("p", "Review the saved sharing choices in Resources before editing weekly hours.", "subtle");
  }
  if (baseline.windows.some(window => ![window.start, window.end].every(time => Number.isInteger(clockSeconds(time))))) {
    return make("p", "The administrator configured subsecond boundaries. Edit those hours in the local policy file.", "subtle");
  }
  const details = make("details", null, "availability-editor weekly-editor");
  details.id = "weekly-hours-edit";
  details.append(make("summary", "Edit weekly hours"));
  const form = make("form", null, "flow");
  form.append(make("p", "Choose which approved days and hours to share in " + baseline.timezone +
    ". Overnight times are relative to the selected window day.", "subtle"));
  const selection = currentSharingSelection(s);
  const restrictions = new Map(selection.window_overrides?.map(rule => [rule.index, rule]));
  const rules = baseline.windows.map((window, index) =>
    weeklyWindow(window, index, selection.windows.includes(index), restrictions.get(index)));
  form.append(...rules.map(rule => rule.fieldset));
  const save = make("button", "Save weekly hours", "primary");
  save.type = "submit";
  form.append(make("p", "Changes apply to new work on this machine. Running attempts keep their existing limits.", "subtle"), save);
  form.onsubmit = async event => {
    event.preventDefault();
    const window_overrides = [];
    const windows = [];
    rules.forEach((rule, index) => {
      const restriction = rule.read();
      if (!restriction.weekdays.length) return;
      windows.push(index);
      window_overrides.push({ index, ...restriction });
    });
    const expandsHours = window_overrides.some(rule => {
      const previous = restrictions.get(rule.index);
      const window = baseline.windows[rule.index];
      const previousClip = previous?.clip ?? window.clip;
      return !selection.windows.includes(rule.index) ||
        rule.weekdays.some(day => !(previous?.weekdays ?? window.weekdays).includes(day)) ||
        rule.clip.opens_after_seconds < (previousClip?.opens_after_seconds ?? 0) ||
        rule.clip.closes_before_seconds < (previousClip?.closes_before_seconds ?? 0);
    });
    if (expandsHours && !confirm("Allow new jobs during the additional hours shown?")) return;
    await change("save_sharing", { update: {
      expected_revision: s.selection_revision, selection: { ...selection, windows, window_overrides },
    } }, details, "Weekly hours saved for future attempts.");
  };
  details.append(form);
  trackPolicyDraft(panel, details, form, save, s);
  return details;
}
const dateFormat = new Intl.DateTimeFormat(undefined, {dateStyle:"medium", timeZone:"UTC"});
function exceptionLabel({from, through}) {
  const start = new Date(from + "T00:00:00Z"), end = new Date(through + "T00:00:00Z");
  if (!(start <= end)) return from === through ? from : from + " to " + through;
  if (from === through) return dateFormat.format(start);
  return dateFormat.formatRange?.(start, end) ?? dateFormat.format(start) + " to " + dateFormat.format(end);
}
function dateExceptions(s) {
  const admin = s.ceiling?.date_exceptions ?? [];
  const owned = s.selection?.date_exceptions ?? [];
  const available = typeof s.availability_date === "string" && Number.isInteger(s.date_exception_limit);
  const editable = available && !failed && !s.invalid_selection && s.ceiling && typeof s.selection_revision === "string";
  const saveDates = (dates, message, editor) => change("save_sharing", { update: {
    expected_revision: s.selection_revision,
    selection: { ...currentSharingSelection(s), date_exceptions: dates },
  } }, editor, message);
  const section = panel("Dates off",
    make("p", "Pause new jobs on whole days in " + s.policy.timezone + ", including overnight hours. Running attempts keep their existing limits.", "subtle"));
  section.id = "machine-dates-off";
  section.tabIndex = -1;
  const draft = policyDrafts.get("date-exception-edit");
  if (!available) {
    section.append(make("p", "The local supervisor has not reported support for dates off.", "subtle"));
    return draft ? updateSavedPolicyPanel(section, draft) : section;
  }
  const ranges = [
    ...admin.map(range => ({ ...range, index: null })),
    ...owned.map((range, index) => ({ ...range, index })),
  ].sort((left, right) => left.from.localeCompare(right.from) || left.through.localeCompare(right.through));
  if (ranges.length) {
    const list = make("ul", null, "date-exception-list");
    for (const range of ranges) {
      const label = exceptionLabel(range);
      const status = range.through < s.availability_date ? "Ended" :
        range.from <= s.availability_date ? "Includes today" : "Upcoming";
      const source = range.index === null ? "Machine administrator" : "Set by you";
      const row = make("li");
      const details = make("div");
      details.append(make("strong", label), make("small", status + " · " + source, "subtle"));
      row.append(details);
      if (range.index !== null && editable) {
        const remove = control("Remove", () => {
          if (range.through >= s.availability_date &&
              !confirm("Remove these dates off? New jobs may run during the approved sharing hours.")) return;
          return saveDates(owned.filter((_, index) => index !== range.index), "Dates off removed.");
        });
        remove.setAttribute("aria-label", "Remove dates off for " + label);
        row.append(remove);
      }
      list.append(row);
    }
    section.append(list);
  } else {
    section.append(make("p", "No dates off scheduled.", "subtle"));
  }
  if (draft) return updateSavedPolicyPanel(section, draft);
  if (!editable) {
    section.append(make("p", s.invalid_selection ? "Review sharing choices in Resources before editing dates off." :
      "Refresh the local supervisor status before editing dates off.", "subtle"));
    return section;
  }
  if (owned.length >= s.date_exception_limit) {
    section.append(make("p", "Remove an existing entry before adding more dates off.", "subtle"));
    return section;
  }
  const editor = make("details", null, "availability-editor date-exception-editor");
  editor.id = "date-exception-edit";
  editor.append(make("summary", "Add dates off"));
  const form = make("form", null, "flow");
  const fields = make("div", null, "form-grid");
  const dateInput = (id, text, required) => {
    const label = make("label", text);
    const input = make("input");
    input.id = id;
    input.type = "date";
    input.required = required;
    input.min = s.availability_date;
    input.max = "9998-12-31";
    label.append(input);
    fields.append(label);
    return input;
  };
  const from = dateInput("date-off-from", "First day off", true);
  const through = dateInput("date-off-through", "Last day off (optional)", false);
  const note = make("p", "Leave the last day blank for one day off.", "subtle");
  const error = make("p", "", "date-exception-error");
  error.setAttribute("role", "status");
  function selectionDates() {
    const start = from.value;
    const end = through.value || start;
    const elapsed = Date.parse(end + "T00:00:00Z") - Date.parse(start + "T00:00:00Z");
    let message = "";
    if (start && end < start) message = "The last day must be on or after the first day.";
    else if (elapsed >= 366 * 86400000) message = "Choose at most 366 days per entry.";
    else if (owned.some(range => range.from === start && range.through === end)) message = "These dates are already on your list.";
    through.setCustomValidity(message);
    error.textContent = message;
    return { from: start, through: end };
  }
  const submit = make("button", "Save dates off", "primary");
  submit.type = "submit";
  form.addEventListener("input", selectionDates);
  form.onsubmit = async event => {
    event.preventDefault();
    const dates = selectionDates();
    if (form.reportValidity()) await saveDates([...owned, dates], "Dates off saved.", editor);
  };
  form.append(fields, note, error, submit);
  editor.append(form);
  section.append(editor);
  trackPolicyDraft(section, editor, form, submit, s);
  return section;
}
function gpuInventory() {
  const result=make("div");
  const inspect=control("Read NVIDIA device inventory",async () => {
    result.textContent="Reading device inventory…";
    inspect.disabled=true;
    try {
      const hardware=await request("hardware");
      const deviceRows=hardware.devices.map(device=>[device.model,device.uuid,
        (device.vram_bytes/1073741824).toFixed(2)+" GiB",
        device.cuda_cores == null ? "Unknown" : number(device.cuda_cores),
        device.compute_capability?.join(".") ?? "Unknown",
        ({whole:"Whole device",partitioned:"Partitioned",virtual:"Virtual GPU",unknown:"Unknown"})[device.kind] ?? "Unknown",
        snapshot?.policy.gpu_uuids.includes(device.uuid) ? "Selected by policy" : "Not selected",
        device.compute_processes == null ? "Unknown" : number(device.compute_processes),
        device.active_billing_qualified ? "Qualified" : "Unavailable"]);
      const detected = new Set(hardware.devices.map(device => device.uuid));
      for (const id of snapshot?.policy.gpu_uuids ?? []) {
        if (!detected.has(id)) deviceRows.push(["Unavailable",id,"Unknown","Unknown","Unknown","Unknown","Selected but not detected","Unknown","Unavailable"]);
      }
      const driver=hardware.driver ? [make("p","NVIDIA driver "+hardware.driver,"subtle")] : [];
      result.replaceChildren(...driver,table("Detected devices",["Model","Device UUID","Dedicated VRAM","CUDA cores","Compute capability","Device type","Selection","Compute processes","GPU-active meter"],
        deviceRows,"No devices were reported by NVML."));
    } catch {
      result.textContent="No NVIDIA inventory is available. CPU work can still run when the CPU runtime is verified.";
    } finally { inspect.disabled=false; }
  });
  return panel("GPU devices",make("p","Detected hardware is local inventory. GPU jobs require a qualified sandbox, device configuration, and meter before this machine can accept them.","subtle"),inspect,result);
}
function renderDiagnostics(target, s) {
  let check = target.querySelector(".machine-diagnostics");
  if (!check) {
    const rows = make("div", null, "diagnostic-checks");
    for (const [key, label] of [["supervisor","Local supervisor"],["coordinator","Pool contact"],["runtime","CPU sandbox"],["journals","Attempt cleanup"]]) {
      const card = make("section",null,"diagnostic-check");
      card.dataset.check = key;
      const status = make("strong",null,"badge");
      status.setAttribute("role","status");
      card.append(make("h3",label),status,make("p"));
      rows.append(card);
    }
    const notes = make("details",null,"machine-diagnostic-details");
    notes.append(make("summary","Machine details and local command"),
      values([["Node ID","Not reported"],["Policy revision","Not reported"],["Availability timezone","Not reported"]]),
      make("p","Host administrators can run the same runtime checks in a terminal. Use your host configuration path if it differs from this example.","subtle"),
      make("pre","compute-agent doctor /etc/compute-pool/host.json"));
    check = panel("Connection and runtime checks",rows,notes);
    check.classList.add("machine-diagnostics");
    target.replaceChildren(check);
  }

  const reported = clock(s?.sampled_at);
  const supervisor = consoleUnreachable
    ? ["Unconfirmed","The browser cannot reach the local console. Refresh, or restart the console if it expired.","warning"]
    : failed
    ? ["Unavailable",`Check the supervisor service and its local operator socket, then refresh.${s ? " Last verified " + reported : ""}`,"warning"]
    : s
      ? ["Responded",`Last verified ${reported}`,"good"]
      : ["Waiting for status","The console is waiting for the first supervisor response.","neutral"];
  const contact = s && !failed ? coordinatorContact(s) : null;
  const coordinator = contact
    ? [contact.label, contact.label === "Recent contact" ? contact.detail : contact.detail + " Check the outbound worker and pool connection.", contact.label === "Recent contact" ? "good" : "warning"]
    : ["Unconfirmed",s?.last_coordinator_contact
      ? `The supervisor is unavailable. Last reported contact ${clock(s.last_coordinator_contact)}`
      : "Waiting for a current supervisor response to verify pool contact.","warning"];
  for (const [key, [label, detail, tone]] of Object.entries({supervisor,coordinator,runtime:runtimeDiagnostic(s),journals:journalDiagnostic(s)})) {
    const card = check.querySelector(`[data-check="${key}"]`);
    const status = card.querySelector(".badge");
    if (status.textContent !== label) status.textContent = label;
    status.dataset.tone = tone;
    card.querySelector("p").textContent = detail;
  }
  const details = check.querySelectorAll("dd");
  [s?.node,s?.policy.revision,s?.policy.timezone].forEach((value,index) => {
    details[index].textContent = value ?? "Not reported";
  });
}
function capacityCheck(reading) {
  if (!reading) return panel("Local capacity check",
    make("p","The Linux worker has no capacity reading yet. Check the supervisor and its local runtime.","subtle"));
  const show = r => `${number(r.cpu_millis / 1000)} CPU · ${number(r.ram_mib)} MiB RAM · ${number(r.scratch_mib)} MiB disk`;
  return panel("Local capacity check", values([
    ["Result",reading.matches_offer ? "Offer fits detected capacity" : "Offer exceeds detected capacity"],
    ["Offered",show(reading.offered)], ["Detected",show(reading.detected)],
    ["Usable now", show(reading.usable)],
  ]), make("p", reading.matches_offer
    ? "The pool operator reviews this offer in Fleet. Local checks also run before launch."
    : "Lower the offered CPU, RAM or disk in Sharing settings before requesting approval.", "subtle"));
}

function render() {
  const target=el("machine-data");
  updateReadiness();
  if (page === "diagnostics") {
    renderDiagnostics(target,snapshot);
    return;
  }
  if (!snapshot) {
    el("machine-admission").replaceChildren();
    target.replaceChildren(panel("Supervisor unavailable",make("p","Check that the local supervisor is running and the operator socket is reachable.")));
    return;
  }
  const s=snapshot;
  const p=s.policy;
  if (page==="overview") {
    el("machine-admission").replaceChildren(admission());
    target.replaceChildren(running(),sharing());
  } else if (page==="running") target.replaceChildren(running());
  else if (page==="resources") {
    const inventory=panel("Runtime capacity",values([
      ["Architecture",s.runtime?.arch ?? "Not available"],
      ["Verified profiles",s.runtime?.profiles?.join(", ") || "No verified profile available"],
      ["CPU capacity",s.runtime ? number(s.runtime.limits.cpu_millis/1000)+" cores" : "Unknown"],
      ["Memory capacity",s.runtime ? number(s.runtime.limits.ram_mib)+" MiB" : "Unknown"],
      ["Disk capacity",s.runtime ? number(s.runtime.limits.scratch_mib)+" MiB" : "Unknown"],
      ["GPUs reported by the runtime",s.runtime ? s.runtime.gpu_uuids?.join(", ") || "None" : "Unknown"],
    ]),make("p","GPU work requires an approved device and qualified runtime. Check Allowed jobs for local billing permissions.","subtle"));
    replacePanels(target,[sharing(),capacityCheck(s.capacity_check),inventory,gpuInventory(),sharingEditor()]);
  } else if (page==="availability") {
    const details=values([["Time zone",p.timezone],["Last checked",s.date_exception_active?"Dates off in effect":s.inside_hours?"Open":"Closed"],
      ["Next change",windowChange(s)],
      ...(s.finish_by_local ? [["New job deadline",sharingTime(s.finish_by_local)]] : []),
      ["At window close",p.finish_before_close?"New jobs must fit inside a current window":"Previously authorized work may finish"]]);
    details.classList.add("availability-details");
    const windows=table("Weekly windows",["Window days","Opens","Closes"],p.windows.map(w=>{
      const bounds = windowBounds(w);
      return [w.weekdays.map(day => weekdays[day - 1] ?? day).join(", "),
        windowLabel(bounds.start), windowLabel(bounds.end)];
    }),"No sharing hours enabled.");
    windows.classList.add("availability-windows");
    const draft = policyDrafts.get("weekly-hours-edit");
    if (!draft) {
      const editor = availabilityEditor(s, windows);
      if (editor) windows.append(editor);
    }
    const hours = panel("Sharing hours",details);
    if (s.availability_date) {
      const link = make("a", "View dates off", "availability-jump");
      link.href = "#machine-dates-off";
      hours.append(link);
    }
    replacePanels(target,[hours,draft ? updateSavedPolicyPanel(windows, draft) : windows,dateExceptions(s)]);
  } else if (page==="policy") target.replaceChildren(panel("Permission boundaries",values([
    ["Policy revision",p.revision],["Allowed pools",p.pools.join(", ") || "None"],
    ["Allowed accounts",p.organizations.join(", ") || "None"],["Allowed workload versions",p.templates.join(", ") || "None"],
    ["Approved isolation profiles",p.profiles.join(", ")||"None"],["Workload network","Disabled for the qualified CPU runtime"],
    ["Maximum task duration",number(p.max_seconds)+" seconds"],["Payment assets",p.assets.join(", ") || "None"],
    ["CPU credit meter",p.assets.includes("contribution") ? p.paid_cpu_meter ?? "cpu-v1" : "Disabled"],
    ["Fixed GPU result pricing",p.paid_gpu_results === true && p.assets.includes("contribution")
      ? "Opted in · 1 credit per job split across accepted vector tasks. CPU and GPU rate floors must allow zero."
      : "Disabled by local policy"],
  ]),make("p","The local administrator sets this policy. The coordinator cannot expand it.","subtle")));
  else target.replaceChildren(panel("Local control",values([["Node ID",s.node],["Policy revision",p.revision]]),
    make("p","Closing this window leaves the background services running. Pause new jobs to stop admission or use Stop all work to interrupt this platform’s active tasks."),
    make("p","Manage enrollment, resource limits and sharing windows in the host configuration before enabling contribution.","subtle")),
    panel("Local MCP access",
      make("p","Run the monitoring session as the local user authorized by the supervisor. It can inspect this machine’s status and hardware."),
      make("pre","compute-agent mcp /run/compute-pool/operator.sock --read-only"),
      make("p","For an assistant you trust to change sharing or stop work, start the session without --read-only. Approved settings stay within the local policy.")));
}
function schedule() {
  clearTimeout(poll);
  if (!session || document.hidden) return;
  const interval = !failed && stopsPending(snapshot) ? 2_000 : Math.min(120_000,15_000*2**Math.min(failed,3));
  poll=setTimeout(()=>refresh(true),interval);
}
async function refresh(background=false) {
  if (!session || commandPending) return;
  const requestGeneration=++generation;
  try {
    const data=await request("status");
    if (requestGeneration!==generation) return;
    snapshot=data;
    failed=0;
    consoleUnreachable=false;
    updatePolicyDrafts();
    if (el("machine-feedback").hasAttribute("data-status-error")) feedback("");
    el("machine-contact").textContent="Supervisor connected";
    el("machine-updated").textContent="Updated "+clock(data.sampled_at);
    el("machine-stop").disabled=data.local_mode==="stopped" && !stopsPending(data);
    const active = document.activeElement;
    const editingHours = el("machine-data").querySelector(".availability-editor[open]");
    const focusedDraft = [...policyDrafts.values()].some(draft => draft.editor.contains(active));
    if (page === "diagnostics" || !background || focusedDraft || (!editingHours && !el("machine-data").contains(active) && !el("machine-readiness").contains(active))) render();
    else updateReadiness();
  } catch (error) {
    if (requestGeneration!==generation) return;
    failed++;
    consoleUnreachable = error.code === "console_unreachable";
    updatePolicyDrafts();
    el("machine-contact").textContent=consoleUnreachable ? "Console unreachable" : "Supervisor unavailable";
    el("machine-updated").textContent=snapshot ? "Showing data last verified "+clock(snapshot.sampled_at) : "No confirmed local state";
    el("machine-stop").disabled=false;
    const notice = el("machine-feedback");
    if (!background || !notice.textContent || notice.hasAttribute("data-status-error")) feedback(error.message,true);
    if (!snapshot || page === "diagnostics") render();
    else updateReadiness();
  } finally { if (requestGeneration===generation) schedule(); }
}
async function change(op,parameters,editor,success) {
  if (!session || commandPending) return;
  if (op !== "stop" && failed) {
    feedback("Refresh machine status before changing sharing.");
    return;
  }
  if (op==="stop" && !confirm("Stop all CoreKarma work on this machine? Running pool tasks will be interrupted. Other applications are unaffected.")) return;
  const activeSession = session;
  const draft = policyDrafts.get(editor?.id);
  if (draft?.save.disabled) return;
  commandPending=true;
  ++generation;
  clearTimeout(poll);
  let conflict=false;
  let retryEdit=false;
  feedback("Waiting for local supervisor confirmation…");
  el("machine-stop").disabled=true;
  for (const button of el("machine-admission").querySelectorAll("button")) button.disabled=true;
  const dataControls = new Map([...el("machine-data").querySelectorAll("button, input")].map(input => [input, input.disabled]));
  for (const input of dataControls.keys()) input.disabled=true;
  try {
    const result = await request("control",{op,...parameters});
    if (session !== activeSession) return;
    if (draft) policyDrafts.delete(editor.id);
    if (op === "stop" && result.admission_closed !== true && result.local_mode !== "stopped") {
      throw new Error("The supervisor did not confirm closure of admission. Refresh before resuming.");
    }
    feedback(op==="stop" ? "Admission is closed. The attempt list shows which stops are confirmed." :
      success ? success :
      op==="save_sharing" ? "Sharing choices saved for future attempts." : "The supervisor recorded the admission change.");
  } catch (error) {
    conflict=error.code==="sharing_changed";
    if (conflict && draft) draft.conflict = true;
    retryEdit=Boolean(editor && !conflict);
    if (session === activeSession) feedback(error.message);
  } finally {
    commandPending=false;
    if (session === activeSession) {
      for (const [input, disabled] of dataControls) input.disabled=disabled;
      updatePolicyDrafts();
      // A status refresh can wait on Docker. Keep Stop available after a control acknowledgment.
      if (op !== "stop") {
        el("machine-stop").disabled=op!=="resume" && !failed && snapshot?.local_mode==="stopped" && !stopsPending(snapshot);
      }
    }
    const refreshGeneration=generation+1;
    await refresh(session === activeSession && retryEdit);
    const sameView=session===activeSession && generation===refreshGeneration;
    if (sameView && retryEdit) {
      editor.querySelector("button[type=submit]").focus();
    } else if (sameView && editor && !conflict) {
      el(editor.id)?.querySelector("summary, input")?.focus();
    } else if (sameView && (success || conflict)) {
      const notice=el("machine-feedback");
      notice.tabIndex=-1;
      notice.focus();
    }
  }
}
for (const button of controls) button.onclick=()=>{
  if (!commandPending) feedback("");
  menu.setAttribute("aria-expanded", "false");
  if (commandPending) return;
  page=button.dataset.machine;
  if (page !== "overview") machineGuide.open = false;
  for (const link of controls) {
    if (link===button) link.setAttribute("aria-current","page");
    else link.removeAttribute("aria-current");
  }
  el("machine-title").textContent=names[page];
  el("machine-title").focus();
  render();
};
const machineGuide = el("machine-guide");
machineGuide.ontoggle = () => {
  if (!machineGuide.open && page !== "overview") {
    machineGuide.hidden = true;
    if (machineGuide.contains(document.activeElement)) el("machine-title").focus();
  }
};
for (const link of machineGuide.querySelectorAll("[data-guide]")) {
  link.onclick = () => document.querySelector(`[data-machine="${link.dataset.guide}"]`).click();
}
el("machine-guide-close").onclick = () => {
  machineGuide.open = false;
  machineGuide.querySelector("summary").focus();
};
el("machine-login").onsubmit=async event=>{
  event.preventDefault();
  const button=event.currentTarget.querySelector("button");
  button.disabled=true;
  const code=el("machine-code").value;
  el("machine-code").value="";
  try {
    await request("unlock",{code});
    feedback("");
    await reveal(true);
  } catch (error) { feedback(error.message); el("machine-code").focus(); }
  finally { button.disabled=false; }
};
async function reveal(focus = false) {
  const activeSession = session = Symbol();
  await refresh();
  if (session !== activeSession) return;
  machineGuide.open = focus;
  if (focus) machineGuide.hidden = false;
  el("machine-unlock").hidden=true;
  el("machine-workspace").hidden=false;
  if (focus) el("machine-title").focus();
}
el("machine-refresh").onclick=()=>refresh();
el("machine-stop").onclick=()=>change("stop");
document.addEventListener("visibilitychange",schedule);
request("session").then(()=>{ if (!session) return reveal(); }).catch(error=>{
  if (!session) feedback(error.message);
});
})();
