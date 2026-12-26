"use strict";
const el = id => document.getElementById(id);
const integerToken = /^-?(?:0|[1-9][0-9]*)$/;
const priceFields = [
  {id:"job-rate", key:"cpu_rate", label:"Maximum CPU rate", maximum:1_000_000n},
  {id:"job-budget", key:"budget", label:"Spending cap", maximum:9_223_372_036_854_775_807n},
];
function parseDecimalPrice(text, maximum) {
  const value = text.trim();
  if (!/^(?:[0-9]{1,13}(?:\.[0-9]{0,6})?|\.[0-9]{1,6})$/.test(value)) return null;
  const [whole,fraction = ""] = value.split(".");
  const units = BigInt(whole || "0") * 1_000_000n + BigInt(fraction.padEnd(6,"0"));
  return units <= maximum ? units : null;
}
function parseJobJson(text) {
  return JSON.parse(text, (_key, value, context) => {
    if (typeof value !== "number") return value;
    if (context?.source === undefined) {
      throw Error("This browser cannot read exact job numbers. Update it or use Job batches.");
    }
    if (!integerToken.test(context.source)) {
      throw Error("Job numbers must be whole numbers written without an exponent.");
    }
    if (Number.isSafeInteger(value)) return value;
    if (context.source.length > 20) throw Error("A job integer is out of range.");
    if (typeof JSON.rawJSON !== "function") {
      throw Error("This browser cannot save large job numbers. Update it or use Job batches.");
    }
    return BigInt(context.source);
  });
}
function serializeJson(value, replacer, space) {
  return JSON.stringify(value, (key, entry) => {
    const next = replacer ? replacer(key, entry) : entry;
    return typeof next === "bigint" ? JSON.rawJSON(next.toString()) : next;
  }, space);
}
const display = value => serializeJson(value, null, 2);
function downloadJson(value, filename) {
  downloadFile(new Blob([display(value)], {type:"application/json"}), filename);
}
function downloadFile(bytes, filename) {
  const url = URL.createObjectURL(bytes);
  const link = document.createElement("a");
  link.href = url;
  link.download = filename;
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 30000);
}
let templates = [];
let dispatchProfiles;
let estimatingJob = false;
let previewKey = "";
const quoteLifetimeMs = 120_000;
let draftRevision = 0;
let draftQuote;
let submissionReview;
let reviewExpiry;
async function request(path, method = "GET", body, contentType, extraHeaders = {}, signal) {
  const headers = {...extraHeaders, "x-pool-session": "1"};
  if (body !== undefined) headers["content-type"] = contentType ?? "application/json";
  const r = await fetch(path, {method, headers, body: contentType ? body : serializeJson(body), cache:"no-store", signal});
  if (!r.ok) {
    const raw = await r.text();
    let message = raw;
    let failure;
    try {
      failure = JSON.parse(raw);
      message = failure.error ?? raw;
    } catch { /* Plain response. */ }
    const error = new Error(String(message || r.statusText).slice(0, 250));
    error.status = r.status;
    error.code = failure?.code;
    error.requestId = failure?.request_id;
    throw error;
  }
  return r;
}
function notify(message, error = false) {
  const feedback = el("message");
  feedback.dataset.error = String(error);
  feedback.textContent = message;
}
function action(handler) {
  return async (...args) => {
    notify("");
    try { await handler(...args); } catch (error) { notify(error.message, true); }
  };
}
const workerStatus = {
  unavailable: "Local worker controls are unavailable in this installation.",
  setup_required: "This worker needs a trusted installation profile for the connected pool. Ask your pool administrator for the CoreKarma package for this computer.",
  ready_to_enroll: "This installation is linked to the connected pool. Enroll this computer before sharing.",
  stopped: "The worker is stopped. Start it to open the local sharing controls.",
  starting: "The worker is changing state. Refresh to see the latest status.",
  running: "The worker services are running. Check My machines for coordinator contact and available capacity.",
  failed: "The worker services reported a failure. You can ask Ubuntu to try starting them again.",
};

async function loadLocalWorker(start = false) {
  const button = el("local-worker-start");
  const refresh = el("local-worker-refresh");
  const status = el("local-worker-status");
  const enrollment = el("local-worker-enrollment");
  const registration = el("local-worker-registration");
  const manage = el("local-worker-manage");
  if (refresh.disabled) return;
  button.disabled = true;
  refresh.disabled = true;
  status.textContent = start ? "Waiting for Ubuntu to confirm startup. Approve the system prompt if shown." : "Checking worker status…";
  try {
    const state = await (await request("/local-worker", start ? "POST" : "GET")).json();
    status.textContent = Object.hasOwn(workerStatus, state) ? workerStatus[state] : workerStatus.unavailable;
    button.hidden = state !== "stopped" && state !== "failed";
    enrollment.hidden = state !== "ready_to_enroll";
    registration.hidden = true;
    manage.hidden = true;
    if (["stopped", "starting", "running", "failed"].includes(state)) {
      try {
        const record = await (await request("/local-worker/registration")).json();
        if (record) {
          el("local-worker-id").textContent = record.node;
          el("local-worker-key").textContent = record.supervisor_public;
          registration.hidden = false;
          manage.hidden = state !== "running";
        }
      } catch {
        registration.hidden = true;
      }
    }
  } catch (error) {
    status.textContent = error.status === 404 ? workerStatus.unavailable : error.message;
    if (!start) button.hidden = true;
    enrollment.hidden = true;
    registration.hidden = true;
    manage.hidden = true;
  } finally {
    refresh.disabled = false;
    button.disabled = false;
  }
}

el("local-worker-start").onclick = () => loadLocalWorker(true);
el("local-worker-refresh").onclick = () => loadLocalWorker();
el("local-worker-enrollment").onsubmit = async event => {
  event.preventDefault();
  const submit = el("local-worker-enroll");
  const refresh = el("local-worker-refresh");
  const status = el("local-worker-status");
  if (submit.disabled || refresh.disabled) return;
  const input = el("local-worker-code");
  const token = input.value;
  input.value = "";
  submit.disabled = true;
  refresh.disabled = true;
  status.textContent = "Waiting for Ubuntu administrator approval…";
  try {
    await request("/local-worker/enrollment", "POST", {token});
    refresh.disabled = false;
    await loadLocalWorker();
  } catch (error) {
    status.textContent = error.message;
    input.focus();
  } finally {
    submit.disabled = false;
    refresh.disabled = false;
  }
};

const views = document.querySelectorAll("[data-view]");
const queueReturn = element("div", null, "queue-return");
queueReturn.id = "queue-return";
const menu = document.querySelector(".navigation-toggle");
menu.onclick = () => menu.setAttribute("aria-expanded", String(menu.getAttribute("aria-expanded") === "false"));
el("client-navigation").addEventListener("keydown", event => {
  if (event.key !== "Escape" || menu.getAttribute("aria-expanded") !== "true") return;
  menu.setAttribute("aria-expanded", "false");
  menu.focus();
});
function showView(id, fromQueue) {
  if (id === "batch-workspace") void loadBatchTools().catch(() => notify("Could not load batch tools. Reopen Job batches to retry.", true));
  if (id !== "my-machines") poolMachineDirectory.unmount(el("my-machines-directory"));
  menu.setAttribute("aria-expanded", "false");
  queueReturn.remove();
  if (id !== "batch-workspace") {
    stopBatchProgress();
    if (!el("batch-job-inspector").hidden) closeBatchJob(false);
  }
  if (id !== "job-history") {
    stopJobInspection();
    clearTimeout(jobsPoll);
    ++selectedView;
  }
  for (const button of views) {
    const selected = button.dataset.view === id;
    el(button.dataset.view).hidden = !selected;
    if (selected) button.setAttribute("aria-current", "page");
    else button.removeAttribute("aria-current");
  }
  if (fromQueue) {
    const inBatch = fromQueue.batch && batchReceipt?.id === fromQueue.batch;
    const button = buttonFor(inBatch ? "Back to job in batch" : "Back to job", () =>
      openView(inBatch ? "batch-workspace" : "job-history", {inspect: fromQueue}));
    button.className = "secondary";
    const identity = element("p", "Job ", "subtle");
    identity.append(element("code", fromQueue.id.slice(0, 8)));
    queueReturn.replaceChildren(button, identity);
    el(id).querySelector(".heading").after(queueReturn);
  }
  if (id === "job-history") void loadJobHistory();
  if (id === "new-job") void loadSubmissionRecovery();
}
let automationMount;
const openView = action(async (id, {fromQueue, inspect, usageJob, usageMachine} = {}) => {
  showView(id, fromQueue);
  focusView(id);
  if (id === "client-home") await refreshHome();
  if (id === "automation-workspace") {
    automationMount ??= import("/client-unlock.js").then(({ mountAutomation }) =>
      mountAutomation(el("automation-connection"))).catch(error => {
        automationMount = undefined;
        el("automation-connection").textContent = "Connection settings could not load. Select Automation to retry.";
        throw error;
      });
    await automationMount;
  }
  if (id === "capacity-workspace") await showCapacity();
    if (id === "provider-setup") await loadLocalWorker();
  if (id === "my-machines") await poolMachineDirectory.mount(el("my-machines-directory"), {
    usageLink: machine => machineUsageButton("View usage",machine),
    list: async (params, signal) => (await request(`/machines?${params}`, "GET", undefined, undefined, {}, signal)).json(),
    rename: async (id, body) => (await request(`/machines/${id}/label`, "PUT", body)).json(),
  });
  if (id === "job-history" && (inspect || selectedJob)) {
    await showJob(inspect?.id ?? selectedJob, {focus: Boolean(inspect), taskFilter: inspect?.taskFilter});
  }
  if (id === "schedule-workspace" && !scheduleListLoaded) await loadSchedules();
  if (id === "peer-health") await loadPeerHealth();
  if (id === "payments-workspace") await loadPaymentSettings();
  if (id === "account-usage") {
    await Promise.all([loadBalances(), openUsageHistory(usageMachine, usageJob)]);
  }
  if (id === "batch-workspace") {
    const operations = [restoreLatestBatch(), restoreSavedPickup()];
    if (inspect) operations.push(openBatchJob(inspect.id, inspect.taskFilter));
    if (el("batch-example").textContent === "Loading example…") operations.push(loadBatchExample());
    await Promise.all(operations);
  }
});
for (const button of views) button.onclick = () => openView(button.dataset.view);
for (const button of document.querySelectorAll("[data-open-view]")) {
  button.onclick = () => {
    if (button.hasAttribute("data-job-filter")) {
      el("jobs-kind").value = button.dataset.jobFilter;
      el("jobs-filter").value = "";
      if (selectedJob) {
        selectedJob = null;
        ++selectedView;
        stopJobInspection();
        el("detail").replaceChildren();
        el("results").replaceChildren();
        clearOutput();
      }
    }
    openView(button.dataset.openView);
  };
}
function focusView(id) {
  const heading = el(id).querySelector("h1");
  heading.tabIndex = -1;
  heading.focus();
}

function buttonFor(label, handler) {
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = label;
  button.onclick = action(handler);
  return button;
}

function table(id, columns, rows, empty) {
  const box = el(id);
  box.replaceChildren();
  box.removeAttribute("tabindex");
  box.removeAttribute("role");
  box.removeAttribute("aria-label");
  if (!rows.length) { box.textContent = empty; return; }
  const grid = document.createElement("table");
  const heading = grid.createTHead().insertRow();
  for (const name of columns) {
    const cell = document.createElement("th");
    cell.scope = "col";
    cell.textContent = name;
    heading.append(cell);
  }
  const body = grid.createTBody();
  for (const values of rows) {
    const row = body.insertRow();
    for (const value of values) {
      const cell = row.insertCell();
      if (value instanceof Node) cell.append(value);
      else cell.textContent = value ?? "—";
    }
  }
  box.append(grid);
  box.tabIndex = 0;
  box.setAttribute("role", "region");
  box.setAttribute("aria-label", (box.closest("section")?.querySelector("h1")?.textContent ?? "Current") + " table");
}

el("job").addEventListener("input", () => {
  setDraftControls("read");
  clearEstimate();
  updateJobSummary();
});
let sampleInput = null;
const savedInputs = new Map();
const selectedInputs = () => [
  ...(sampleInput ? [sampleInput.file] : el("input").files),
  ...savedInputs.values(),
];
function updateInput() {
  const inputs = selectedInputs();
  const parts = [];
  const newCount = inputs.length - savedInputs.size;
  if (newCount === 1) parts.push(inputs[0].name);
  if (newCount > 1) parts.push(newCount + " new files");
  if (savedInputs.size) parts.push(savedInputs.size + " registered");
  el("input-summary").textContent = inputs.length
    ? inputs.length + (inputs.length === 1 ? " task input · " : " task inputs · ") + parts.join(" + ")
    : "Choose one input per task.";
  el("clear-input").hidden = !inputs.length;
  el("selected-task-inputs").hidden = !inputs.length || inputs.length > 100;
  el("selected-task-input-list").replaceChildren(...inputs.slice(0, 100).map(input => {
    const row = element("li");
    if (input instanceof File) row.append(element("span", input.name));
    else row.append(element("code", input.sha256));
    return row;
  }));
  clearEstimate();
  updateJobSummary();
}
el("input").onchange = () => {
  sampleInput = null;
  updateInput();
};
async function useSampleInput() {
  const kind = chosenTemplate()?.kind;
  const revision = draftRevision;
  let file;
  if (kind === "wav-flac") {
    const response = await request("/examples/tone.wav");
    file = new File([await response.blob()], "tone.wav", {type:"audio/wav"});
    if (revision !== draftRevision || chosenTemplate()?.kind !== kind) return;
  } else if (kind === "line-stats") {
    file = new File(["Hello from CoreKarma.\nThis is a sample input.\n"], "sample.txt", {type:"text/plain"});
  } else if (kind === "vector-add") {
    file = new File(["[-7,5]\n"], "offsets.json", {type:"application/json"});
  } else if (kind === "embeddings") {
    file = new File(["CoreKarma GPU qualification"], "sentence.txt", {type:"text/plain"});
  } else {
    return;
  }
  const input = el("input");
  input.value = "";
  if (typeof DataTransfer === "function") {
    const selection = new DataTransfer();
    selection.items.add(file);
    input.files = selection.files;
  }
  sampleInput = {kind, file};
  updateInput();
}
el("sample-input").onclick = action(useSampleInput);
el("clear-input").onclick = () => {
  el("input").value = "";
  sampleInput = null;
  savedInputs.clear();
  for (const checkbox of el("registered-input-list").querySelectorAll("input")) checkbox.checked = false;
  updateInput();
};

let inputPages = [null];
let inputNext = null;
let loadingInputs = false;
let inputsLoaded = false;
async function loadRegisteredInputs(pages) {
  if (loadingInputs) return;
  const status = el("registered-input-status");
  const list = el("registered-input-list");
  loadingInputs = true;
  status.textContent = "Loading registered inputs…";
  list.setAttribute("aria-busy", "true");
  try {
    const after = pages.at(-1);
    const suffix = after ? "?" + new URLSearchParams({after}) : "";
    const {inputs, next_after} = await (await request("/inputs" + suffix)).json();
    list.replaceChildren(...inputs.map(input => {
      const checkbox = element("input");
      checkbox.type = "checkbox";
      checkbox.checked = savedInputs.has(input.sha256);
      checkbox.onchange = () => {
        if (checkbox.checked) {
          if (selectedInputs().length >= 100) {
            checkbox.checked = false;
            status.textContent = "This builder supports up to 100 task inputs. Clear a selection to add another.";
            return;
          }
          savedInputs.set(input.sha256, input);
        } else {
          savedInputs.delete(input.sha256);
        }
        updateInput();
      };
      const label = element("label");
      label.append(checkbox, element("code", input.sha256), element("small", input.bytes.toLocaleString() + " bytes"));
      return label;
    }));
    inputPages = pages;
    inputNext = next_after;
    inputsLoaded = true;
    status.textContent = inputs.length
      ? "Page " + pages.length + " · " + inputs.length + (inputs.length === 1 ? " registered input" : " registered inputs")
      : "No registered inputs on this page. Register a file from Job batches or choose a new file above.";
  } catch {
    status.textContent = "Could not load registered inputs. Check the coordinator connection and try Refresh registered inputs.";
  } finally {
    list.removeAttribute("aria-busy");
    loadingInputs = false;
    el("registered-input-back").disabled = inputPages.length < 2;
    el("registered-input-next").disabled = !inputNext;
  }
}
el("registered-input-library").ontoggle = event => {
  if (event.currentTarget.open && !inputsLoaded) loadRegisteredInputs([null]);
};
el("registered-input-refresh").onclick = () => loadRegisteredInputs([null]);
el("registered-input-back").onclick = () => loadRegisteredInputs(inputPages.slice(0, -1));
el("registered-input-next").onclick = () => loadRegisteredInputs([...inputPages, inputNext]);

function clearEstimate() {
  draftRevision++;
  draftQuote = undefined;
  clearSubmissionReview();
  el("estimate-result").hidden = true;
  el("estimate-result").replaceChildren();
}

async function stageInput(job, file) {
  if (!file) return;
  if (job.tasks.length !== 1) throw new Error("Use registered input hashes for array submissions.");
  const input = await registerJobInput(job, file);
  job.tasks[0].input_sha256 = input.sha256;
}
function selectedJobDefinition(focusPrice = false) {
  const job = parseJobJson(el("job").value);
  const profileIssue = gpuDraftIssue(job);
  if (profileIssue) throw Error(profileIssue);
  const issue = priceFieldIssue();
  if (issue) {
    if (focusPrice) {
      showPriceError(issue.field,issue.error);
      el(issue.field.id).focus();
    }
    throw Error(issue.error);
  }
  if (!job.pool?.trim()) throw Error("Choose a compute pool before reviewing the job.");
  const inputs = selectedInputs();
  if (inputs.length > 100) throw new Error("Choose up to 100 inputs for this job.");
  if (inputs.length && job.tasks.length !== 1 && job.tasks.length !== inputs.length) {
    throw new Error("Choose one input per task or enter the task hashes in Advanced job settings.");
  }
  if (inputs.length > 1 && job.tasks.length === 1) {
    job.tasks = inputs.map(() => structuredClone(job.tasks[0]));
  }
  return {job, inputs};
}
async function stageInputs(job, inputs) {
  for (const [index, input] of inputs.entries()) {
    const record = input instanceof File ? await registerJobInput(job, input) : input;
    job.tasks[index].input_sha256 = record.sha256;
  }
}
async function registerJobInput(job, file) {
  if (job.resources?.gpus) {
    if (!file.size || file.size > 32768) throw Error("Choose a GPU input between 1 byte and 32 KiB.");
    let text;
    try {
      text = new TextDecoder("utf-8",{fatal:true}).decode(await file.arrayBuffer());
    } catch { throw Error("GPU input must be UTF-8 text."); }
    if (job.template === "vector-add") {
      let offsets;
      try { offsets = parseJobJson(text); } catch { /* Explain the expected format below. */ }
      if (!Array.isArray(offsets) || offsets.length !== 2 ||
          !offsets.every(n => Number.isInteger(n) && Math.abs(n) <= 65535)) {
        throw Error("Supply two integer offsets from -65535 to 65535 in a JSON array, such as [-7,5].");
      }
    }
  }
  const path = job.template === "wav-flac" ? "/input?wav_pcm=true" : "/input";
  try {
    return await (await request(path, "POST", file, "application/octet-stream")).json();
  } catch (error) {
    const message = error.status === 413 ? "Input files can be up to 8 MiB each." : error.message;
    throw new Error("Could not register " + file.name + ". " + message, {cause:error});
  }
}
function draftJobName() {
  const input = el("job-name");
  const label = input.value.trim();
  const invalid = [...label].length > 64 || /\p{Cc}/u.test(input.value);
  const issue = invalid ? "Enter up to 64 characters without control characters." : "";
  input.setCustomValidity(issue);
  if (issue) input.setAttribute("aria-invalid","true");
  else input.removeAttribute("aria-invalid");
  el("job-name-error").textContent = issue;
  return label;
}

el("job-name").oninput = () => {
  draftJobName();
  clearEstimate();
  updateJobSummary();
};

function updateJobSummary() {
  const summary = el("client-job-summary");
  if (!summary) return;
  try {
    const {job} = selectedJobDefinition();
    const {asset} = job.quote;
    const label = el("job-name").value.trim();
    const title = label ? label + " · " : "";
    summary.replaceChildren(`${title}${job.tasks.length} ${job.tasks.length === 1 ? "task" : "tasks"} · up to ${job.concurrency} in parallel · Pool ${job.pool}`);
    summary.append(element("span",billingBasis(job.quote) || assetNames.get(asset) || asset,"summary-spending"));
  } catch (error) {
    summary.textContent = error.message;
  }
  updateSubmitAction();
}

const workloadNames = new Map([
  ["line-stats", "Text statistics"],
  ["wav-flac", "WAV to FLAC conversion"],
  ["vector-add", "GPU vector addition"],
  ["embeddings", "GPU text embeddings"],
]);
const workloadName = kind => workloadNames.get(kind) ?? kind;
const templateKey = template => template.kind + "/" + template.version;
function chosenTemplate() {
  return templates.find(template => templateKey(template) === el("catalog").value);
}
function gpuProfileIssue(profile) {
  if (profile?.qualified === true) return "";
  return profile?.reason ?? "The pool has not reported a qualified GPU execution profile.";
}
function gpuResultsEnabled(job) {
  const profile = dispatchProfiles?.["runsc-nvidia-v1"];
  return job?.template === "vector-add" && job.template_version === 1 &&
    profile?.qualified === true && profile.gpu_results === true;
}
function billingBasis(quote) {
  if (quote.asset === "owner") return "No compute charge";
  if (quote.meter === "gpu-result-v1") return "1 credit per completed job, split across verified tasks. No charge for GPU time or CPU time.";
  if (quote.meter === "cpu-v3") return "Measured CPU time with a 1 credit minimum per job, split across tasks. Only accepted results are charged.";
  return "";
}
function changeFunding(job) {
  const gpu = job.resources.gpus > 0;
  job.quote.cpu_rate = job.quote.gpu_rate = 0;
  job.quote.budget = 1_000_000;
  delete job.quote.gpu_board;
  delete job.quote.gpu_overflow;
  if (gpu) delete job.quote.hardware_class;
  job.quote.meter = gpu ? "gpu-result-v1" : "cpu-v3";
}
function gpuDraftIssue(job) {
  if (job?.quote && job.quote.asset !== "contribution") return "Choose contribution credits and review the spending limit. Every job needs a credit reservation.";
  const template = templates.find(template => template.kind === job?.template && template.version === job?.template_version);
  if (job?.resources?.gpus > 0 || job?.isolation === "runsc-nvidia-v1" || template?.max.gpus > 0) {
    const issue = gpuProfileIssue(dispatchProfiles?.["runsc-nvidia-v1"]);
    if (issue) return issue + " Choose a CPU workload to continue.";
    if (!gpuResultsEnabled(job)) return "This workload needs a pool with fixed-price GPU results enabled.";
    const q = job.quote;
    if (q?.meter !== "gpu-result-v1" || q.cpu_rate !== 0 || q.gpu_rate !== 0 || q.gpu_board || q.gpu_overflow) {
      return "Choose the fixed GPU result price. Billing by GPU activity is unavailable.";
    }
    if (job.retries !== 0) return "Set retries to zero for fixed-price GPU jobs.";
    if (job.timeout_s > 180) return "Set the GPU timeout to at most 180 seconds.";
  }
  return "";
}
const wavInputHelp = el("input-format").textContent;
function showTemplateInfo(template) {
  const wav = template?.kind === "wav-flac";
  const sample = el("sample-input");
  const vector = template?.kind === "vector-add";
  const embeddings = template?.kind === "embeddings";
  sample.hidden = !wav && !vector && !embeddings && template?.kind !== "line-stats";
  sample.textContent = wav ? "Use sample WAV" : vector ? "Use sample offsets" : "Use sample text file";
  el("input").accept = wav ? ".wav,audio/wav,audio/x-wav" : vector ? ".json,application/json" : "";
  el("input-format").hidden = !(wav || vector || embeddings);
  el("input-format").textContent = vector
    ? "Provide two integer offsets in a JSON file, such as [-7,5]. The client checks the returned sum. Your own GPU is free."
    : embeddings ? "Your own qualified GPU · No charge. Provide up to 32 KiB of UTF-8 text per file. The client checks the vector format and norm only."
    : wavInputHelp;
  el("wav-options").hidden = !wav;
  el("catalog-info").textContent = template
    ? [template.max.gpus ? "GPU workload" : "CPU workload",
      template.publisher, template.license, "Up to " + template.timeout_s + " seconds"].join(" · ")
    : "No approved workloads available.";
}
const draftControls = {
  "job-pool": ["pool"],
  "job-pool-name": ["pool"],
  "job-asset": ["quote", "asset"],
  "job-cpu": ["resources", "cpu_millis"],
  "job-ram": ["resources", "ram_mib"],
  "job-vram": ["gpu_vram_mib"],
  "job-scratch": ["resources", "scratch_mib"],
  "job-timeout": ["timeout_s"],
  "job-start-delay": ["max_start_delay_s"],
  "job-concurrency": ["concurrency"],
  "job-retries": ["retries"],
};
let poolAccess = [];
let poolListStatus = "loading";
let poolRequest;
const poolFitLabels = {
  funding_unavailable: "This payment method is disabled for dispatch.",
  reported_match: "A recent provider report matches this workload. Resource availability and payment are checked at dispatch.",
  owned_runtime_unavailable: "A machine you own in this pool reported a runtime problem. Open Diagnostics in Machine Console to check what failed.",
  no_recent_report: "No recent provider report matches the selected pool and payment method. Try another pool or check your machine connection.",
  no_policy_match: "Recent providers in this pool did not match this draft. Check the workload, resource limits, timing, and rate.",
  sample_inconclusive: "Pool compatibility could not be confirmed from the available reports. Check again before submitting.",
};
function poolChoices(asset) {
  return poolAccess.filter(pool => asset === "owner" ? pool.own_machines : pool.membership);
}
function onlyPool(asset) {
  const choices = poolChoices(asset);
  return choices.length === 1 ? choices[0].name : "";
}
function setPoolControls(job) {
  const asset = job?.quote?.asset;
  const choices = poolChoices(asset);
  const picker = el("job-pool");
  const name = job?.pool ?? "";
  const unlisted = name && !choices.some(pool => pool.name === name);
  picker.replaceChildren(new Option("Choose a pool",""), ...choices.map(pool => new Option(pool.name,pool.name)));
  if (unlisted) picker.append(new Option(`${name} · ${poolListStatus === "ready" ? "unlisted" : "unconfirmed"}`,name));
  picker.value = name;
  picker.disabled = !job || (!choices.length && !name);
  el("job-pool-name").value = name;
  el("job-pool-name").disabled = !job;
  el("job-pool-manual").hidden = !job || (asset !== "owner" && poolListStatus === "ready");
  const help = el("job-pool-help");
  if (poolListStatus === "loading") help.textContent = "Checking your pool access…";
  else if (poolListStatus === "failed") help.textContent = "Could not confirm pool access. Refresh the list before choosing a pool.";
  else if (unlisted && asset !== "owner") help.textContent = "Your account does not have a listed membership for this pool. Choose a listed pool or ask your pool operator.";
  else if (unlisted) help.textContent = "Your machines have yet to report this pool. Estimate job cost to check recent reports.";
  else if (choices.length) help.textContent = "Estimate job cost to check whether a recent provider report matches this workload.";
  else if (asset === "owner") help.textContent = "Your machines have yet to report a pool for no-charge jobs. Check machine sharing or choose another payment method.";
  else help.textContent = "Your account has no listed pool memberships. Ask your pool operator for access.";
}
function refreshJobPools() {
  if (poolRequest) return poolRequest;
  poolRequest = (async () => {
    try {
      const data = await (await request("/pools")).json();
      if (!Array.isArray(data.pools)) throw Error("Invalid pool list");
      poolAccess = data.pools;
      poolListStatus = "ready";
    } catch {
      poolListStatus = "failed";
    }
    let job;
    try { job = parseJobJson(el("job").value); } catch { /* Keep the raw editor available. */ }
    if (job && !job.pool && el("job").value === generatedJobText) {
      const pool = onlyPool(job.quote.asset);
      if (pool) {
        job.pool = pool;
        generatedJobText = el("job").value = display(job);
        clearEstimate();
        updateJobSummary();
      }
    }
    setPoolControls(job);
  })().finally(() => { poolRequest = undefined; });
  return poolRequest;
}
el("job-pool-refresh").onclick = action(async () => {
  const control = el("job-pool-refresh");
  el("job-pool-help").textContent = "Refreshing pool access…";
  control.disabled = true;
  try { await refreshJobPools(); } finally { control.disabled = false; }
});
function showPriceError(field, message) {
  el(field.id + "-error").textContent = message;
  if (message) el(field.id).setAttribute("aria-invalid","true");
  else el(field.id).removeAttribute("aria-invalid");
}
function readPriceField(field) {
  const value = parseDecimalPrice(el(field.id).value,field.maximum);
  const error = value == null
    ? `Enter a ${field.label.toLowerCase()} from 0 to ${formatMillionths(field.maximum,false)} with up to six decimal places.`
    : field.key === "budget" && el("job-asset").value === "contribution" && value < 1_000_000n
      ? "Set a cap of at least 1 credit per job."
    : value > BigInt(Number.MAX_SAFE_INTEGER) && typeof JSON.rawJSON !== "function"
      ? "This browser cannot send a spending cap of this size exactly. Use Job batches or update your browser."
      : "";
  return {value,error};
}
function priceFieldIssue() {
  for (const field of priceFields) {
    if (el(field.id).disabled) continue;
    const {error} = readPriceField(field);
    if (error) return {field,error};
  }
  return null;
}
function setPriceControls(job, mode) {
  const asset = job?.quote?.asset;
  const paid = asset === "contribution" || asset === "purchased-usd";
  const unit = asset === "purchased-usd" ? "USD" : "credits";
  el("job-pricing").hidden = !paid;
  const fixed = job?.quote?.meter === "gpu-result-v1";
  el("job-price-help").textContent = [paid && billingBasis(job.quote), "The cap covers all attempts in one run. Use up to six decimal places."].filter(Boolean).join(" ");
  el("job-rate").parentElement.hidden = fixed;
  for (const field of priceFields) {
    const input = el(field.id);
    input.disabled = !paid || (fixed && field.key === "cpu_rate");
    el(field.id + "-label").textContent = `${field.label} (${unit}${field.key === "cpu_rate" ? " per CPU-second" : ""})`;
    if (mode) {
      const value = job?.quote?.[field.key];
      input.value = mode === "read" && (typeof value === "bigint" || Number.isSafeInteger(value))
        ? formatMillionths(value,false) : "";
      showPriceError(field,"");
    }
  }
}
for (const field of priceFields) {
  el(field.id).oninput = action(() => {
    const {value,error} = readPriceField(field);
    showPriceError(field,error);
    if (!error) {
      const job = parseJobJson(el("job").value);
      job.quote[field.key] = value <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(value) : value;
      el("job").value = display(job);
    }
    clearEstimate();
    updateJobSummary();
  });
}
function wavProfiles(job) {
  if (job?.template !== "wav-flac" || !Array.isArray(job.tasks) || !job.tasks.length ||
      job.tasks.some(task => task?.parameters?.kind !== "wav-flac")) return null;
  return new Set(job.tasks.map(task => task.parameters.compression));
}
function setDraftControls(priceMode) {
  let job;
  try { job = parseJobJson(el("job").value); } catch { /* Keep the raw editor available. */ }
  const t = chosenTemplate();
  el("job-vram-field").hidden = !(job?.resources?.gpus > 0);
  const gpu = job?.resources?.gpus > 0;
  const asset = el("job-asset");
  const credits = asset.querySelector('[value="contribution"]');
  credits.disabled = gpu && !gpuResultsEnabled(job);
  credits.textContent = gpu ? "Contribution credits · Fixed GPU result · 1 credit per job" : "Contribution credits";
  el("job-retries").max = gpu ? (job?.quote?.meter === "gpu-result-v1" ? 0 : 2) : 3;
  for (const [id, path] of Object.entries(draftControls)) {
    if (id === "job-pool" || id === "job-pool-name") continue;
    const control = el(id);
    const value = id === "job-vram" && job?.resources?.gpus > 0
      ? (job.gpu_vram_mib ?? 4096)
      : path.reduce((entry, key) => entry?.[key], job);
    const paidGpuUnsupported = id === "job-asset" && credits.disabled && job?.quote?.asset === "owner";
    control.value = value ?? "";
    control.disabled = value == null || Boolean(paidGpuUnsupported);
  }
  const profiles = wavProfiles(job);
  const profile = el("wav-profile");
  profile.disabled = !profiles;
  profile.value = profiles?.size === 1 ? String(profiles.values().next().value) : "";
  setPoolControls(job);
  setPriceControls(job,priceMode);
  if (t) {
    for (const [id, key] of [["job-cpu", "cpu_millis"], ["job-ram", "ram_mib"], ["job-scratch", "scratch_mib"]]) {
      el(id).max = t.max[key];
    }
    el("job-timeout").max = t.timeout_s;
  }
}
for (const [id, path] of Object.entries(draftControls)) {
  el(id).onchange = action(() => {
    const job = parseJobJson(el("job").value);
    const control = el(id);
    const number = control.type === "number";
    if (id !== "job-pool" && id !== "job-pool-name" && (!control.value.trim() || (number && (!control.checkValidity() || !Number.isSafeInteger(control.valueAsNumber))))) {
      setDraftControls();
      throw Error("Enter a valid value for " + control.labels[0].firstChild.textContent.trim() + ".");
    }
    const assetBefore = job.quote.asset;
    const target = path.length === 1 ? job : job[path[0]];
    target[path.at(-1)] = number ? control.valueAsNumber : control.value.trim();
    const assetChanged = id === "job-asset" && job.quote.asset !== assetBefore;
    if (assetChanged) changeFunding(job);
    if (id === "job-asset" && poolListStatus === "ready" && !poolChoices(job.quote.asset).some(pool => pool.name === job.pool)) {
      job.pool = onlyPool(job.quote.asset);
    }
    el("job").value = display(job);
    setDraftControls(assetChanged ? (job.quote.asset === "contribution" ? "read" : "clear") : undefined);
    clearEstimate();
    updateJobSummary();
  });
}

let generatedJobText = "";
el("wav-profile").onchange = action(() => {
  const job = parseJobJson(el("job").value);
  const value = el("wav-profile").value;
  if (!wavProfiles(job) || !/^[0-8]$/.test(value)) return;
  for (const task of job.tasks) task.parameters.compression = Number(value);
  el("job").value = display(job);
  clearEstimate();
  updateJobSummary();
});
function makeJob() {
  clearEstimate();
  const t = chosenTemplate();
  if (sampleInput && t?.kind !== sampleInput.kind) {
    el("input").value = "";
    sampleInput = null;
    updateInput();
  }
  showTemplateInfo(t);
  if (!t) { el("job").value = ""; setDraftControls("read"); updateJobSummary(); return; }
  const params = {kind:t.kind};
  if (t.kind === "wav-flac") params.compression = 5;
  if (t.kind === "vector-add") Object.assign(params, {elements:1024, seed:1});
  if (t.kind === "embeddings") params.max_tokens = 64;
  generatedJobText = el("job").value = display({version:1, confidentiality:"recipient-encrypted", template:t.kind, template_version:t.version,
    tasks:[{input_sha256:"", parameters:params}], concurrency:1, retries:0, timeout_s:Math.min(180,t.timeout_s), max_start_delay_s:120,
    resources:{cpu_millis:Math.min(1000,t.max.cpu_millis), ram_mib:Math.min(t.max.gpus?4096:256,t.max.ram_mib), scratch_mib:Math.min(t.max.gpus?256:8,t.max.scratch_mib), gpus:t.max.gpus},
    ...(t.max.gpus ? {gpu_vram_mib:4096} : {}),
    pool:onlyPool("owner"), isolation:t.max.gpus?"runsc-nvidia-v1":"runsc-cpu-v1",
    quote:{asset:"contribution", meter:t.max.gpus?"gpu-result-v1":"cpu-v3", cpu_rate:0, gpu_rate:0, budget:1_000_000}, max_output_bytes:t.output_bytes});
  setDraftControls("read");
  updateJobSummary();
}
const resolveLocalStart = async start => (await request("/resolve-schedule-time", "POST", start)).json();
const jobTiming = scheduleTiming.build("", scheduleTiming.createState(), resetPreview, resolveLocalStart);
const editTiming = scheduleTiming.build("edit-", scheduleTiming.createState(), resetEditPreview, resolveLocalStart);
el("job-timing-fields").append(jobTiming.element);
el("edit-timing-fields").append(editTiming.element);
function scheduleOptions(prefix, kind) {
  if (kind !== "cron") return {max_active_runs:1, catch_up_count:0, catch_up_age_s:0};
  const maxActive = el(prefix + "max-active");
  const count = el(prefix + "catch-count");
  const age = el(prefix + "catch-age");
  if ([maxActive, count, age].some(input => !input.validity.valid || !Number.isInteger(input.valueAsNumber))) {
    throw new Error("Enter valid whole numbers for active runs and catch-up limits.");
  }
  if ((count.valueAsNumber === 0) !== (age.valueAsNumber === 0)) {
    throw new Error("Set both catch-up limits or leave both at zero.");
  }
  return {max_active_runs:maxActive.valueAsNumber, catch_up_count:count.valueAsNumber, catch_up_age_s:age.valueAsNumber};
}
function updateTimingFields(prefix = "") {
  const kind = el(prefix + "timing").value;
  (prefix ? editTiming : jobTiming).setKind(kind);
  el(prefix + "recurring").hidden = kind !== "cron";
}
async function previewDates(timing, target) {
  const dates = await (await request("/preview", "POST", timing)).json();
  if (!dates.length) throw new Error("Choose a time that is still in the future.");
  const preview = el(target);
  const title = element("h3", dates.length === 1 ? "Eligible start time" : "Upcoming runs");
  const list = document.createElement("ol");
  for (const date of dates.slice(0, 10)) list.append(element("li", scheduleTiming.previewLabel(date, timing)));
  title.tabIndex = -1;
  preview.replaceChildren(title, list);
  preview.hidden = false;
  return dates;
}
function element(tag, text, className) {
  const node = document.createElement(tag);
  if (text != null) node.textContent = text;
  if (className) node.className = className;
  return node;
}
function metric(label, value, detail) {
  const card = element("div", null, "metric");
  card.append(element("span", label), element("strong", value));
  if (detail) card.append(element("small", detail));
  return card;
}
const resultStates = new Map([
  ["queued", ["Queued", "neutral"]],
  ["leased", ["Assigned to provider", "neutral"]],
  ["started", ["Running", "neutral"]],
  ["awaiting_delivery", ["Awaiting download", "warning"]],
  ["ready_to_collect", ["Ready to collect", "good"]],
  ["output_unavailable", ["Output unavailable", "warning"]],
  ["accepted", ["Result verified", "good"]],
  ["cancel_requested", ["Cancellation requested", "warning"]],
  ["termination_unconfirmed", ["Waiting for stop confirmation", "warning"]],
  ["cancelled", ["Canceled", "neutral"]],
  ["terminated", ["Stopped", "neutral"]],
  ["recovering", ["Waiting for provider", "warning"]],
  ["expired", ["Start deadline passed", "warning"]],
  ["completed_uncollected", ["Download window closed", "warning"]],
  ["failed", ["Failed", "bad"]],
]);
function taskStatus(task) {
  if (task.stage) return task.stage;
  if (task.state !== "leased") return task.state;
  return ["started", "cancel_requested", "termination_unconfirmed", "recovering"].includes(task.attempt_state) ?
    task.attempt_state : task.state;
}
function displayTaskCounts(job) {
  const states = {...job.task_states};
  if (job.recovering_tasks > 0) {
    states.leased = (states.leased ?? 0) - job.recovering_tasks;
    states.recovering = job.recovering_tasks;
  }
  return Object.entries(states).filter(([,count]) => count > 0);
}
function readableCode(code) {
  if (!code) return "Unavailable";
  const words = code.replaceAll("_", " ");
  return words[0].toUpperCase() + words.slice(1);
}
function resultBadge(state) {
  const badge = element("span",null,"badge");
  setResultBadge(badge,state);
  return badge;
}
function setResultBadge(badge,state) {
  const [label, tone] = resultStates.get(state) ?? [readableCode(state), "neutral"];
  setJobText(badge,label);
  badge.dataset.tone = tone;
}
function recordButton(label, fullId, handler) {
  const button = buttonFor(label, handler);
  button.className = "secondary";
  button.setAttribute("aria-label", label + " " + fullId);
  return button;
}
let selectedView = 0;
let selectedDownload = 0;
let selectedJob = null;
let jobPoll;
let jobRead;
let jobInspection;
const downloading = new Set();
const interruptedDownloads = new Set();
let resultBatch;
let previewUrl;

function clearOutput() {
  el("output").hidden = true;
  el("output").replaceChildren();
  if (previewUrl) URL.revokeObjectURL(previewUrl);
  previewUrl = null;
}
async function showJob(id, {focus = true, readyOnly = false, taskFilter = readyOnly ? "ready" : "all"} = {}) {
  const view = ++selectedView;
  stopJobInspection();
  if (el("batch-job-inspector").hidden) selectedJob = id;
  el("detail").replaceChildren(element("p", "Loading tasks…"));
  clearOutput();
  try {
    await loadJob(id, view, [null], taskFilter);
  } catch (error) {
    if (view !== selectedView) return;
    el("detail").replaceChildren(element("p", "Could not load job details. Try again."),
      buttonFor("Retry loading job", () => showJob(id, {taskFilter})));
    throw error;
  }
  if (focus && view === selectedView) el("detail").focus();
}

function queueFinding(job) {
  if (!job?.task_states?.queued || job.cancelled) return null;
  return job.pending_reason ? readableCode(job.pending_reason) : null;
}

function startDeadlineText(when) {
  return Number.isFinite(Date.parse(when)) ? "Start by " + startDeadlineFormat.format(new Date(when)) : "";
}

const queueActions = new Map([
  ["insufficient_available_funds", ["View balances", "account-usage"]],
  ["daily_spending_cap", ["View spending allowances", "account-usage"]],
  ["monthly_spending_cap", ["View spending allowances", "account-usage"]],
  ["owned_machine_required", ["Find compute", "capacity-workspace"]],
  ["pool_access_required", ["Find compute", "capacity-workspace"]],
  ["offer_pool_access_unavailable", ["Find compute", "capacity-workspace"]],
  ["usd_authorization_unavailable", ["Find compute", "capacity-workspace"]],
  ["provider_policy_denied", ["Find compute", "capacity-workspace"]],
]);
const fundingLabels = new Map([
  ["insufficient_available_funds", "Available balance"],
  ["job_spending_cap", "Remaining job allowance"],
  ["daily_spending_cap", "Remaining daily allowance"],
  ["monthly_spending_cap", "Remaining monthly allowance"],
]);

function queueFundingRows(job) {
  const funding = job.pending_funding;
  const label = fundingLabels.get(job.pending_reason_code);
  if (!funding || !label) return [];
  return [
    ["Required reservation", formatAmount(funding.asset, funding.required_base_units)],
    [label, formatAmount(funding.asset, funding.remaining_base_units)],
  ];
}

function renderQueueFinding(job) {
  if (!job?.task_states?.queued || job.cancelled) return null;
  const message = queueFinding(job);
  const runtimeUnavailable = job.queue_capacity?.status === "owned_runtime_unavailable";
  const panel = element("section", null, "flow-step queue-finding");
  panel.append(element("h3", message ? "Last dispatch finding" : "Waiting for assignment"),
    element("p", message ?? (runtimeUnavailable ? poolFitLabels.owned_runtime_unavailable
      : "The pool has no specific dispatch finding for the queued tasks.")));
  if (runtimeUnavailable) {
    if (message) panel.append(element("p", poolFitLabels.owned_runtime_unavailable));
    panel.append(element("p", "Runtime update " + formatDate(job.queue_capacity.observed_at), "subtle"));
  }
  const deadline = startDeadlineText(job.first_start_deadline);
  if (deadline) {
    const time = element("time", deadline, "queue-deadline");
    time.dateTime = job.first_start_deadline;
    panel.append(time, element("p", "Queued tasks close if they miss their start deadline.", "subtle"));
  }
  const funding = message ? queueFundingRows(job) : [];
  if (funding.length) {
    const amounts = element("dl", null, "queue-funding");
    for (const [label, value] of funding) {
      amounts.append(element("dt", label), element("dd", value));
    }
    panel.append(amounts);
  }
  if (message && job.pending_reason_since) {
    panel.append(element("p", "Observed " + formatDate(job.pending_reason_since), "subtle"));
  }
  if (job.pending_reason_code === "job_spending_cap") {
    panel.append(element("p", "To change the cap, cancel remaining work before submitting a revised job.", "subtle"));
  }
  const action = message && queueActions.get(job.pending_reason_code);
  if (action) panel.append(buttonFor(action[0], () => openView(action[1], {fromQueue: {
    id: jobInspection.id,
    taskFilter: jobInspection.taskFilter,
    batch: el("batch-job-inspector").hidden ? null : batchReceipt?.id,
  }})));
  return panel;
}

function jobInspectorVisible() {
  return !el("job-history").hidden || (!el("batch-workspace").hidden && !el("batch-job-inspector").hidden);
}

function stopJobInspection() {
  if (resultBatch?.running && resultBatch.job === jobInspection?.id) resultBatch.pauseRequested = true;
  clearTimeout(jobPoll);
  jobRead?.abort();
  jobRead = undefined;
  jobInspection?.clearEvidence();
  jobInspection = undefined;
}

function watchJob(inspection) {
  clearTimeout(jobPoll);
  if (inspection !== jobInspection || !jobInspectorVisible() || document.hidden) return;
  const backoff = Math.min(120000, 15000 * 2**Math.min(inspection.failures,3));
  const pollDelay = inspection.watching || (inspection.pickupDeadline && inspection.failures) ? backoff : Infinity;
  const expiryDelay = !inspection.failures && inspection.pickupDeadline
    ? Math.max(500, inspection.pickupDeadline - Date.now() + 100)
    : Infinity;
  const delay = Math.min(pollDelay, expiryDelay);
  if (Number.isFinite(delay)) jobPoll = setTimeout(() => refreshJob(inspection), delay);
}

document.addEventListener("visibilitychange", () => {
  clearTimeout(jobPoll);
  if (!jobInspection) return;
  if (document.hidden) {
    jobRead?.abort();
    jobRead = undefined;
  } else if ((jobInspection.watching || jobInspection.pickupDeadline) && jobInspectorVisible()) {
    void refreshJob(jobInspection);
  }
});

async function reviewJobCopy(id, view, panel, trigger, missed = false) {
  const suffix = missed ? "?selection=missed" : "";
  panel.classList.add("job-copy-review");
  function notice(text, job) {
    notify(text);
    el("message").append(" ",buttonFor("View job", () => showJob(job)));
  }
  const review = jobCopyHistory.submissionReview({
    panel, trigger,
    key:"pool-job-copy-" + id + (missed ? "-missed" : ""),
    isCurrent:() => view === selectedView && panel.isConnected,
    read:async requestId => (await request("/submission/" + requestId)).json(),
    send:async requestId => (await request(`/job/${id}/copy${suffix}`, "POST", {request_id:requestId})).json(),
    reviewQuote,
    accepted:async (job, open) => {
      if (!open) return notice("New job submitted.", job);
      await showJob(job);
      notify("New job submitted.");
    },
    notify:() => notice("The job copy is unconfirmed. Open the original job to check its status.", id),
  });
  await review.open();

  async function reviewQuote() {
    const quote = await (await request(`/job/${id}/copy-quote${suffix}`, "POST")).json();
    if (!review.active()) return;
    if (missed && (quote.selection !== "missed" || !quote.source_tasks_preview?.length)) {
      throw Error("The coordinator did not confirm a failed or missed task selection. No job was submitted.");
    }
    const asset = quote.asset;
    const title = missed ? "Review failed or missed tasks" : "Review job copy";
    const newJob = asset === "owner" ? "This creates a new job on your own machines." : "This creates a new job with a separate spending cap.";
    panel.setAttribute("aria-label",title);
    const definition = element("dl", null, "usage-breakdown");
    for (const [label, value] of [
      ["Workload", workloadName(quote.template) + " · version " + quote.template_version],
      ["Pool", quote.pool],
      ["Tasks", quote.tasks + " · up to " + quote.concurrency + " in parallel"],
      ...(missed ? [["Original task numbers", quote.source_tasks_preview.join(", ")
        + (quote.tasks > quote.source_tasks_preview.length ? ` and ${quote.tasks - quote.source_tasks_preview.length} more` : "")]] : []),
      ["Per task", `${quote.resources.cpu_millis / 1000} CPU cores · ${quote.resources.ram_mib} MiB RAM · ${quote.resources.scratch_mib} MiB scratch`],
      ["Runtime", `${quote.isolation} · up to ${quote.timeout_s} seconds per task · ${quote.retries} retries`],
      ["Billing meter", billingBasis(quote) || quote.meter],
      ["Maximum per attempt", formatAmount(asset, quote.maximum_per_attempt)],
      ["Spending cap", formatAmount(asset, quote.budget)],
    ]) definition.append(element("dt", label), element("dd", value));
    panel.replaceChildren(
      element("h3",title),
      element("p", missed ? newJob + " It runs only tasks that failed, missed their start deadline, or ended without a collected output." : "The copy runs when eligible and uses the original input digests. The original job and any schedule keep their existing state."),
      definition,
    );
    const actions = element("div", null, "actions");
    const funding = quoteFundingPanel(quote, asset);
    if (funding) panel.append(funding);
    if (quote.dispatch_profile_qualified && quote.affordable_first_attempt) {
      const create = buttonFor(review.label(), async () => {
        create.disabled = true;
        try { await review.submit(); } finally { create.disabled = false; }
      });
      actions.append(create);
    } else if (!quote.dispatch_profile_qualified) panel.append(element("p", "This runtime profile is unavailable on the coordinator."));
    else if (!funding) panel.append(element("p", "The current balance or spending cap cannot cover the first attempt."));
    const close = buttonFor("Close review", review.close);
    close.className = "secondary";
    actions.append(close);
    panel.removeAttribute("aria-busy");
    panel.append(actions);
    panel.hidden = false;
    panel.focus();
  }
}

function jobIdentity(job) {
  const identity = element("div",null,"job-identity");
  identity.append(element("bdi",job.label || workloadName(job.template),"job-display-name"));
  if (job.label) identity.append(element("small",workloadName(job.template),"subtle"));
  return identity;
}

function jobNameEditor(id, view, job, title, workload) {
  const editor = element("details",null,"job-name-editor");
  const summary = element("summary","Edit job name");
  const form = element("form");
  const field = element("label","Job name");
  const input = element("input");
  input.maxLength = 128;
  input.placeholder = "Use batch or workload name";
  input.value = job.custom_label ?? "";
  input.setAttribute("aria-describedby","local-job-name-help");
  field.append(input);
  const help = element("p","Use up to 64 characters. Leave blank for the batch or workload name.","subtle");
  help.id = "local-job-name-help";
  const save = element("button","Save job name","secondary");
  save.type = "submit";
  const note = element("p",null,"subtle");
  note.setAttribute("role","status");
  form.append(field,help,save,note);
  editor.append(summary,form);
  summary.onclick = () => {
    if (!editor.open) {
      input.value = job.custom_label ?? "";
      note.textContent = "";
    }
  };
  form.onsubmit = async event => {
    event.preventDefault();
    const label = input.value.trim();
    if ([...label].length > 64) {
      note.textContent = "Enter a name of up to 64 characters.";
      input.focus();
      return;
    }
    save.disabled = true;
    try {
      const result = await (await request("/job/" + id + "/label","PUT",{label})).json();
      if (view !== selectedView || !editor.isConnected) return;
      Object.assign(job,result);
      const type = workloadName(job.definition?.template);
      title.textContent = result.label || type || "Job details";
      workload.textContent = result.label ? type ?? "" : "";
      input.value = result.custom_label ?? "";
      editor.open = false;
      summary.focus();
      syncJobProgress(id,job);
      notify("Job name saved.");
    } catch (error) {
      if (view === selectedView) note.textContent = error.message;
    } finally { save.disabled = false; }
  };
  return editor;
}

async function loadJob(id, view, pages, taskFilter) {
  jobRead?.abort();
  const read = new AbortController();
  jobRead = read;
  const timeout = setTimeout(() => read.abort(),8000);
  const after = pages.at(-1);
  const query = new URLSearchParams();
  if (after) query.set("after",after);
  if (taskFilter === "ready") query.set("ready_only","true");
  if (taskFilter === "attention") query.set("needs_attention","true");
  if (Number.isInteger(taskFilter)) query.set("task_number",taskFilter);
  const path = "/job/" + id + (query.size ? "?" + query : "");
  try {
    const data = await (await request(path,"GET",undefined,undefined,{},read.signal)).json();
    if (view !== selectedView || jobRead !== read) return;
    if (!Array.isArray(data.tasks) || !data.detail) throw Error("Job status did not include task details.");
    jobInspection ??= openJobInspection(id,view,pages,taskFilter);
    jobInspection.pages = pages;
    jobInspection.taskFilter = taskFilter;
    jobInspection.paint(data);
    watchJob(jobInspection);
    return true;
  } catch (error) {
    if (view === selectedView && jobRead === read) throw error;
  } finally {
    clearTimeout(timeout);
    if (jobRead === read) jobRead = undefined;
  }
}

async function refreshJob(inspection, replace = false, pages = inspection.pages, taskFilter = inspection.taskFilter) {
  if (inspection !== jobInspection || (jobRead && !replace)) return false;
  try {
    return await loadJob(inspection.id,inspection.view,pages,taskFilter) && inspection === jobInspection;
  } catch (error) {
    if (inspection !== jobInspection) return;
    if ([401,403,404].includes(error.status)) {
      const detail = el("detail");
      const restoreFocus = el("job-inspector").contains(document.activeElement);
      if (error.status === 401 || resultBatch?.job === inspection.id) releaseResultBatch();
      stopJobInspection();
      if (selectedJob === inspection.id) selectedJob = null;
      clearOutput();
      const message = error.status === 401
        ? "This client session expired. Unlock it again to see your jobs."
        : "This job is unavailable. Check the ID and the account that submitted it.";
      detail.replaceChildren(element("h2","Job unavailable"),element("p",message));
      if (restoreFocus) detail.focus();
      return;
    }
    inspection.freshness.textContent = "Live update unavailable · Last checked " + inspection.checked;
    inspection.freshness.dataset.stale = "true";
    inspection.failures++;
    watchJob(inspection);
    return false;
  }
}

function openJobInspection(id, view, pages, initialFilter) {
  const detail = el("detail");
  const job = {};
  const name = element("bdi",null,"job-display-name");
  const heading = element("h2");
  heading.append(name);
  const workload = element("p",null,"subtle job-name-workload");
  const freshness = element("p",null,"subtle local-job-freshness");
  const progress = element("p",null,"local-job-progress");
  progress.setAttribute("role","status");
  const queue = element("div");
  const stops = element("p",null,"job-stop-status");
  stops.setAttribute("role","status");
  const toolbar = element("div",null,"job-actions");
  const copyPanel = element("section",null,"flow-step");
  copyPanel.hidden = true;
  copyPanel.tabIndex = -1;
  const navigation = element("nav",null,"actions");
  navigation.setAttribute("aria-label","Task pages");
  const previous = buttonFor("Previous tasks",() => changePage(inspection.pages.slice(0,-1)));
  let nextAfter;
  const next = buttonFor("Next tasks",() => changePage(inspection.pages.concat(nextAfter)));
  navigation.append(previous,next);
  const filters = element("div",null,"actions task-filters");
  filters.setAttribute("role","group");
  filters.setAttribute("aria-label","Filter tasks");
  const taskButtons = [["all","All tasks"],["ready","Ready to collect"],["attention","Needs attention"]].map(([filter,label]) => {
    const control = buttonFor(label,() => refreshJob(inspection,true,[null],filter));
    filters.append(control);
    return {filter,control};
  });
  const taskHeading = element("h3","Tasks","local-task-heading");
  taskHeading.tabIndex = -1;
  const taskLookup = attemptActivity.taskLookup(async number => {
    if (!await refreshJob(inspection,true,[null],number)) return false;
    const result = list.querySelector("article h3") ?? taskHeading;
    result.tabIndex = -1;
    result.focus();
    return true;
  },Number.isInteger(initialFilter) ? initialFilter : null);
  async function changePage(nextPages) {
    if (await refreshJob(inspection,true,nextPages)) taskHeading.focus();
  }
  const list = element("div",null,"task-list");
  const empty = element("p","No tasks on this page.");
  list.append(empty);
  const cards = new Map();
  let queueKey;
  const inspection = {id, view, pages, taskFilter:"all", freshness, checked:"", watching:false, failures:0, paint,
    clearEvidence() {
      for (const card of cards.values()) card.clearEvidence();
    },
  };
  const pickup = resultBatchControls({
    target: () => ({job:id}),
    startPickup: () => collectReadyFiles({job:id},[{id}]),
    readyCount: () => job.ready_to_collect,
  });
  inspection.paintPickup = pickup.paint;
  const refresh = buttonFor("Refresh tasks",() => refreshJob(inspection,true));
  const cancel = element("button","Request cancellation","secondary job-cancel");
  cancel.type = "button";
  const cancellationNotice = element("p",null,"subtle job-cancellation-notice");
  cancellationNotice.setAttribute("role","status");
  cancellationNotice.hidden = true;
  const cancellationControl = attemptActivity.cancellationControl({
    button:cancel, notice:cancellationNotice, refreshButton:refresh,
    isCurrent:() => inspection === jobInspection && detail.contains(cancel),
    write:async signal => (await request("/job/" + id + "/cancel","POST",{},undefined,{},signal)).json(),
    refresh:() => refreshJob(inspection,true),
  });
  const copy = buttonFor("Duplicate job",async () => {
    copy.disabled = true;
    try { await reviewJobCopy(id,view,copyPanel,copy); }
    finally { copy.disabled = false; }
  });
  const rerun = buttonFor("Run failed or missed tasks", async () => {
    if (!job.can_run_missed) return;
    rerun.disabled = true;
    try { await reviewJobCopy(id,view,copyPanel,rerun,true); } finally { rerun.disabled = false; }
  });
  rerun.hidden = true;
  rerun.className = "secondary";
  rerun.onblur = () => { rerun.hidden = !job.can_run_missed; };
  const usage = buttonFor("View job usage", () => openView("account-usage", {usageJob:id}));
  usage.className = "secondary";
  toolbar.append(refresh,usage,copy,rerun,cancel);
  const copyHistory = jobCopyHistory.create(jobId => showJob(jobId));
  const scheduleOrigin = scheduleTiming.jobOrigin(action(async schedule => {
    showView("schedule-workspace");
    await Promise.all([openSchedule(schedule,{focus:true}), !scheduleListLoaded && loadSchedules()]);
  }));
  const copySource = element("div",null,"actions job-copy-source");
  copySource.hidden = true;
  const copySourceLabel = element("span",null,"subtle");
  const openCopySource = buttonFor("View source job",() => {
    if (job.copy_source?.job) return showJob(job.copy_source.job);
  });
  openCopySource.className = "secondary";
  copySource.append(copySourceLabel,openCopySource);
  detail.replaceChildren(heading,workload,element("p",id,"record-id"),copySource,progress,freshness,
    jobNameEditor(id,view,job,name,workload),queue,stops,scheduleOrigin.panel,copyHistory.panel,toolbar,cancellationNotice,copyPanel,pickup.panel,filters,taskLookup,taskHeading,list,navigation);
  queue.addEventListener("focusout",() => queueMicrotask(paintQueue));

  function paintQueue() {
    if (queue.contains(document.activeElement)) return;
    const key = JSON.stringify([job.task_states?.queued,job.cancelled,job.pending_reason,
      job.pending_reason_code,job.pending_reason_since,job.pending_funding,job.first_start_deadline,job.queue_capacity]);
    if (key === queueKey) return;
    const finding = renderQueueFinding(job);
    queue.replaceChildren(...(finding ? [finding] : []));
    queueKey = key;
  }

  function paint(data) {
    Object.assign(job,data.detail,{queue_capacity:data.detail.queue_capacity ?? null});
    copyHistory.update(data.detail);
    scheduleOrigin.update(data.detail?.scheduled_run);
    copySource.hidden = !job.copy_source?.job;
    if (!copySource.hidden) {
      const caption = job.copy_source.selection === "missed" ? "Rerun of " : "Duplicate of ";
      setJobText(copySourceLabel,caption + (job.copy_source.label || "an earlier job"));
    }
    rerun.hidden = !job.can_run_missed && document.activeElement !== rerun;
    rerun.setAttribute("aria-disabled",String(!job.can_run_missed));
    pickup.paint();
    syncJobProgress(id,data.detail);
    const tasks = data.tasks;
    const cancellation = job.cancellation;
    const hasOpenTasks = tasks.some(task => ["queued","leased","awaiting_delivery"].includes(task.state));
    cancellationControl.update(job,cancellation?.can_request ?? (!job.cancelled && hasOpenTasks));
    const notices = [];
    if (job.cancelled) notices.push("Cancellation recorded.");
    if (cancellation?.awaiting_provider) notices.push(`${cancellation.awaiting_provider} awaiting provider stop confirmation.`);
    if (cancellation?.unconfirmed) notices.push(`Stop unconfirmed for ${cancellation.unconfirmed} ${cancellation.unconfirmed === 1 ? "attempt" : "attempts"}.`);
    stops.hidden = !notices.length;
    stops.dataset.pending = String(Boolean(cancellation?.awaiting_provider || cancellation?.unconfirmed));
    setJobText(stops,notices.join(" "));
    const type = workloadName(job.definition?.template);
    setJobText(name,job.label || type || "Job details");
    setJobText(workload,job.label ? type ?? "" : "");
    paintQueue();

    const taskIds = new Set(tasks.map(task => task.task));
    for (const [key,card] of cards) {
      if (taskIds.has(key)) continue;
      if (card.element.contains(document.activeElement)) detail.focus();
      card.clearEvidence();
      card.element.remove();
      cards.delete(key);
    }
    let previousCard = empty;
    const canRunMissed = tasks.length === 1 && job.can_run_missed === true;
    for (const task of tasks) {
      const card = cards.get(task.task) ?? renderTask(id,view);
      cards.set(task.task,card);
      if (previousCard.nextElementSibling !== card.element) previousCard.after(card.element);
      previousCard = card.element;
      card.update(task,canRunMissed);
    }
    const filter = inspection.taskFilter;
    const lookupActive = Number.isInteger(filter);
    taskLookup.hidden = !lookupActive && job.task_count === 1;
    for (const option of taskButtons) option.control.setAttribute("aria-pressed",String(option.filter === filter));
    const titles = {all:"Tasks",ready:"Tasks ready to collect",attention:"Tasks needing attention"};
    setJobText(taskHeading,lookupActive ? "Task " + filter : titles[filter]);
    taskHeading.hidden = lookupActive && tasks.length > 0;
    empty.hidden = tasks.length > 0;
    const emptyText = {
      all:"No tasks on this page.",
      ready:"No results are ready on this page. Choose All tasks to check their status.",
      attention:"No tasks need attention on this page.",
    };
    setJobText(empty,lookupActive ? "This job has no task with that number." : emptyText[filter]);
    nextAfter = data.next_after;
    previous.hidden = inspection.pages.length <= 1;
    next.hidden = !nextAfter;
    navigation.hidden = previous.hidden && next.hidden;
    inspection.checked = new Date().toLocaleTimeString();
    inspection.failures = 0;
    const states = job.task_states;
    const counts = displayTaskCounts(job);
    progress.hidden = !counts.length;
    setJobText(progress,counts.map(([phase,count]) =>
      count + " " + (phase === "leased" ? "assigned or running" :
        (resultStates.get(phase)?.[0] ?? readableCode(phase)).toLowerCase())).join(" · "));
    const activeAcrossPages = states && ["queued","leased","started","recovering","awaiting_delivery","termination_unconfirmed"]
      .some(phase => states[phase] > 0);
    inspection.watching = Boolean(activeAcrossPages || hasOpenTasks || cancellation?.awaiting_provider
      || cancellation?.unconfirmed || jobCopyHistory.hasActive(job) || tasks.some(task => task.state === "termination_unconfirmed"));
    delete freshness.dataset.stale;
    const pickupDeadlines = [job.first_pickup_deadline, ...tasks.filter(isDownloadable).map(task => task.download_until)];
    const now = Date.now();
    const nextDeadline = Math.min(...pickupDeadlines.map(Date.parse).filter(deadline => deadline > now));
    inspection.pickupDeadline = Number.isFinite(nextDeadline) ? nextDeadline : undefined;
    const updates = inspection.watching ? "Updating automatically"
      : inspection.pickupDeadline ? "Watching download deadline" : "Automatic updates finished";
    setJobText(freshness,updates + " · Last checked " + inspection.checked);
  }
  return inspection;
}

function setJobText(node, text) {
  if (node.textContent !== text) node.textContent = text;
}
function isDownloadable(task) {
  return task?.attempt && task.output_sha256 && task.can_download !== false && task.state !== "completed_uncollected";
}

function canCheckSavedOutput(task) {
  return task?.state === "accepted" && task.attempt && task.output_sha256;
}

function renderTask(id, view) {
  const card = element("article");
  const heading = element("div",null,"heading");
  const title = element("h3");
  const badge = resultBadge("");
  heading.append(title,badge);
  const facts = element("div",null,"task-facts");
  const evidence = attemptEvidence(view);
  evidence.element.hidden = true;
  const deadline = element("p");
  const actions = element("div",null,"actions");
  const notice = element("p",null,"result-notice");
  notice.setAttribute("role","status");
  let currentTask;
  let rerunAvailable = false;
  let resultAttempt;
  let factsKey;
  const download = buttonFor("Download result",async () => {
    if (!isDownloadable(currentTask) && !canCheckSavedOutput(currentTask)) return;
    await collectResult(currentTask,id,view,download,notice);
    if (card.isConnected) taskView.update(currentTask);
  });
  actions.append(download);
  card.append(heading,facts,evidence.element,deadline,actions);

  const taskView = {
    element:card,
    clearEvidence:evidence.clear,
    update(task, canRunMissed = rerunAvailable) {
      currentTask = task;
      rerunAvailable = canRunMissed;
      setJobText(title,"Task " + (task.shard + 1));
      setResultBadge(badge,taskStatus(task));
      const lines = [
        Number.isInteger(task.source_shard) && "Original task " + (task.source_shard + 1),
        attemptActivity.taskIssue(task,{canRunMissed}),
        task.issue?.recorded_at && "Issue recorded " + formatDate(task.issue.recorded_at),
        task.state === "queued" && startDeadlineText(task.start_deadline),
        task.receipt && `${(task.receipt.cpu_us / 1e6).toFixed(6)} measured CPU seconds · ${task.receipt.output_bytes.toLocaleString()} output bytes`,
        task.stage === "recovering" && task.provider_last_seen && "Last provider contact " + formatDate(task.provider_last_seen),
        task.reconnect_until && ["leased","started"].includes(task.attempt_state) && "Provider can reconnect until " + formatDate(task.reconnect_until),
        task.started_at && "Attempt started " + formatDate(task.started_at),
        task.relocations && task.relocations + (task.relocations === 1 ? " recovery requeue" : " recovery requeues"),
        task.previous_attempt_state && "Previous attempt " + resultBadge(task.previous_attempt_state).textContent,
      ].filter(Boolean);
      const key = JSON.stringify(lines);
      if (key !== factsKey) {
        facts.replaceChildren(...lines.map(line => element("p",line)));
        factsKey = key;
      }
      evidence.update(task.attempt_history ?? (task.attempt ? [task.attempt] : []));
      if (download.hasAttribute("aria-disabled")) return;
      if (resultAttempt !== task.attempt) {
        notice.textContent = "";
        delete notice.dataset.error;
        resultAttempt = task.attempt;
      }
      const available = isDownloadable(task);
      const canCollect = available || canCheckSavedOutput(task);
      if (!canCollect && document.activeElement === download) {
        title.tabIndex = -1;
        title.focus({preventScroll:true});
      }
      actions.hidden = !canCollect;
      if (canCollect) setJobText(download,downloadLabel(task));
      if (canCollect || notice.textContent) {
        if (!notice.parentNode) card.append(notice);
      } else notice.remove();
      const guidance = available
        ? task.download_until && "Download by " + formatDate(task.download_until)
          : task.state === "awaiting_delivery" ? "The result is currently unavailable. Check the pickup deadline and provider status in Attempt evidence." : "";
      const closed = !available && task.state === "accepted" && task.issue?.code !== "result.copy_lost"
        && Date.parse(task.download_until) <= Date.now();
      deadline.hidden = !guidance && !closed;
      setJobText(deadline,closed ? "The provider pickup window closed. You can check for a verified copy saved on this client." : guidance || "");
    },
  };
  return taskView;
}

function evidenceTime(value) {
  const timestamp = element("time", formatDate(value));
  timestamp.dateTime = value;
  return timestamp;
}

function attemptSummary(data) {
  const row = data.summary;
  const header = element("div", null, "attempt-overview");
  if (row.status) header.append(resultBadge(row.status));
  const milestones = attemptActivity.render({
    assigned:row.assigned_at,started:row.started,output_available:row.result_available_at,
    transfer_observed:data.accepted_delivery?.observed_at,...row.activity,
  });
  if (milestones) header.append(milestones);

  const settlement = ({held:"Reserved", settled:"Settled", released:"Reservation released"})[row.hold];
  const ownerFunded = row.tariff?.asset === "owner";
  const values = [
    ["Provider machine", row.node],
    ["Attempt ID", element("code",row.attempt)],
    ["Provider last seen", row.provider_last_seen && evidenceTime(row.provider_last_seen)],
    ["Input peer last seen", row.consumer_peer_last_seen && evidenceTime(row.consumer_peer_last_seen)],
    ["Lease expiry", row.lease_expires && evidenceTime(row.lease_expires)],
    ["Reconnect deadline", row.reconnect_deadline && evidenceTime(row.reconnect_deadline)],
    ["Output pickup deadline", row.delivery_deadline && evidenceTime(row.delivery_deadline)],
    ["Measured CPU time", row.cpu_usage_us != null && !inexactNumber(row.cpu_usage_us)
      ? formatMillionths(row.cpu_usage_us) + " seconds" : "Not recorded"],
    attemptActivity.cpuQuota({cpu_us:row.cpu_usage_us,resources:row.resources,
      started_at:row.started,result_available_at:row.result_available_at}),
    ...attemptActivity.gpuUsageFields(row,usageCpuTime),
    ...attemptActivity.gpuFailureFields(row.gpu_memory_failure,(value,asset)=>formatAmount(asset,value)),
    ["Billing meter", row.tariff?.meter],
    ["Settlement", ownerFunded ? "Owner-funded run" : settlement],
    ["Charge", ownerFunded ? "No charge" : row.hold === "settled"
      ? formatAmount(row.asset, row.charge_base_units ?? row.charge) : null],
  ];
  const fields = element("dl", null, "usage-breakdown trace-fields");
  for (const [label, value] of values) {
    if (!value) continue;
    const entry = element("dd");
    entry.append(value);
    fields.append(element("dt", label), entry);
  }
  header.append(fields);
  return header;
}

function pageTransfers(transfers) {
  const section = element("details", null, "attempt-transfers");
  section.append(element("summary", `Peer transfers on this page (${transfers.length})`));
  if (!transfers.length) {
    section.append(element("p", "No transfers recorded on this page."));
    return section;
  }
  const list = element("ul");
  for (const transfer of transfers) {
    const item = element("li");
    const label = transfer.kind === "input" ? "Input" : "Encrypted output";
    const latest = [
      ["Validation rejected", transfer.validation_failure],
      ["Receiver receipt recorded", transfer.confirmation],
      ["Sender report recorded", transfer.source_report],
      ["Source admission recorded", transfer.source_admission],
    ].find(([, proof]) => proof);
    const [status, when] = latest
      ? [latest[0], latest[1].observed_at] : ["Grant issued", transfer.issued_at];
    item.append(element("strong", label + " · " + status));
    if (when) item.append(evidenceTime(when));
    item.append(element("code", transfer.id));
    list.append(item);
  }
  section.append(list);
  return section;
}

function attemptEvidence(view, single = false) {
  const evidence = element("details", null, "attempt-evidence");
  const summary = element("summary");
  const status = element("p", null, "attempt-notice");
  const results = element("section", null, "attempt-evidence-page");
  const choices = new Map();
  let currentAttempt;
  const reader = attemptActivity.evidenceReader({
    status,results,isCurrent:() => view === selectedView,
    signInHint:"Unlock the client again to view attempt evidence.",
    async load({attempt,pages},signal) {
      const after = pages.at(-1);
      const suffix = after ? "?" + new URLSearchParams({after}) : "";
      const rawPage = await (await request(`/trace/${attempt}${suffix}`,"GET",undefined,undefined,{},signal)).text();
      const data = JSON.parse(rawPage);
      if (data.summary?.attempt !== attempt) throw Error("Attempt response did not match selection");
      return {data,rawPage};
    },
    paint({data,rawPage},{attempt,number,pages}) {
      const heading = element("h4", `${single ? "Attempt evidence" : `Attempt ${number} evidence`} · page ${pages.length}`);
      const actions = element("div", null, "actions");
      const reload = (label, path) => buttonFor(label, event => read(attempt, number, event.currentTarget, path));
      actions.append(buttonFor("Download evidence page", () =>
        downloadFile(new Blob([rawPage], {type:"application/json"}), `attempt-${attempt}-evidence-${pages.length}.json`)));
      if (pages.length > 1) actions.append(reload("Previous evidence page", pages.slice(0, -1)));
      if (data.next_after) actions.append(reload("Next evidence page", pages.concat(data.next_after)));
      const raw = element("details");
      raw.append(element("summary", "View raw evidence"), element("pre", rawPage));
      return {heading,content:[heading,attemptSummary(data),pageTransfers(data.transfers),actions,raw]};
    },
  });
  function read(attempt, number, trigger, pages = [null]) {
    choices.get(currentAttempt)?.setAttribute("aria-pressed","false");
    currentAttempt = attempt;
    choices.get(attempt)?.setAttribute("aria-pressed","true");
    const title = single ? "attempt evidence" : "attempt " + number + " evidence";
    return reader.read({attempt,number,pages,label:title + ", page " + pages.length},trigger);
  }
  function clear() {
    choices.get(currentAttempt)?.setAttribute("aria-pressed","false");
    currentAttempt = undefined;
    reader.clear();
  }
  evidence.append(summary,status,results);
  return {
    element:evidence,clear,
    update(history) {
      const attempts = new Set(history);
      for (const [attempt,choice] of choices) {
        if (attempts.has(attempt)) continue;
        if (choice === document.activeElement) summary.focus();
        choice.remove();
        choices.delete(attempt);
      }
      if (currentAttempt && !attempts.has(currentAttempt)) {
        if (results.contains(document.activeElement) || status === document.activeElement) summary.focus();
        clear();
      }
      evidence.hidden = !history.length;
      setJobText(summary,single ? "Attempt evidence" : `Attempt history (${history.length})`);
      for (const [index,attempt] of history.entries()) {
        if (choices.has(attempt)) continue;
        const choice = buttonFor(single ? "Load evidence" : "View attempt " + (index + 1),event => read(attempt,index + 1,event.currentTarget));
        choice.className = "secondary";
        choice.setAttribute("aria-pressed","false");
        choices.set(attempt,choice);
        evidence.insertBefore(choice,status);
      }
    },
  };
}

async function identifyOutput(blob) {
  const prefix = new Uint8Array(await blob.slice(0,16).arrayBuffer());
  const signature = Array.from(prefix);
  const ascii = String.fromCharCode(...prefix);
  if (ascii.startsWith("fLaC")) return {type:"audio/flac", extension:"flac", player:"audio"};
  if (ascii.startsWith("RIFF") && ascii.slice(8,12)==="WAVE") return {type:"audio/wav", extension:"wav", player:"audio"};
  if ([137,80,78,71,13,10,26,10].every((byte,index)=>signature[index]===byte)) {
    return {type:"image/png",extension:"png",player:"img"};
  }
  if (signature[0]===255 && signature[1]===216 && signature[2]===255) {
    return {type:"image/jpeg",extension:"jpg",player:"img"};
  }
  if (blob.size <= 65536) {
    try { return {extension:"json",json:display(JSON.parse(await blob.text()))}; }
    catch { /* Keep opaque output downloadable. */ }
  }
  return {extension:"bin"};
}

function downloadLabel(task) {
  const action = canCheckSavedOutput(task) && !isDownloadable(task) ? "Check for saved copy"
    : interruptedDownloads.has(task.attempt) ? "Resume download" : "Download result";
  return action + " for task " + (task.shard + 1);
}

async function collectResult(task, id, view, button, notice) {
  if (resultBatch?.running) {
    notice.textContent = "Wait for batch pickup to finish, or choose Pause after this file.";
    return;
  }
  if (downloading.has(task.attempt)) {
    notice.textContent = "This task’s result is already being collected.";
    return;
  }
  const download = ++selectedDownload;
  const resultName = el("batch-job-inspector").hidden ? "result" : "result-" + id;
  downloading.add(task.attempt);
  button.setAttribute("aria-disabled", "true");
  button.textContent = "Receiving and verifying result…";
  notice.textContent = "";
  delete notice.dataset.error;
  let checkStatus = false;
  clearOutput();
  try {
    const {bytes, checksum, output, filename} = await openTaskFile(task,resultName,id);
    downloadFile(bytes, filename);
    checkStatus = true;
    interruptedDownloads.delete(task.attempt);
    if (view !== jobInspection?.view || download !== selectedDownload) return;
    const panel = el("output");
    panel.replaceChildren(element("h2","Verified output"),element("p",filename+" · "+bytes.size.toLocaleString()+" bytes","subtle"));
    if (checksum && /^[0-9a-f]{64}$/.test(checksum)) {
      const digest = element("p", "File SHA-256 ", "subtle");
      digest.append(element("code", checksum));
      panel.append(digest);
    }
    const actions = element("div", null, "actions");
    const saveAgain = buttonFor("Save file again", () => {
      downloadFile(bytes, filename);
      notify("Verified file sent to your browser downloads.");
    });
    saveAgain.classList.add("secondary");
    actions.append(saveAgain);
    panel.append(actions);
    if (output.json !== undefined) panel.append(element("pre", output.json));
    if (output.player) {
      const visual = element(output.player);
      previewUrl = URL.createObjectURL(new Blob([bytes],{type:output.type}));
      visual.src=previewUrl;
      if (output.player==="audio") {
        visual.controls=true;
        visual.preload="metadata";
      } else visual.alt="Verified output from task " + (task.shard + 1);
      panel.append(visual);
    }
    panel.hidden=false;
    notify("Result verified and sent to your browser downloads.");
  } catch (error) {
    checkStatus = !error.status || error.code === "result_confirmation_unverified";
    if (view === jobInspection?.view) {
      notice.dataset.error = "true";
      const knownResultFailure = typeof error.code === "string" && error.code.startsWith("result_");
      notice.textContent = knownResultFailure || error.status === 429 ? error.message
        : error.status === 401 ? "This client session expired. Reopen and unlock the client to collect the result."
        : error.status === 403 ? "You don’t have access to this job with the current pool account."
        : !error.status ? "The download response didn’t reach the browser. Check task status before trying again."
        : "Could not reach the local client for this download. Check that the client is running.";
    }
  } finally {
    downloading.delete(task.attempt);
    button.removeAttribute("aria-disabled");
    button.textContent = downloadLabel(task);
  }
  if (checkStatus && view === jobInspection?.view) {
      if (!el("batch-job-inspector").hidden) refreshBatchProgress({replace:true});
    await refreshJob(jobInspection,true);
  }
}

async function openTaskFile(task, prefix, job) {
  if (canCheckSavedOutput(task)) {
    try {
      const response = await request(`/job/${job}/saved-result/${task.shard + 1}`);
      return await readTaskFile(response, task, prefix);
    } catch (error) {
      if (error.code !== "result_no_saved_copy" || !isDownloadable(task)) throw error;
    }
  }
  return receiveTaskFile(task, prefix);
}

async function readResultBytes(response) {
  try {
    return await response.blob();
  } catch {
    const error = new Error("The download ended before the complete file arrived. Check your pool connection and account access, then retry.");
    error.code = "result_transfer_interrupted";
    throw error;
  }
}

async function readTaskFile(response, task, prefix) {
  const bytes = await readResultBytes(response);
  const output = await identifyOutput(bytes);
  const checksum = response.headers.get("x-pool-plaintext-sha256");
  return {bytes, output, checksum, filename:`${prefix}-task-${task.shard + 1}.${output.extension}`};
}

async function receiveTaskFile(task, prefix, pickup, job) {
  try {
    const path = "/result/" + task.output_sha256 + "/" + task.attempt;
    const query = new URLSearchParams();
    if (pickup) {
      query.set("pickup",pickup);
      query.set("task_number",task.shard + 1);
      if (job) query.set("job",job);
    }
    const response = await request(path + (query.size ? "?" + query : ""),"POST",{});
    return await readTaskFile(response, task, prefix);
  } catch (error) {
    if (["result_transfer_interrupted","result_storage_full"].includes(error.code)) {
      interruptedDownloads.add(task.attempt);
    }
    if (["result_confirmation_unverified","result_save_failed"].includes(error.code)) {
      interruptedDownloads.delete(task.attempt);
    }
    throw error;
  }
}

const MAX_PICKUP_FILES = 25;
const MAX_PICKUP_BYTES = 32 * 1024 * 1024;
const MAX_RESULT_BYTES = 8 * 1024 * 1024;

function warnUnsavedPickup(event) {
  if (!resultBatch?.running) return;
  event.preventDefault();
  event.returnValue = true;
}
function releaseResultBatch() {
  if (resultBatch) resultBatch.pauseRequested = true;
  resultBatch = undefined;
  window.removeEventListener("beforeunload",warnUnsavedPickup);
  paintSavedPickup();
}

function batchHasFiles(batch) {
  return Boolean(batch?.archive || batch?.localFiles?.length);
}

function savedPickupSummary(files) {
  const count = files.length;
  const pending = files.filter(file => !file.delivery_confirmed).length;
  const available = count === 1 ? "1 verified output saved on this client." : count + " verified outputs saved on this client.";
  return pending ? available + " Delivery confirmation is unknown for " + pending + (pending === 1 ? " output." : " outputs.") : available;
}

function paintSavedPickup() {
  const batch = resultBatch;
  el("home-saved-pickup").hidden = !batchHasFiles(batch) || batch.running || batch.saved;
  if (!el("home-saved-pickup").hidden) setJobText(el("home-saved-pickup-status"),batch.summary);
  batchPickup.paint();
}

async function openCurrentPickup() {
  if (resultBatch?.receipt) {
    showView("batch-workspace");
    batchPickup.paint();
    batchPickup.focus();
    void restoreLatestBatch(4000,resultBatch.receipt);
    return;
  }
  if (!resultBatch?.job) return;
  showView("job-history");
  await showJob(resultBatch.job,{readyOnly:true});
}
el("open-saved-pickup").onclick = action(openCurrentPickup);

async function restoreSavedPickup() {
  const previous = resultBatch;
  if (previous?.running) return;
  try {
    const record = await (await request("/result-pickup")).json();
    if (resultBatch !== previous) return;
    if (!record?.files?.length) {
      if (previous) releaseResultBatch();
      return;
    }
    if (record.id === previous?.id) {
      previous.localFiles = record.files;
      previous.saved = record.exported;
      if (!previous.archive) previous.summary = savedPickupSummary(record.files);
      paintSavedPickup();
      jobInspection?.paintPickup();
      return;
    }
    resultBatch = {id:record.id,job:record.job,receipt:record.receipt,running:false,saved:record.exported,errors:[],
      localFiles:record.files,summary:savedPickupSummary(record.files)};
    paintSavedPickup();
    jobInspection?.paintPickup();
  } catch (error) {
    if (resultBatch === previous && [401,403].includes(error.status)) releaseResultBatch();
  }
}

let zipSupport;

function loadZipSupport() {
  zipSupport ??= new Promise((resolve, reject) => {
    const script = document.createElement("script");
    script.src = "/fflate-0.8.2.js";
    const finish = () => {
      script.remove();
      const zipSync = window.fflate?.zipSync;
      if (typeof zipSync === "function") resolve(zipSync);
      else reject(Error("Could not load ZIP support. Retry or download outputs individually."));
    };
    script.onload = script.onerror = finish;
    document.head.append(script);
  }).catch(error => {
    zipSupport = undefined;
    throw error;
  });
  return zipSupport;
}

function packResults(batch, files, entries, zipSync) {
  const scope = batch.receipt ? {version:2,receipt:batch.receipt} : {version:1,job:batch.job};
  const manifest = {...scope,files:entries,issues:batch.errors.map(({job,task,code}) => ({job,task,code}))};
  files["manifest.json"] = new TextEncoder().encode(display(manifest));
  batch.archive = new Blob([zipSync(files,{level:0})],{type:"application/zip"});
  batch.archiveAttempts = entries.map(file => file.attempt);
  const first = entries[0].task;
  const last = entries.at(-1).task;
  const suffix = first === last ? `task-${first}` : `tasks-${first}-${last}`;
  batch.filename = batch.receipt ? `compute-batch-results-${batch.receipt}-${batch.id.slice(0,8)}.zip`
    : `compute-results-${batch.job}-${suffix}.zip`;
}

async function rebuildSavedZip(batch) {
  const zipSync = await loadZipSupport();
  batch.errors = batch.errors.filter(issue => issue.code !== "local_result_unavailable");
  const files = {};
  const entries = [];
  for (const saved of batch.localFiles) {
    try {
      const response = await request(`/result-pickup/${batch.id}/files/${saved.attempt}`);
        const bytes = await readResultBytes(response);
      if (bytes.size !== saved.bytes || response.headers.get("x-pool-plaintext-sha256") !== saved.sha256) {
        throw Error("Saved file checksum could not be verified.");
      }
      const output = await identifyOutput(bytes);
      const prefix = saved.job ? "job-" + saved.job : "result";
      const filename = `${prefix}-task-${saved.task_number}.${output.extension}`;
      files[filename] = new Uint8Array(await bytes.arrayBuffer());
      entries.push({job:saved.job,task:saved.task_number,attempt:saved.attempt,file:filename,bytes:saved.bytes,
        sha256:saved.sha256,delivery_confirmed:saved.delivery_confirmed});
    } catch (error) {
      if ([401,403].includes(error.status)) throw error;
      if (!batch.errors.some(item => item.job === saved.job && item.task === saved.task_number && item.code === "local_result_unavailable")) {
        batch.errors.push({job:saved.job,task:saved.task_number,message:error.message,code:"local_result_unavailable"});
      }
    }
  }
  if (!entries.length) throw Error("No saved files could be verified. Check the task issues.");
  batch.summary = entries.length < batch.localFiles.length ? `${entries.length} verified files could be recovered.`
    : savedPickupSummary(batch.localFiles);
  packResults(batch,files,entries,zipSync);
}

function resultBatchControls({target, readyCount, startPickup, acrossJobs = false}) {
  const panel = element("section",null,"result-batch flow-step");
  const status = element("p",null,"result-batch-status");
  status.setAttribute("role","status");
  const failures = element("ul",null,"result-batch-errors");
  const title = element(acrossJobs ? "h2" : "h3",acrossJobs ? "Batch results" : "Batch pickup");
  panel.setAttribute("aria-label",title.textContent);
  title.tabIndex = -1;
  const limit = element("p",null,"subtle");
  const startLabel = acrossJobs ? "Collect batch outputs" : "Collect ready outputs";
  const start = buttonFor(startLabel,async () => {
    if (resultBatch?.running || (batchHasFiles(resultBatch) && !resultBatch.saved) || downloading.size || !readyCount()) return;
    await startPickup();
  });
  const pause = buttonFor("Pause after this file",() => {
    if (resultBatch?.running && matches(resultBatch)) {
      resultBatch.pauseRequested = true;
      paint();
    }
  });
  const save = buttonFor("Save verified ZIP",async () => {
    const batch = resultBatch;
    if (!matches(batch) || !batchHasFiles(batch) || save.disabled) return;
    save.disabled = discard.disabled = true;
    try {
      if (!batch.archive) {
        setJobText(status,"Checking files saved on this client…");
        await rebuildSavedZip(batch);
      }
      if (resultBatch !== batch) return;
      downloadFile(batch.archive,batch.filename);
      const result = await (await request(`/result-pickup/${batch.id}/exported`,"POST",{attempts:batch.archiveAttempts})).json();
      batch.saved = result.exported === true;
      if (!batch.saved) {
        batch.archive = undefined;
        await restoreSavedPickup();
        if (resultBatch === batch) batch.summary = "Partial ZIP sent to your browser. Check the remaining files again, or discard the collection to start another.";
      }
    } catch (error) {
      if ([401,403].includes(error.status) && resultBatch === batch) releaseResultBatch();
      throw error;
    } finally {
      save.disabled = discard.disabled = false;
      paintSavedPickup();
      paint();
    }
  });
  const discard = buttonFor("Discard ZIP",async () => {
    const batch = resultBatch;
    if (!matches(batch) || !batchHasFiles(batch) || discard.disabled) return;
    save.disabled = discard.disabled = true;
    try {
      await request(`/result-pickup/${batch.id}`,"DELETE");
    } finally {
      save.disabled = discard.disabled = false;
    }
    if (resultBatch !== batch) return;
    releaseResultBatch();
    paint();
    const focus = panel.hidden ? el(acrossJobs ? "batch-progress-title" : "detail") : title;
    (start.hidden ? focus : start).focus({preventScroll:true});
    notify("ZIP discarded. The verified files remain in the client’s local downloads folder.");
  });
  const previous = buttonFor("Open previous collection",openCurrentPickup);
  pause.className = discard.className = previous.className = "secondary";
  const controls = element("div",null,"actions");
  controls.append(start,pause,save,discard,previous);
  panel.append(title,limit,controls,status,failures);

  function matches(batch) {
    const scope = target();
    return Boolean(batch && (scope.receipt ? batch.receipt === scope.receipt : scope.job && batch.job === scope.job));
  }

  function paint() {
    const focused = document.activeElement;
    const batch = matches(resultBatch) ? resultBatch : undefined;
    const blockedByOther = !batch && Boolean(resultBatch?.running || (batchHasFiles(resultBatch) && !resultBatch.saved));
    const waitingToSave = Boolean(batchHasFiles(batch) && !batch.saved);
    const ready = readyCount();
    panel.hidden = !batch && !ready;
    const scope = acrossJobs && target().receipt;
    const batchName = scope && ((scope === batchReceipt?.id && batchReceipt.name) || `Batch ${scope.slice(0,8)}`);
    const details = "Each ZIP holds up to 25 outputs or 32 MiB of files. Verified pickup may settle usage.";
    const readiness = scope && scope === batchReceipt?.id && ready
      ? `${ready} ${ready === 1 ? "job has" : "jobs have"} outputs ready. Nearest job deadlines go first. ` : "";
    setJobText(limit,batchName ? `${batchName}. ${readiness}${details}` : details);
    start.hidden = Boolean(batch?.running || waitingToSave || blockedByOther || !ready);
    previous.hidden = !blockedByOther;
    pause.hidden = !batch?.running;
    pause.setAttribute("aria-disabled",String(Boolean(batch?.pauseRequested)));
    save.hidden = !batchHasFiles(batch) || batch.running;
    discard.hidden = save.hidden;
    save.className = batch?.saved ? "secondary" : "";
    failures.hidden = !(batch?.errors.length);
    if ((focused === pause && pause.hidden) || (focused === start && start.hidden)) {
      ([pause,save,start].find(control => !control.hidden) ?? title).focus({preventScroll:true});
    }
    setJobText(start,batch?.saved ? "Collect next ZIP" : startLabel);
    setJobText(save,batch?.saved ? "Save ZIP again" : "Save verified ZIP");
    if (!save.disabled) setJobText(status,blockedByOther ? "Finish or save the previous collection before starting another."
      : batch?.saved && batch.archive ? batch.summary + " ZIP sent to your browser for saving." : batch?.summary ?? "");
    const issueMessages = (batch?.errors ?? []).map(item => {
      const job = item.job && batchJobEntries.get(item.job);
      const jobName = item.label || job?.label || (job ? `Request ${job.number}` : item.job?.slice(0,8));
      const location = [jobName,item.task && `Task ${item.task}`].filter(Boolean).join(" · ");
      return `${location ? location + ". " : ""}${item.message}`;
    });
    if (issueMessages.length !== failures.childElementCount
      || issueMessages.some((message,index) => message !== failures.children[index].textContent)) {
      failures.replaceChildren(...issueMessages.map(message => element("li",message)));
    }
  }
  return {panel, paint, focus: () => { title.focus(); panel.scrollIntoView({block:"start"}); }};
}

async function collectReadyFiles(scope, jobs) {
  const batch = {
    id:crypto.randomUUID(), ...scope, running:true, pauseRequested:false, saved:false,
    summary:"Preparing ZIP collection…", errors:[],
  };
  resultBatch = batch;
  window.addEventListener("beforeunload",warnUnsavedPickup);
  const repaint = () => {paintSavedPickup(); jobInspection?.paintPickup();};
  repaint();
  const files = {};
  const entries = [];
  let size = 0;
  let zipSync;
  let moreAvailable = false;
  let note = "";
  const hasSpace = () => entries.length + batch.errors.length < MAX_PICKUP_FILES
    && size + MAX_RESULT_BYTES <= MAX_PICKUP_BYTES;
  try {
    zipSync = await loadZipSupport();
    if (resultBatch !== batch || batch.pauseRequested) return;
    batch.summary = "Checking which outputs are ready…";
    repaint();
    if (batch.receipt) {
      await request("/result-pickup/batch","POST",{id:batch.id,receipt:batch.receipt,jobs:jobs.map(job => job.id)});
    }
    for (const {id,label} of jobs) {
      if (batch.pauseRequested || !hasSpace()) {
        moreAvailable = true;
        break;
      }
      const job = batch.receipt ? id : undefined;
      let page;
      try {
        const response = job ? await request(`/job/${job}?ready_only=true`)
          : await request("/result-pickup","POST",{id:batch.id,job:id});
        page = await response.json();
        if (!Array.isArray(page.tasks)) throw Error("Task status could not be read. Refresh and try again.");
      } catch (error) {
        if (!job || [401,403,429].includes(error.status)) throw error;
        batch.errors.push({job,label,message:error.message,code:"job_status_unavailable"});
        continue;
      }
      const ready = page.tasks.filter(task => task.state === "awaiting_delivery" && task.can_download === true && isDownloadable(task));
      for (const task of ready) {
        if (batch.pauseRequested || !hasSpace()) {
          moreAvailable = true;
          break;
        }
        const number = task.shard + 1;
        const location = label ? `${label}, task ${number}` : `task ${number}`;
        batch.summary = `Collecting ${location}. ${entries.length} verified so far.`;
        repaint();
        try {
          const file = await receiveTaskFile(task,job ? "job-" + job : "result",batch.id,job);
          files[file.filename] = new Uint8Array(await file.bytes.arrayBuffer());
          size += file.bytes.size;
          entries.push({job,task:number,attempt:task.attempt,file:file.filename,bytes:file.bytes.size,sha256:file.checksum,delivery_confirmed:true});
        } catch (error) {
          if ([401,403,409,429,507].includes(error.status)) throw error;
          batch.errors.push({job,label,task:number,message:error.message,code:error.code ?? "result_failed"});
        }
      }
      moreAvailable ||= Boolean(page.next_after);
    }
    if (!entries.length && !batch.errors.length && !batch.pauseRequested) note = "No outputs are eligible for pickup right now.";
  } catch (error) {
    if ([401,403].includes(error.status)) {
      if (resultBatch === batch) releaseResultBatch();
      notify("Access could not be verified. Check your pool account and reopen the job or batch.",true);
    }
    note = error.message;
  } finally {
    if (resultBatch === batch) {
      try {
          if (entries.length) packResults(batch,files,entries,zipSync);
      } catch {
        note = "Could not create a ZIP. Verified files are in the client’s local downloads folder.";
      }
      const prefix = entries.length + (entries.length === 1 ? " output verified." : " outputs verified.");
      const additional = batch.pauseRequested ? " Collection paused."
        : moreAvailable && entries.length ? " Save this ZIP before collecting more outputs." : "";
      const retries = batch.errors.length;
      const issues = retries ? retries + (retries === 1 ? " collection issue." : " collection issues.") : "";
      batch.summary = [prefix,note,additional.trim(),issues.trim()].filter(Boolean).join(" ");
      batch.running = false;
      window.removeEventListener("beforeunload",warnUnsavedPickup);
    }
    repaint();
    if (resultBatch === batch && ((entries.length && !batch.archive)
      || batch.errors.some(item => item.code === "result_confirmation_unverified"))) {
    await restoreSavedPickup();
    if (resultBatch === batch && batch.localFiles?.length > entries.length) batch.archive = undefined;
    repaint();
  }
    if (batch.receipt) await refreshBatchProgress({replace:true});
    else if (jobInspection?.id === batch.job) await refreshJob(jobInspection,true);
  }
}

function pagedHistory(element, cursorKey, label, render, hooks = {}) {
  const navigation = el(element + "-pages");
  let generation = 0;
  let currentPage;
  async function fetchPage(route, pages) {
    const after = pages.at(-1);
    const url = new URL(route, location.origin);
    if (after) url.searchParams.set("after", after);
    const data = await (await request(url.pathname + url.search)).json();
    if (!Array.isArray(data)) return {rows:data.jobs ?? data.schedules, next:data.next_after};
    return {rows:data, next:data.length === 100 ? data.at(-1)[cursorKey] : null};
  }
  async function open(route, pages) {
    const current = ++generation;
    hooks.loading?.();
    try {
      const page = await fetchPage(route, pages);
      if (current === generation) show(route, page, pages);
    } catch (error) {
      if (current !== generation) return;
      if (!hooks.error) throw error;
      hooks.error(error, Boolean(currentPage));
    }
  }
  function show(route, {rows, next}, pages) {
    currentPage = {route, pages};
    const focused = navigation.contains(document.activeElement);
    render(rows, route);
    navigation.replaceChildren();
    if (pages.length > 1) navigation.append(buttonFor("Previous " + label, () => open(route, pages.slice(0, -1))));
    if (next) navigation.append(buttonFor("Next " + label, () => open(route, pages.concat(next))));
    if (focused) hooks.pageFocus?.();
  }
  return {
    load: route => open(route, [null]),
    refresh: route => open(route, currentPage?.route === route ? currentPage.pages : [null]),
    clear() {
      ++generation;
      currentPage = undefined;
      navigation.replaceChildren();
    },
    reset(route, rows) {
      ++generation;
      show(route, {rows, next:rows.length === 100 ? rows.at(-1)[cursorKey] : null}, [null]);
    }
  };
}

let currentJobs = [];
let jobsPoll;
let jobProgressRevision = 0;
const jobsFreshness = el("jobs-freshness");
const jobProgressCells = new Map();
const finishedTaskStates = new Set([
  "accepted", "completed_uncollected", "cancelled", "terminated", "expired", "failed",
]);

function updateJobProgress(cell, job, includeReason = true) {
  const states = job.task_states ?? {};
  const labels = [];
  for (const [state,count] of displayTaskCounts(job)) {
    if (state === "awaiting_delivery" && Number.isSafeInteger(job.ready_to_collect)) {
      if (job.ready_to_collect > 0) labels.push(job.ready_to_collect + " ready to collect");
      if (count > job.ready_to_collect) labels.push(count - job.ready_to_collect + " with pickup unavailable");
    } else labels.push(count + " " + (resultStates.get(state)?.[0].toLowerCase() ?? readableCode(state)));
  }
  if (job.cancelled) labels.push((states.leased || states.started || states.recovering || states.cancel_requested) ? "Cancellation requested" : "Cancellation recorded");
  const finding = includeReason && queueFinding(job);
  if (finding) labels.push("Last dispatch finding: " + finding);
  const deadline = includeReason && states.queued && !job.cancelled && startDeadlineText(job.first_start_deadline);
  if (deadline) labels.push(deadline);
  const summary = labels.join(" · ") || "Open job for status";
  const finished = Object.entries(states)
    .filter(([state]) => finishedTaskStates.has(state))
    .reduce((total, [, count]) => total + count, 0);
  const total = job.task_count;
  const needsReview = Boolean(states.failed || states.expired || states.completed_uncollected);
  const progressKey = `${finished}/${total}/${Boolean(job.cancelled || needsReview)}`;
  if (cell.dataset.summary === summary && cell.dataset.progress === progressKey) return;
  cell.dataset.summary = summary;
  cell.dataset.progress = progressKey;
  cell.replaceChildren();
  if (Number.isInteger(total) && total > 0 && finished <= total && Object.keys(states).length) {
    const label = job.cancelled ? `${finished} of ${total} tasks closed`
      : needsReview ? `${finished} of ${total} closed` : `${finished} of ${total} finished`;
    const progress = element("progress");
    progress.max = total;
    progress.value = finished;
    if (needsReview) progress.dataset.outcome = "attention";
    progress.setAttribute("aria-label", label);
    cell.append(element("strong", label), progress);
  }
  cell.append(element("span", summary, "subtle"));
}

function markJobsUpdated() {
  jobsFreshness.textContent = "Progress checked at " + new Date().toLocaleTimeString();
}

function syncJobRow(job, previousName) {
  const cell = jobProgressCells.get(job.job);
  if (!cell) return;
  if (previousName !== job.label) cell.closest("tr").cells[0].replaceChildren(jobIdentity(job));
  updateJobProgress(cell, job);
}
function syncJobProgress(id, detail) {
  if (!detail?.task_states) return;
  const job = currentJobs.find(row => row.job === id);
  if (!job) return;
  const previousName = job.label;
  Object.assign(job, {
    task_states: detail.task_states,
    ready_to_collect: detail.ready_to_collect,
    recovering_tasks: detail.recovering_tasks,
    label: detail.label,
    pending_reason: detail.pending_reason,
    pending_reason_code: detail.pending_reason_code,
    pending_reason_since: detail.pending_reason_since,
    pending_funding: detail.pending_funding,
    first_start_deadline: detail.first_start_deadline,
    cancelled: detail.cancelled,
    progressRevision: ++jobProgressRevision,
  });
  syncJobRow(job, previousName);
}
function watchJobs(failures = 0) {
  clearTimeout(jobsPoll);
  if (el("job-history").hidden || document.hidden || !currentJobs.length) return;
  jobsPoll = setTimeout(async () => {
    const visible = currentJobs;
    try {
      const rows = await (await request("/job-progress", "POST", {jobs:visible.map(job => job.job)})).json();
      if (el("job-history").hidden || document.hidden || currentJobs !== visible) return;
      const refreshed = new Map(rows.map(job => [job.job, job]));
      for (const job of visible) {
        const update = refreshed.get(job.job);
        const previousName = job.label;
        if (update && (job.progressRevision ?? 0) === 0)
          Object.assign(job, update);
        job.progressRevision = 0;
        syncJobRow(job, previousName);
      }
      if (visible.some(job => !refreshed.has(job.job)))
        jobsFreshness.textContent = "Some jobs could not be checked. Refresh jobs to update this list.";
      else markJobsUpdated();
      watchJobs();
    } catch (error) {
      if (el("job-history").hidden || currentJobs !== visible) return;
      if (!hideUnauthorizedJobs(error)) {
        jobsFreshness.textContent = "Live progress unavailable. Showing last known states.";
        watchJobs(failures + 1);
      }
    }
  }, Math.min(120000, 15000 * 2 ** Math.min(failures, 3)));
}
function hideUnauthorizedJobs(error) {
  if (![401,403].includes(error.status)) return false;
  releaseResultBatch();
  currentJobs = [];
  clearTimeout(jobsPoll);
  jobProgressCells.clear();
  jobHistory.clear();
  el("jobs").replaceChildren();
  el("jobs").removeAttribute("aria-busy");
  el("jobs-freshness").textContent = "";
  el("detail").replaceChildren();
  el("results").replaceChildren();
  clearOutput();
  selectedJob = null;
  ++selectedView;
  stopJobInspection();
  el("jobs-search-status").textContent = error.message;
  return true;
}

function renderJobs(jobs, route) {
  currentJobs = jobs;
  const params = new URL(route, location.origin).searchParams;
  const readyOnly = params.get("status") === "ready";
  const restricted = params.has("q") || params.has("status");
  jobProgressCells.clear();
  const rows = jobs.map(job => {
    const progress = element("div", null, "job-progress");
    jobProgressCells.set(job.job, progress);
    updateJobProgress(progress, job);
    const timing = job.scheduled == null ? "Unknown" : job.scheduled ? "Scheduled" : "Immediate";
    return [jobIdentity(job), formatDate(job.created), timing, job.task_count, progress,
      job.job.slice(0, 8), recordButton(readyOnly ? "Collect outputs" : "View job", job.job,
        () => showJob(job.job, {readyOnly}))];
  });
  table("jobs", ["Workload", "Submitted", "Timing", "Tasks", "Progress", "Job ID", ""], rows,
    restricted ? "No jobs match. Try a different search or filter." : "No jobs have been submitted.");
  labelResponsiveTable("jobs");
  el("jobs").removeAttribute("aria-busy");
  el("jobs-search-status").textContent = restricted
    ? (jobs.length ? `Showing ${jobs.length} matching ${jobs.length === 1 ? "job" : "jobs"}` : "No matching jobs")
    : "";
  markJobsUpdated();
  watchJobs();
}

const jobHistory = pagedHistory("jobs", "job", "jobs", renderJobs, {
  loading() {
    el("jobs").setAttribute("aria-busy","true");
    el("jobs-search-status").textContent = "Loading jobs…";
  },
  error(error, displaying) {
    el("jobs").removeAttribute("aria-busy");
    if (hideUnauthorizedJobs(error)) return;
    el("jobs-search-status").textContent = error.message +
      (displaying ? " Showing the last loaded jobs." : " Use Refresh jobs to try again.");
  },
  pageFocus() { el("jobs-title").setAttribute("tabindex","-1"); el("jobs-title").focus(); },
});

function loadJobHistory(reset = false) {
  const q = el("jobs-filter").value.trim();
  const status = el("jobs-kind").value;
  const sort = el("jobs-order").value;
  el("jobs-clear").disabled = !q && !status && sort === "desc";
  const params = new URLSearchParams({sort});
  if (q) params.set("q",q);
  if (status) params.set("status",status);
  const route = "/jobs/history?" + params;
  return reset ? jobHistory.load(route) : jobHistory.refresh(route);
}
const jobReferenceId = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i;
const jobFilePicker = el("job-reference-file");
let openingReference = false;

async function openReferencedJob(id, {readyOnly = false, notice, focusError}) {
  notice.textContent = "Opening job…";
  const opening = showJob(id,{readyOnly});
  const view = selectedView;
  try {
    await opening;
    if (view !== selectedView) return false;
    notice.textContent = "";
    return true;
  } catch (error) {
    if (view !== selectedView) return false;
    selectedJob = null;
    el("detail").replaceChildren();
    notice.textContent = [403,404].includes(error.status)
      ? "This job is unavailable. Use the same pool and the account that submitted it."
      : error.status === 401 ? "Unlock the client again, then retry."
        : "Could not open this job. Check the client’s pool connection and try again.";
    focusError();
    return false;
  }
}

for (const trigger of document.querySelectorAll("[data-job-reference-file]")) {
  trigger.onclick = () => { if (!openingReference) jobFilePicker.click(); };
}
jobFilePicker.onchange = async () => {
  const file = jobFilePicker.files[0];
  jobFilePicker.value = "";
  if (!file || openingReference) return;
  openingReference = true;
  showView("job-history");
  const notice = el("job-file-status");
  const view = selectedView;
  notice.textContent = "Checking reference file…";
  try {
    if (file.size > 128) throw Error("Reference file too large");
    const text = new TextDecoder("utf-8",{fatal:true}).decode(await file.arrayBuffer());
    if (view !== selectedView) return;
    const [header,id,...remaining] = text.split(/\r?\n/);
    if (header !== "Compute Pool job reference v1" || !jobReferenceId.test(id ?? "") ||
      remaining.length > 1 || (remaining.length === 1 && remaining[0] !== "")) throw Error("Invalid reference format");
    await openReferencedJob(id.toLowerCase(),{readyOnly:true,notice,focusError:() => notice.focus()});
  } catch {
    if (view !== selectedView) return;
    notice.textContent = "Choose a valid job reference downloaded from the CoreKarma web console.";
    notice.focus();
  } finally {
    openingReference = false;
  }
};

el("job-reference-id").oninput = event => {
  event.target.removeAttribute("aria-invalid");
  el("job-reference-status").textContent = "";
};
el("job-reference-form").onsubmit = async event => {
  event.preventDefault();
  if (openingReference) return;
  const input = el("job-reference-id");
  const notice = el("job-reference-status");
  const id = input.value.trim().toLowerCase();
  if (!jobReferenceId.test(id)) {
    input.setAttribute("aria-invalid","true");
    notice.textContent = "Paste the full job ID from the web console.";
    input.focus();
    return;
  }
  const submit = event.currentTarget.querySelector("button");
  openingReference = true;
  submit.disabled = true;
  try {
    if (await openReferencedJob(id,{notice,focusError:() => input.focus()})) {
      el("job-reference").open = false;
    }
  } finally {
    openingReference = false;
    submit.disabled = false;
  }
};
el("jobs-form").onsubmit = event => { event.preventDefault(); return loadJobHistory(true); };
el("jobs-kind").onchange = el("jobs-order").onchange = () => loadJobHistory(true);
el("jobs-filter").oninput = () => {
  if (el("jobs-filter").value) el("jobs-clear").disabled = false;
};
el("jobs-clear").onclick = () => {
  el("jobs-filter").value = el("jobs-kind").value = "";
  el("jobs-order").value = "desc";
  el("jobs-filter").focus();
  return loadJobHistory(true);
};
document.addEventListener("visibilitychange", () => watchJobs());

let usageDetailTrigger;
let usageAttempt;
function renderUsageHistory(rows, filtered) {
  el("usage-detail").hidden = true;
  usageAttempt?.clear();
  el("usage-detail-actions").replaceChildren();
  if (!rows) {
    el("usage").replaceChildren();
    return;
  }
  table("usage", ["Job", "Billing", "CPU time", ""], rows.map(row => {
    const identity = poolUsageHistory.jobIdentity(row,workloadName(row.workload));
    const settlement = element("div", null, "usage-entry");
    settlement.append(element("strong", usageBilling(row).summary),
      element("small", row.role === "provider" ? "Provider" : "Job owner", "subtle"));
    const trigger = recordButton("View usage", row.attempt, () => showUsage(row,trigger));
    const cpu = element("div", null, "usage-entry");
    cpu.append(element("span",usageCpuTime(row.cpu_us)),element("small","CPU time","subtle usage-cpu-label"));
    return [identity,settlement,cpu,trigger];
  }), filtered ? "No usage matches these filters." : "No recorded usage receipts.");
  labelResponsiveTable("usage");
}
function billingScript(path) {
  let pending;
  return () => pending ??= new Promise((resolve, reject) => {
    const script = document.createElement("script");
    script.src = path;
    script.onload = () => resolve();
    script.onerror = () => {
      script.remove();
      pending = undefined;
      reject(new Error("Could not load billing controls."));
    };
    document.head.append(script);
  });
}
const loadUsageHistory = billingScript("/usage-history.js");
const loadCheckoutRecovery = billingScript("/checkout-recovery.js");
let usageHistory;
let usageViewRequest = 0;
async function openUsageHistory(machine, job) {
  const requestId = ++usageViewRequest;
  const panel = el("usage-statement");
  if (!usageHistory) {
    const status = element("p", "Loading usage history…", "subtle");
    status.setAttribute("role", "status");
    panel.replaceChildren(status);
    try {
      await loadUsageHistory();
    } catch {
      if (requestId === usageViewRequest && !el("account-usage").hidden) {
        status.textContent = "Could not load usage history.";
        panel.append(buttonFor("Retry loading usage", () => openUsageHistory(machine, job)));
      }
      return;
    }
    if (requestId !== usageViewRequest || el("account-usage").hidden) return;
    usageHistory = poolUsageHistory.mount(panel, {
      list: async (params, signal) => (await request("/usage/search?" + params, "GET", undefined, undefined, {}, signal)).json(),
      exportCsv: async (params, signal) => (await request("/usage/export?" + params, "GET", undefined, undefined, {}, signal)).blob(),
      render: renderUsageHistory,
      cpuTime: value => usageCpuTime(value),
      amount: (value, asset) => formatAmount(asset,value),
    });
    renderCreditActivity();
  }
  return machine ? usageHistory.forMachine(machine) : job ? usageHistory.forJob(job) : usageHistory.open();
}

const formatDate = value => value ? new Date(value).toLocaleString() : null;
const startDeadlineFormat = new Intl.DateTimeFormat(undefined,{dateStyle:"medium",timeStyle:"long"});
const inexactNumber = value => typeof value === "number" && !Number.isSafeInteger(value);
const integer = value => inexactNumber(value) ? "Exact amount unavailable"
  : value == null ? "0" : BigInt(value).toLocaleString();
const assetNames = new Map([
  ["contribution", "Contribution credits"], ["purchased-usd", "Purchased compute (USD)"],
  ["promotional", "Promotional credits"], ["cash-payable-usd", "Provider earnings (USD)"],
  ["provider-payable-usd", "Provider earnings (USD)"], ["owner", "Own machines"],
]);
function formatMillionths(value,group = true) {
  const units = BigInt(value ?? 0);
  const sign = units < 0n ? "−" : "";
  const absolute = units < 0n ? -units : units;
  const fraction = (absolute % 1_000_000n).toString().padStart(6, "0").replace(/0+$/, "");
  const whole = absolute / 1_000_000n;
  return sign + (group ? whole.toLocaleString() : whole.toString()) + (fraction ? "." + fraction : "");
}
function amountParts(asset, value) {
  if (!asset || value == null) return {text:"Not recorded"};
  if (asset === "owner") return {text:"No charge"};
  if (inexactNumber(value)) return {text:"Exact amount unavailable"};
  const unit = asset === "contribution" ? "credits" : asset.endsWith("-usd") ? "USD" : asset;
  return {number:formatMillionths(value),unit};
}
function formatAmount(asset, value) {
  const amount = amountParts(asset,value);
  return amount.text ?? `${amount.number} ${amount.unit}`;
}

function amountLabel(asset, value, suffix = "") {
  const amount = amountParts(asset,value);
  const label = element("span",amount.text,"quote-amount");
  if (!amount.text) label.append(element("span",amount.number,"exact-amount-number")," " + amount.unit + suffix);
  return label;
}

function quoteMetrics(rows) {
  const list = element("dl",null,"quote-metrics");
  for (const [label,value] of rows) {
    const item = element("div");
    const metric = element("dd");
    metric.append(value);
    item.append(element("dt",label),metric);
    list.append(item);
  }
  return list;
}
function usageBilling(row) {
  const asset = row.tariff?.asset;
  const provider = row.role === "provider";
  const amount = value => value == null ? "Not recorded" : formatAmount(asset,value);
  switch (row.hold_state) {
    case "held":
      return {summary:"Funds reserved",fields:[["Currently reserved",amount(row.reserved_base_units)]]};
    case "settled": {
      const charge = amount(row.charge_base_units ?? row.charge);
      const fields = [
        [provider ? "Recorded earnings" : "Final charge",charge],
        ["Originally reserved",amount(row.reserved_base_units)],
        ["Released to job owner",amount(row.released_base_units)],
      ];
      if (provider && asset === "purchased-usd") fields.push(["Earnings balance","Provider payable (USD)"]);
      return {summary:`${charge} ${provider ? "earned" : "charged"}`,fields};
    }
    case "released":
      return {summary:"Hold released",fields:[
        ["Originally reserved",amount(row.reserved_base_units)],
        ["Released to job owner",amount(row.released_base_units)],
      ]};
    default:
      return {summary:asset === "owner" ? "Own machines · No charge" : "Settlement status unavailable",fields:[]};
  }
}

function usageCpuTime(value) {
  return value == null || inexactNumber(value) ? "Not recorded" : formatMillionths(value) + " s";
}
function machineUsageButton(label, machine) {
  const button = buttonFor(label, () => openView("account-usage",{usageMachine:machine}));
  button.className = "secondary";
  return button;
}

function showUsage(row, trigger) {
  const panel = el("usage-detail");
  const heading = el("usage-detail-title");
  const billing = usageBilling(row);
  const provider = row.role === "provider";
  const rate = row.tariff?.cpu_rate;
  const values = [
    ["Billing status",row.hold_state === "settled" ? "Settled" : billing.summary],
    ...billing.fields,
    ["Role",provider ? "Provider" : "Job owner"],
    ["Workload",workloadName(row.workload)],
    ...attemptActivity.gpuFailureFields(row.gpu_memory_failure,(value,asset)=>formatAmount(asset,value)),
    ["Measured CPU time",usageCpuTime(row.cpu_us)],attemptActivity.cpuQuota(row),
    ["Billing meter",row.tariff?.meter],
    ...(billingBasis(row.tariff ?? {}) ? [["Pricing",billingBasis(row.tariff)]] : []),
    ...(row.tariff?.asset === "owner" || row.tariff?.meter === "gpu-result-v1" ? [] : [["CPU rate per CPU-second",rate == null ? null : formatAmount(row.tariff?.asset,rate)]]),
    ...poolUsageHistory.creditCarryFields(row),
    ...attemptActivity.gpuUsageFields(row,usageCpuTime),
    ["Attempt ID",row.attempt],["Job ID",row.job],...poolUsageHistory.machineValue(row),
  ];
  heading.replaceChildren(element("bdi",row.job_label || workloadName(row.workload)), " usage");
  el("usage-breakdown").replaceChildren(...values.flatMap(([label,value]) =>
    [element("dt",label),element("dd",value ?? "Not recorded")]));
  const actions = el("usage-detail-actions");
  usageAttempt?.clear();
  actions.replaceChildren();
  if (!provider) {
    const job = buttonFor("View job", () => openView("job-history",{inspect:{id:row.job}}));
    job.className = "secondary";
    actions.append(job);
  }
  if (row.machine_id) actions.append(machineUsageButton("View machine usage",row.machine_id));
  const evidence = attemptEvidence(selectedView,true);
  usageAttempt = evidence;
  evidence.update([row.attempt]);
  actions.append(evidence.element);
  usageDetailTrigger = trigger;
  panel.hidden = false;
  heading.focus();
}

el("close-usage-detail").onclick = () => {
  el("usage-detail").hidden = true;
  usageAttempt?.clear();
  el("usage-detail-actions").replaceChildren();
  if (usageDetailTrigger?.isConnected) usageDetailTrigger.focus();
  else focusView("account-usage");
};

let capacityGeneration = 0;
async function showCapacity(cursors = [null]) {
  const current = ++capacityGeneration;
  const after = cursors.at(-1);
  const sample = el("capacity-sample");
  try {
    const path = "/capacity" + (after ? "?" + new URLSearchParams({after}) : "");
    const data = await (await request(path)).json();
    if (current !== capacityGeneration) return;
    const ownerHeading = row => {
      const box = element("div", null, "owner-cell");
      box.append(element("strong", row.owner));
      if (row.mine) box.append(element("small", "Your machines"));
      return box;
    };
    const columns = [
      ["Machines","online_providers","providers",1], ["CPU cores","online_cpu_millis","cpu_millis",1000],
      ["GPU devices","online_gpus","gpus",1], ["Memory (MiB)","online_ram_mib","ram_mib",1],
      ["Temporary disk (MiB)","online_scratch_mib","scratch_mib",1],
    ];
    const cells = row => columns.map(([,recent,visible,scale]) => capacityCell(row[recent]/scale,row[visible]/scale));
    const empty = "No provider offers are visible to your account.";
    table("capacity", ["Provider owner",...columns.map(([label]) => label)],
      data.providers.map(row => [ownerHeading(row),...cells(row)]),empty);
    const mobileCards = el("capacity-cards");
    mobileCards.replaceChildren(...data.providers.map(row => {
      const card = element("article",null,"flow-step capacity-card");
      const heading = element("h3",row.owner);
      const values = element("dl");
      values.append(...cells(row).map((cell,index) => {
        const pair = element("div");
        const detail = element("dd");
        detail.append(cell);
        pair.append(element("dt",columns[index][0]),detail);
        return pair;
      }));
      card.append(heading);
      if (row.mine) card.append(element("p","Your machines","subtle"));
      card.append(values);
      return card;
    }));
    if (!data.providers.length) mobileCards.append(element("p",empty,"subtle"));
    const totals = data.totals;
    const cards = el("offer-metrics");
    cards.replaceChildren(
      metric("Machines with recent reports",totals?.online_providers ?? "Unavailable"),
      metric("CPU cores reported",totals ? totals.online_cpu_millis / 1000 : "Unavailable"),
      metric("GPU devices reported",totals?.online_gpus ?? "Unavailable"),
      metric("Reported memory (MiB)",totals?.online_ram_mib?.toLocaleString() ?? "Unavailable"));
    cards.hidden = false;
    const profile = data.dispatch_profiles?.["runsc-nvidia-v1"];
    el("capacity-readiness-title").textContent = profile?.qualified ? "GPU profile qualified" :
      profile?.qualified === false ? "GPU dispatch unavailable" : "GPU qualification status unavailable";
    el("capacity-readiness-note").textContent = gpuProfileIssue(profile);
    el("capacity-readiness").hidden = false;
    sample.textContent = `Updated ${formatDate(data.sampled_at)} · Reports from the last ${data.online_window_seconds} seconds count as recent. Each row shows recent / total visible limits. The pool checks availability and reservations when assigning work.`;
    const pages = el("capacity-pages");
    pages.replaceChildren();
    if (cursors.length > 1) pages.append(buttonFor("Previous owners", () => showCapacity(cursors.slice(0, -1))));
    if (data.next) pages.append(buttonFor("Next owners", () => showCapacity(cursors.concat(data.next))));
  } catch {
    if (current === capacityGeneration) sample.textContent = "Could not refresh capacity. Any offers below are from the last successful check.";
  }
}
function capacityCell(recent, total) {
  const node = element("div", null, "capacity-cell");
  node.append(element("strong", recent.toLocaleString() + " recent"), element("small", total.toLocaleString() + " visible"));
  return node;
}
el("capacity-new-job").onclick = () => { showView("new-job"); focusView("new-job"); };
el("capacity-refresh").onclick = action(async () => {
  await Promise.all([showCapacity(), refresh()]);
});

let scheduleListLoaded = false;
let selectedSchedule = null;
let scheduleSelection = 0;
let occurrenceSelection = 0;
let editPreview = "";
const schedulePath = id => "/schedule/" + id;
let scheduleRoute = "/schedules/search";
const scheduleFeedback = el("schedule-search-feedback");
const scheduleRowButton = id => el("schedules").querySelector(`[data-schedule="${id}"]`);
const scheduleHistory = pagedHistory("schedules", "id", "schedules", (rows, route) => {
  const focusedSchedule = el("schedules").contains(document.activeElement)
    && document.activeElement.dataset.schedule;
  const filtered = new URL(route, location.origin).search.length > 0;
  table("schedules", ["Schedule","Status","Schedule time zone","Next eligibility",""], rows.map(row => {
    const open = buttonFor("View schedule", () => openSchedule(row.id,{focus:true}));
    open.className = "secondary";
    return scheduleTiming.scheduleRow(row,workloadName(row.template),open);
  }), filtered ? "No schedules match these filters." : "No schedules on this page.");
  scheduleTiming.layoutTable(el("schedules").querySelector("table"),"schedule-list-table");
  el("schedules").removeAttribute("aria-busy");
  scheduleFeedback.textContent = rows.length ? `${rows.length} ${rows.length === 1 ? "schedule" : "schedules"} on this page` : "";
  scheduleListLoaded = true;
  if (focusedSchedule) (scheduleRowButton(focusedSchedule) ?? el("schedule-filter")).focus({preventScroll:true});
}, {
  loading() {
    el("schedules").setAttribute("aria-busy","true");
    scheduleFeedback.textContent = "Loading schedules…";
  },
  error(error, hasPage) {
    el("schedules").removeAttribute("aria-busy");
    const retry = buttonFor("Retry schedule search", () => scheduleHistory.refresh(scheduleRoute));
    retry.className = "secondary";
    scheduleFeedback.replaceChildren(error.message + (hasPage ? " Showing the previous results. " : " "), retry);
  },
  pageFocus() { scheduleFeedback.focus(); },
});
el("schedule-search").onsubmit = event => {
  event.preventDefault();
  const query = scheduleTiming.searchParameters({q:el("schedule-filter").value.trim(),status:el("schedule-state").value});
  scheduleRoute = "/schedules/search" + (query.size ? "?" + query : "");
  void loadSchedules();
};
el("schedule-state").onchange = () => el("schedule-search").requestSubmit();
el("schedule-clear").onclick = () => {
  el("schedule-search").reset();
  el("schedule-filter").focus();
  el("schedule-search").requestSubmit();
};
const occurrenceHistory = pagedHistory("occurrences", "id", "runs", rows => {
  ++occurrenceSelection;
  el("occurrence-snapshot").hidden = true;
  table("occurrences", ["Eligible at", "State", "Revision", "Job", ""], rows.map(row => [
    scheduleTiming.runTime(row), scheduleTiming.runState(row), row.revision,
    row.job ? recordButton("View job", row.job, () => {
      showView("job-history");
      return showJob(row.job);
    }) : null,
    buttonFor("View run", async event => {
      const trigger = event.currentTarget;
      const view = scheduleSelection;
      const selected = ++occurrenceSelection;
      const raw = await (await request(schedulePath(row.schedule_id) + "/history/" + row.id)).text();
      if (view !== scheduleSelection || selected !== occurrenceSelection) return;
      const run = JSON.parse(raw);
      const panel = el("occurrence-snapshot");
      const eligible = element("p");
      eligible.append("Eligible at ", scheduleTiming.runTime(run));
      const evidence = element("details");
      const payload = element("pre");
      evidence.append(element("summary", "Raw occurrence record"), payload);
      evidence.ontoggle = () => { if (evidence.open) payload.textContent = raw; };
      const close = buttonFor("Close run details", () => {
        ++occurrenceSelection;
        panel.hidden = true;
        if (trigger.isConnected) trigger.focus();
      });
      close.className = "secondary";
      panel.replaceChildren(element("h3", "Run details"), eligible,
        element("p", scheduleTiming.runState(run) + " · Revision " + run.revision), evidence, close);
      if (!run.timing_snapshot) panel.insertBefore(element("p", "The original timing rule is unavailable for this run.", "subtle"), evidence);
      panel.hidden = false;
      if (!el("schedule-workspace").hidden) panel.focus();
    })
  ]), "No recorded runs on this page.");
  scheduleTiming.layoutTable(el("occurrences").querySelector("table"),"schedule-run-table");
}, {
  error(_error, hasPage) {
    if (!selectedSchedule) return;
    const path = schedulePath(selectedSchedule.id) + "/history";
    const retry = buttonFor("Retry run history", () => occurrenceHistory.refresh(path));
    retry.className = "secondary";
    if (!hasPage) el("occurrences").replaceChildren();
    el("occurrences").querySelector(".run-history-error")?.remove();
    const feedback = element("p", "Run history is unavailable." + (hasPage ? " Showing previous runs." : ""), "run-history-error");
    feedback.append(" ", retry);
    el("occurrences").append(feedback);
  },
});

function loadSchedules() {
  return scheduleHistory.load(scheduleRoute);
}
function readSchedule(id) {
  return request(schedulePath(id)).then(r => r.text()).then(parseJobJson);
}
function renderScheduleStatus(data, stale = false) {
  const t = data.timing;
  const pattern = scheduleTiming.patternLabel(t);
  const description = t.kind === "cron" ? [pattern, ...(pattern === "Custom recurrence" ? [t.expression] : []), t.timezone].join(" · ") : "One-time run · " + scheduleTiming.previewLabel(t.at, t);
  const next = !stale && scheduleTiming.nextTime(data)?.textContent;
  const spendingCap = data.job.quote && formatAmount(data.job.quote.asset, data.budget_base_units ?? data.job.quote.budget);
  el("schedule-status").textContent = [
    data.label ? workloadName(data.job.template) : null, (stale ? "Last known: " : "") + scheduleTiming.scheduleState(data), description, "Revision " + data.revision,
    next && "Next eligible " + next, spendingCap && "Per-run cap " + spendingCap,
  ].filter(Boolean).join(" · ");
}
async function openSchedule(id, {focus = false, confirmed, notice} = {}) {
  const view = ++scheduleSelection;
  if (selectedSchedule?.id !== id) {
    selectedSchedule = null;
    occurrenceHistory.clear();
    el("occurrences").replaceChildren();
    el("schedule-detail").hidden = true;
  }
  el("schedule-editor").hidden = true;
  el("schedule-edit").disabled = false;
  el("occurrence-snapshot").hidden = true;
  el("occurrence-snapshot").textContent = "";
  const data = confirmed ?? await readSchedule(id);
  if (view !== scheduleSelection) return;
  selectedSchedule = data;
  el("schedule-title").textContent = data.label || workloadName(data.job.template) + " · " + id.slice(0, 8);
  renderScheduleStatus(data);
  el("schedule-control-feedback").hidden = !notice;
  el("schedule-control-feedback").textContent = notice ?? "";
  const control = el("schedule-control");
  control.textContent = data.paused ? "Resume schedule" : "Pause future runs";
  control.disabled = false;
  delete control.dataset.refreshStatus;
  control.hidden = !data.paused && !data.next_at;
  el("schedule-id").textContent = data.id;
  el("schedule-detail").hidden = false;
  if (focus && !el("schedule-workspace").hidden) el("schedule-title").focus();
  void occurrenceHistory.load(schedulePath(id) + "/history");
  return true;
}
el("schedule-back").onclick = () => {
  const schedule = selectedSchedule;
  ++scheduleSelection;
  selectedSchedule = null;
  occurrenceHistory.clear();
  el("schedule-detail").hidden = true;
  const statusFilter = new URL(scheduleRoute, location.origin).searchParams.get("status");
  const status = schedule?.paused ? "paused" : schedule?.next_at ? "scheduled" : "finished";
  const row = schedule && (!statusFilter || statusFilter === status) && scheduleRowButton(schedule.id);
  (row || el("schedule-filter")).focus();
};
el("schedules-refresh").onclick = action(async () => {
  if (scheduleListLoaded) await scheduleHistory.refresh(scheduleRoute);
  else await loadSchedules();
  if (selectedSchedule && el("schedule-editor").hidden) await openSchedule(selectedSchedule.id);
});
el("schedule-control").onclick = action(async () => {
  const data = selectedSchedule;
  const control = el("schedule-control");
  if (!data || control.disabled) return;
  control.disabled = true;
  const view = scheduleSelection;
  const isCurrent = () => view === scheduleSelection;
  const isVisible = () => !el("schedule-workspace").hidden;
  const read = () => readSchedule(data.id);
  const feedback = el("schedule-control-feedback");
  const refreshing = Boolean(control.dataset.refreshStatus);
  try {
    const wanted = !data.paused;
    const operation = wanted ? "/pause" : "/resume";
    notify("Checking schedule status…");
    const outcome = refreshing
      ? {record:await read(), feedback:"Schedule status refreshed."}
      : await scheduleTiming.reconcileControl({
        id:data.id, paused:wanted, read,
        write:async () => {
          const path = schedulePath(data.id) + operation + scheduleTiming.controlQuery(data);
          return (await request(path, "POST", {})).json();
        },
      });
    if (!isCurrent()) return;
    if (!outcome.record) {
      renderScheduleStatus(data,true);
      control.dataset.refreshStatus = "true";
      control.textContent = "Refresh schedule status";
      control.disabled = false;
      feedback.hidden = false;
      feedback.textContent = outcome.feedback;
      if (isVisible()) {
        notify("");
        control.focus();
      }
      return;
    }
    if (await openSchedule(data.id,{focus:true, confirmed:outcome.record, notice:outcome.warning ? outcome.feedback : null})) {
      if (isVisible()) notify(outcome.warning ? "" : outcome.feedback);
      await scheduleHistory.refresh(scheduleRoute);
    }
  } catch (error) {
    if (isCurrent() && isVisible()) {
      if (refreshing) {
        feedback.textContent = "Current schedule status is still unavailable. Try refreshing again.";
        notify("");
      } else {
        notify(error.message,true);
      }
    }
  } finally {
    if (isCurrent()) control.disabled = false;
  }
});
function resetEditPreview() {
  editPreview = "";
  el("edit-dates").hidden = true;
  el("edit-submit").textContent = "Preview changes";
}
function closeEditor() {
  el("schedule-editor").hidden = true;
  el("edit-input").value = "";
  el("schedule-edit").disabled = false;
}
el("schedule-edit").onclick = () => {
  const {job, timing:t, options} = selectedSchedule;
  el("edit-timing").value = t.kind;
  editTiming.load(t);
  el("edit-max-active").value = options.max_active_runs;
  el("edit-catch-count").value = options.catch_up_count;
  el("edit-catch-age").value = options.catch_up_age_s;
  el("edit-job").value = display(job);
  el("edit-input").value = "";
  updateTimingFields("edit-");
  resetEditPreview();
  el("schedule-edit").disabled = true;
  el("schedule-editor").hidden = false;
};
el("edit-cancel").onclick = closeEditor;
el("edit-timing").onchange = () => {
  updateTimingFields("edit-");
  resetEditPreview();
};
el("schedule-editor").addEventListener("input", resetEditPreview);
el("schedule-editor").onsubmit = async event => {
  event.preventDefault();
  await action(async () => {
    const fields = el("edit-fields");
    if (fields.disabled) return;
    const {id, revision} = selectedSchedule;
    const view = scheduleSelection;
    const options = scheduleOptions("edit-", el("edit-timing").value);
    const job = parseJobJson(el("edit-job").value);
    const file = el("edit-input").files[0];
    fields.disabled = true;
    el("message").textContent = "";
    try {
      const t = await editTiming.read();
      if (view !== scheduleSelection) return;
      if (editPreview !== display(t)) {
        await previewDates(t, "edit-dates");
        if (view !== scheduleSelection) return;
        el("edit-submit").textContent = "Save changes";
        editPreview = display(t);
        el("edit-dates").querySelector("h3").focus();
        return;
      }
      await stageInput(job, file);
      await request(schedulePath(id), "PUT", {revision, definition:{job, timing:t, options}});
      el("message").textContent = "Schedule updated. Future runs use the saved revision.";
      if (view === scheduleSelection) closeEditor();
      await Promise.all([loadSchedules(), view === scheduleSelection && openSchedule(id)]);
    } finally { fields.disabled = false; }
  })();
};

let updateGuide;
let guideProgress = {};
function updateChecklist(changes) {
  guideProgress = {...guideProgress, ...changes};
  updateGuide?.(guideProgress);
}

let homeSummaryRevision = 0;
const homeJobCounts = [["home-attention-count","attention"],["home-active","active"],["home-ready","ready"]];
function renderHomeJobs(jobs, report) {
  const sections = report?.sections;
  updateChecklist({jobs: sections?.recent?.count ?? jobs.length, verified: sections?.verified?.count});
  for (const [id,key] of homeJobCounts) {
    el(id).textContent = sections?.[key]?.count ?? "Unavailable";
  }
  el("home-summary-status").textContent = report?.sampled_at
    ? "Account jobs checked " + formatDate(report.sampled_at)
    : "Account job counts unavailable.";
  const ready = sections?.ready?.jobs ?? [];
  el("home-pickup").hidden = !ready.length;
  renderHomeList(el("home-pickup-jobs"),ready.slice(0,3),{readyOnly:true});
  const attention = sections?.attention?.jobs ?? [];
  el("home-attention").hidden = !attention.length;
  renderHomeList(el("home-attention-jobs"),attention.slice(0,3));
  renderHomeList(el("home-jobs"),jobs.slice(0,5),{empty:"Your submitted jobs will appear here."});
  const sampleAvailable = !jobs.length && templates.some(template => template.kind === "line-stats");
  const create = el("home-create-job");
  create.textContent = sampleAvailable ? "Open text sample" : "Create a job";
  el("home-workspace-note").hidden = sampleAvailable;
  el("home-sample-note").hidden = !sampleAvailable;
  create.onclick = async () => {
    await openView("new-job");
    if (!sampleAvailable || el("new-job").hidden || sampleInput) return;
    if (chosenTemplate()?.kind === "line-stats" && el("job").value === generatedJobText && !selectedInputs().length) {
      await useSampleInput();
    } else {
      notify("Your draft is open. Use the sample text file under Input files when Text statistics is selected.");
    }
  };
}
function renderHomeList(box, jobs, {empty, readyOnly = false} = {}) {
  box.replaceChildren();
  if (!jobs.length) {
    if (empty) box.append(element("p",empty,"subtle"));
    return;
  }
  const list = element("ul", null, "recent-jobs");
  for (const job of jobs) {
    const info = element("div");
    info.append(jobIdentity(job));
    if (readyOnly) {
      const count = job.ready_to_collect;
      info.append(element("small",count === 1 ? "1 output ready" : count + " outputs ready","subtle"));
      if (job.first_pickup_deadline) {
        const due = element("time","Collect by " + formatDate(job.first_pickup_deadline),"subtle pickup-deadline");
        due.dateTime = job.first_pickup_deadline;
        info.append(due);
      }
    } else {
      const deadline = job.task_states?.queued && !job.cancelled && startDeadlineText(job.first_start_deadline);
      info.append(element("small",deadline || formatDate(job.created) || "Time unavailable"));
    }
    const open = recordButton(readyOnly ? "Collect outputs" : "View job", job.job, async () => {
      showView("job-history");
      await showJob(job.job,{readyOnly});
    });
    const item = element("li");
    const outcome = element("div", null, "home-job-outcome");
    if (!readyOnly) {
      const progress = element("div", null, "job-progress");
      updateJobProgress(progress, job);
      outcome.append(progress);
    }
    outcome.append(open);
    item.append(info, outcome);
    list.append(item);
  }
  box.append(list);
}
async function loadHomeSummary() {
  const revision = ++homeSummaryRevision;
  const status = el("home-summary-status");
  const previous = status.textContent;
  try {
    const report = await (await request("/jobs/overview")).json();
    if (revision !== homeSummaryRevision) return;
    if (!Array.isArray(report.sections?.recent?.jobs)) throw Error("Missing account job summary.");
    renderHomeJobs(report.sections.recent.jobs,report);
  } catch (error) {
    if (revision !== homeSummaryRevision) return;
    updateChecklist({jobs:undefined, verified:undefined});
    if ([401,403].includes(error.status)) {
      for (const [id] of homeJobCounts) el(id).textContent = "Unavailable";
      el("home-attention").hidden = true;
      el("home-attention-jobs").replaceChildren();
      el("home-pickup").hidden = true;
      el("home-pickup-jobs").replaceChildren();
      el("home-jobs").replaceChildren(element("p","Job access unavailable.","subtle"));
      status.textContent = "Could not verify access to your jobs. Unlock the client and check again.";
      return;
    }
    status.textContent = previous.startsWith("Account jobs checked ")
      ? "Update failed. " + previous
      : previous.startsWith("Update failed.") ? previous : "Account job counts unavailable.";
  }
}
let upcomingRevision = 0, upcomingChecked;
async function loadHomeSchedules() {
  const revision = ++upcomingRevision;
  const status = el("home-upcoming-status");
  const list = el("home-upcoming-list");
  list.setAttribute("aria-busy","true");
  try {
    const report = await (await request("/schedules/upcoming?limit=4")).json();
    if (revision !== upcomingRevision) return;
    const focused = list.contains(document.activeElement) ? document.activeElement.dataset.schedule : null;
    list.replaceChildren(...report.schedules.map(row => {
      const item = element("li");
      const summary = element("div",null,"home-upcoming-info");
      summary.append(scheduleTiming.upcomingIdentity(row,workloadName(row.template)),scheduleTiming.nextTime(row));
      const open = buttonFor("View schedule",async () => {
        showView("schedule-workspace");
        await Promise.all([loadSchedules(),openSchedule(row.id,{focus:true})]);
      });
      open.className = "secondary";
      open.dataset.schedule = row.id;
      open.setAttribute("aria-label","View schedule for " + (row.label || workloadName(row.template)));
      item.append(summary,open);
      return item;
    }));
    const due = scheduleTiming.dueMessage(report.due_count);
    upcomingChecked = formatDate(report.checked_at);
    status.textContent = [report.schedules.length ? "Times show when jobs become eligible." : "No future eligibility times.",due].filter(Boolean).join(" ");
    if (focused) (list.querySelector(`[data-schedule="${focused}"]`) ??
      el("home-upcoming-title").parentElement.querySelector("button")).focus({preventScroll:true});
  } catch (error) {
    if (revision !== upcomingRevision) return;
    if ([401,403].includes(error.status)) {
      upcomingChecked = undefined;
      list.replaceChildren();
      status.textContent = "Could not verify access to your schedules.";
    } else {
      status.textContent = upcomingChecked ? "Could not refresh schedules. Last checked " + upcomingChecked :
        "Could not load upcoming schedules. Use Refresh overview to retry.";
    }
  } finally {
    if (revision === upcomingRevision) list.removeAttribute("aria-busy");
  }
}
function refreshHome() {
  return Promise.all([loadHomeSummary(),loadHomeSchedules(),restoreSavedPickup(),loadBalances()]);
}
el("home-summary-refresh").onclick = action(refreshHome);

let balancesRequest = 0;
let balancesChecked;
let creditWallet;
// Balances can arrive on the home screen before usage-history.js loads.
function renderCreditActivity() {
  if (!usageHistory) return;
  poolUsageHistory.renderCreditActivity(el("credit-activity"), creditWallet, (value, asset) => formatAmount(asset, value));
}
function renderBalances(wallets) {
  table("balances", ["Balance type", "Total", "Reserved", "Available"],
    wallets.map(row => [assetNames.get(row.asset) ?? row.asset,
      formatMillionths(row.balance_base_units ?? row.balance),
      formatMillionths(row.reserved_base_units ?? row.reserved),
      formatMillionths(row.available_base_units ?? row.available)]),
    "Balances appear after credits or purchased compute are added.");
  creditWallet = wallets.find(wallet => wallet.asset === "contribution");
  updateChecklist({activity:creditWallet ? creditWallet.credit_activity : null});
  renderCreditActivity();
  for (const value of document.querySelectorAll("[data-balance]")) {
    const wallet = wallets.find(row => row.asset === value.dataset.balance);
    value.textContent = formatMillionths(wallet?.available_base_units ?? wallet?.available);
  }

  const eligible = wallets.filter(w => ["contribution", "purchased-usd"].includes(w.asset));
  function periodCell(period, asset) {
    if (!period) return "Unavailable";
    const cell = element("div", null, "allowance-amount");
    cell.append(element("strong", formatAmount(asset, period.remaining_base_units)),
      element("small", "of " + formatAmount(asset, period.cap_base_units), "subtle"));
    return cell;
  }
  table("spending-allowances", ["Payment method", "Daily remaining", "Monthly remaining"],
    eligible.map(w => [assetNames.get(w.asset) ?? w.asset, periodCell(w.spending_allowances?.daily, w.asset),
      periodCell(w.spending_allowances?.monthly, w.asset)]),
    "Allowances appear when you have a compute balance.");
  const snapshot = eligible.find(w => w.spending_allowances)?.spending_allowances;
  const periods = el("spending-periods");
  periods.replaceChildren();
  if (snapshot) {
    periods.append(element("p", "Includes held reservations and settled charges for each UTC period. Your available balance also applies at dispatch."),
      element("p", `Next resets in your local time. Daily ${formatDate(snapshot.daily.resets_at)} · Monthly ${formatDate(snapshot.monthly.resets_at)}`));
  }
  balancesChecked = snapshot ? formatDate(snapshot.observed_at) : new Date().toLocaleString();
  el("balances-freshness").textContent = "Checked " + balancesChecked;
}

async function loadBalances() {
  const refreshButton = el("balances-refresh");
  const freshness = el("balances-freshness");
  const requestId = ++balancesRequest;
  refreshButton.disabled = true;
  freshness.textContent = "Checking balances…";
  try {
    const wallets = await (await request("/balances")).json();
    if (requestId === balancesRequest) renderBalances(wallets);
  } catch {
    if (requestId === balancesRequest) {
      updateChecklist({activity:undefined});
      freshness.textContent = balancesChecked ? "Could not refresh. Showing balances checked " + balancesChecked + "."
        : "Could not load balances. Retry with Refresh balances.";
    }
  } finally {
    if (requestId === balancesRequest) refreshButton.disabled = false;
  }
}
el("balances-refresh").onclick = action(loadBalances);

async function refresh() {
  const homeRevision = ++homeSummaryRevision;
  const balanceLoad = balancesRequest;
  const [data] = await Promise.all([request("/api").then(response => response.json()),refreshJobPools()]);
  const selection=el("catalog").value;
  dispatchProfiles = data.dispatch_profiles;
  templates = data.catalog.map(e => JSON.parse(e.payload))
    .sort((left, right) => left.max.gpus - right.max.gpus);
  const catalog = el("catalog");
  const gpuIssue = gpuProfileIssue(dispatchProfiles?.["runsc-nvidia-v1"]);
  catalog.replaceChildren(...templates.map(t => {
    const unavailable = t.max.gpus > 0 && gpuIssue;
    const option = new Option(workloadName(t.kind) + " · v" + t.version + (unavailable ? " · GPU dispatch unavailable" : ""), templateKey(t));
    option.disabled = Boolean(unavailable);
    return option;
  }));
  const catalogNote = el("gpu-catalog-note");
  catalogNote.hidden = !gpuIssue || !templates.some(t => t.max.gpus > 0);
  catalogNote.textContent = catalogNote.hidden ? "" : gpuIssue;
  if (selection && templates.some(t => templateKey(t) === selection)) catalog.value = selection;
  else if (selection && el("job").value) {
    const unavailable = new Option(selection + " (unavailable)", selection, false, true);
    unavailable.disabled = true;
    catalog.prepend(unavailable);
  }
  if (!el("job").value) makeJob();
  else if (chosenTemplate()) {
    showTemplateInfo(chosenTemplate());
    setDraftControls();
  }
  else {
    showTemplateInfo(null);
    el("catalog-info").textContent = "This version is no longer available. Choose another workload.";
  }
  updateJobSummary();
  if (homeRevision === homeSummaryRevision) renderHomeJobs(data.jobs,data.job_overview);
  if (balanceLoad === balancesRequest) renderBalances(data.balances);
}
el("catalog").onchange = makeJob;
function quoteMatches(quote, inputs) {
  return quote && quote.revision === draftRevision && quote.draft === el("job").value
    && quote.inputs.length === inputs.length && quote.inputs.every((input, index) => input === inputs[index])
    && Date.now() < quote.expires;
}
async function reviewQuote({job, inputs}) {
  if (quoteMatches(draftQuote, inputs)) return draftQuote;
  const revision = draftRevision;
  const draft = el("job").value;
  await stageInputs(job, inputs);
  const result = await (await request("/quote", "POST", job)).json();
  const quote = {revision, draft, job, inputs, result, expires:Date.now() + quoteLifetimeMs};
  if (!quoteMatches(quote, selectedInputs())) return;
  renderQuote(quote);
  draftQuote = quote;
  return quote;
}
function chargeLimits({job, result}) {
  const maximum = result.maximum_per_attempt_base_units ?? result.maximum_per_attempt;
  const cap = result.budget_base_units ?? job.quote.budget;
  return {maximum, cap, capTooLow:maximum != null && !inexactNumber(maximum)
    && !inexactNumber(cap) && BigInt(cap) < BigInt(maximum)};
}
function quoteRates({job,result}) {
  const tariff = result.tariff;
  const fields = [];
  if (result.maximum_per_run_base_units != null && job.tasks.length > 1) {
    fields.push(["Maximum for one attempt per task", amountLabel(tariff.asset,result.maximum_per_run_base_units)]);
  }
  if (tariff.meter !== "gpu-result-v1") {
    fields.push(["Maximum CPU rate", amountLabel(tariff.asset,tariff.cpu_rate," per CPU-second")]);
    if (job.resources.gpus) fields.push(["Maximum GPU rate", amountLabel(tariff.asset,tariff.gpu_rate," per estimated GPU-active second")]);
  }
  return fields;
}
const quoteFundingMessages = new Map([
  ["dispatch_funding_unavailable", "Choose an enabled payment method or ask the pool operator which methods are available."],
  ["job_spending_cap", "The job cap is below the required reservation."],
  ["insufficient_available_funds", "The available balance is below the required reservation."],
  ["daily_spending_cap", "The remaining daily allowance is below the required reservation."],
  ["monthly_spending_cap", "The remaining monthly allowance is below the required reservation."],
]);

function quoteFundingPanel(quote, asset) {
  if (asset === "owner" || !Array.isArray(quote.funding_blockers)) return null;
  const periods = quote.spending_allowances;
  const rows = [["Available balance",amountLabel(asset, quote.available_wallet_base_units ?? quote.available_wallet)]];
  if (periods?.daily && periods?.monthly) {
    rows.push(["Daily remaining",amountLabel(asset, periods.daily.remaining_base_units)],
      ["Monthly remaining",amountLabel(asset, periods.monthly.remaining_base_units)]);
  }
  const panel = element("section", null, "quote-funding-review");
  panel.append(element("h4", "Funding at this check"), quoteMetrics(rows));
  const blockers = quote.funding_blockers;
  for (const code of blockers) {
    const warning = code === "daily_spending_cap" && periods?.daily?.over_limit
      ? "This account is already over its daily spending cap."
      : code === "monthly_spending_cap" && periods?.monthly?.over_limit
        ? "This account is already over its monthly spending cap."
        : quoteFundingMessages.get(code);
    if (warning) panel.append(element("p", warning, "quote-funding-warning"));
  }
  panel.append(element("p", "The pool checks funding again when it assigns each attempt.", "subtle"));
  if (blockers.some(code => code !== "job_spending_cap")) {
    const details = buttonFor(blockers.includes("insufficient_available_funds") ? "View balances" : "View spending allowances",
      () => openView("account-usage"));
    details.className = "secondary";
    panel.append(details);
  }
  return panel;
}

function quotePoolCheck(job, result) {
  const fit = result.pool_fit;
  if (Object.hasOwn(poolFitLabels,fit?.status)) {
    const detail = element("div",null,"quote-pool-fit");
    detail.append(element("strong",`Pool check · ${job.pool}`),element("p",poolFitLabels[fit.status]),
      element("small",`Checked ${formatDate(fit.sampled_at) ?? "at an unknown time"} · No capacity reserved`,"subtle"));
    return detail;
  }
  return null;
}

function renderQuote(quote) {
  const {job, result} = quote;
  const box = el("estimate-result");
  const {tariff} = result;
  box.replaceChildren(element("h3", "Price estimate"));
  const amounts = element("dl", null, "usage-breakdown quote-amounts");
  const add = (label, value) => {
    const metric = element("dd");
    metric.append(value);
    amounts.append(element("dt", label),metric);
  };
  const asset = tariff.asset;
  const funding = quoteFundingPanel(result, asset);
  const {maximum, cap, capTooLow} = chargeLimits(quote);
  const maximumDisplay = formatAmount(asset,maximum);
  add("Maximum per attempt",maximumDisplay);
  const profiles = wavProfiles(job);
  if (profiles) add("FLAC codec profile", [...profiles].sort((a,b)=>a-b).join(", "));
  if (asset !== "owner") {
    add("Spending limit across all attempts", formatAmount(asset,cap));
    const balance = result.available_wallet_base_units ?? result.available_wallet;
    if (!funding && balance != null) add("Available balance", formatAmount(asset, balance));
    for (const [name,value] of quoteRates(quote)) add(name,value);
  }
  box.append(amounts, element("p", `Meter ${tariff.meter} · ${result.tasks} ${result.tasks === 1 ? "task" : "tasks"} · RAM and scratch included · No transfer fee`));
  if (asset !== "owner" && billingBasis(tariff)) box.append(element("p", billingBasis(tariff)));
  const overflowTerms = attemptActivity.gpuOverflowTerms(tariff,result.retry_board_pricing,(value,type)=>formatAmount(type,value));
  if (overflowTerms) box.append(element("p",overflowTerms));
  if (!result.dispatch_profile_qualified) box.append(element("p", "This pool has no qualified dispatch profile for this workload."));
  else if (!result.affordable_first_attempt && !funding) {
    box.append(element("p",capTooLow
      ? `Raise the cap to at least ${maximumDisplay} for the first attempt.`
      : "The available balance cannot cover the first attempt. Add funds or choose another payment method."));
  }
  if (funding) box.append(funding);
  const fit = quotePoolCheck(job,result);
  if (fit) box.append(fit);
  box.hidden = false;
}
el("estimate").onclick = action(async () => {
  const selection = selectedJobDefinition(true);
  clearEstimate();
  estimatingJob = true;
  updateSubmitAction();
  try { await reviewQuote(selection); }
  finally {
    estimatingJob = false;
    updateSubmitAction();
  }
});
function updateSubmitAction() {
  const confirmation = el("submit");
  let issue = "";
  try { issue = gpuDraftIssue(parseJobJson(el("job").value)); } catch { /* Show JSON validation in the draft summary. */ }
  const profileStatus = el("submission-profile-status");
  profileStatus.textContent = issue;
  profileStatus.hidden = !issue;
  el("estimate").disabled = Boolean(issue || estimatingJob);
  const review = submissionReview?.quote.result;
  confirmation.disabled = el("estimate").disabled || review?.dispatch_profile_qualified === false ||
    Boolean(review?.funding_blockers?.includes("dispatch_funding_unavailable"));
  const actionRegion = submissionReview ? el("paid-review-action") : el("draft-submit-actions");
  if (confirmation.parentElement !== actionRegion) actionRegion.prepend(confirmation);
  const immediate = el("timing").value === "immediate";
  if (el("job-asset").value !== "owner") {
    el("submit").textContent = submissionReview
      ? (immediate ? "Confirm & submit job" : "Confirm & save schedule")
      : (immediate ? "Review costs" : "Review schedule & costs");
  } else {
    el("submit").textContent = immediate ? "Submit job" : previewKey ? "Save schedule" : "Preview schedule";
  }
}
el("edit-reviewed-spending").onclick = () => el("job-budget").focus();

function clearSubmissionReview() {
  clearTimeout(reviewExpiry);
  submissionReview = undefined;
  el("paid-review").hidden = true;
  el("paid-review-action").hidden = true;
  updateSubmitAction();
}
function resetPreview() {
  previewKey = "";
  el("dates").hidden = true;
  clearEstimate();
}
el("timing").onchange = () => {
  updateTimingFields();
  resetPreview();
};
for (const id of ["max-active", "catch-count", "catch-age"]) {
  el(id).oninput = resetPreview;
}

el("another").onclick = () => {
  el("another").hidden = true;
  el("submit").hidden = false;
  el("confirmation").textContent = "";
  el("message").textContent = "";
  el("job-name").value = "";
  draftJobName();
  resetPreview();
  updateJobSummary();
};

async function pendingKey(json) {
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(json)));
  return "pool-pending-" + Array.from(hash, b => b.toString(16).padStart(2, "0")).join("");
}

async function reviewPaidSubmission(selection, t, timingKey) {
  const revision = draftRevision;
  const dates = t.kind === "immediate" ? [] : await previewDates(t, "dates");
  if (revision !== draftRevision) return;
  const quote = await reviewQuote(selection);
  if (!quote) return;

  const {maximum, cap, capTooLow} = chargeLimits(quote);
  const {asset} = quote.job.quote;
  const box = el("paid-review");
  const heading = t.kind === "immediate" ? "Review spending" : "Review spending per run";
  const maximumDisplay = formatAmount(asset, maximum);
  const amounts = quoteMetrics([
    ["Maximum per attempt", amountLabel(asset, maximum)],
    [t.kind === "immediate" ? "Cap across attempts" : "Cap per scheduled run", amountLabel(asset, cap)],
    ...quoteRates(quote),
  ]);
  const label = el("job-name").value.trim();
  const content = el("paid-review-content");
  const title = element("h2",heading);
  title.id = "paid-review-title";
  content.replaceChildren(
    title,
    ...(label ? [element("p", label, "review-job-name")] : []),
    element("p", `${quote.job.tasks.length} ${quote.job.tasks.length === 1 ? "task" : "tasks"} · Pool ${quote.job.pool}`,"subtle"),
    amounts,
    element("p", billingBasis(quote.job.quote) || "Billed by measured aggregate CPU time.", "subtle"),
  );
  const overflowTerms = attemptActivity.gpuOverflowTerms(quote.job.quote,quote.result.retry_board_pricing,(value,type)=>formatAmount(type,value));
  if (overflowTerms) content.append(element("p",overflowTerms));
  if (dates.length) {
    const next = scheduleTiming.previewLabel(dates[0], t);
    content.append(element("p", `${scheduleTiming.patternLabel(t)} · Next eligible time: ${next}.`, "subtle"));
  }
  box.hidden = false;
  el("estimate-result").hidden = true;
  if (capTooLow) {
    const edit = buttonFor("Edit spending cap", () => el("job-budget").focus());
    edit.className = "secondary";
    content.append(element("p", `Raise the cap to at least ${maximumDisplay} to cover the first attempt.`, "paid-review-warning"), edit);
    return;
  }
  const funding = quoteFundingPanel(quote.result, asset);
  if (funding) content.append(funding);
  else if (!quote.result.affordable_first_attempt) {
    content.append(element("p", t.kind === "immediate"
      ? "The current balance cannot cover the first attempt. The job can wait for funds until its start deadline."
      : "The current balance cannot cover the first attempt. Add funds before the scheduled run can start.", "paid-review-warning"));
    const balance = buttonFor("View balances", () => openView("account-usage"));
    balance.className = "secondary";
    content.append(balance);
  }
  if (!quote.result.dispatch_profile_qualified) {
    content.append(element("p", "The coordinator has not qualified this dispatch profile for this workload.", "paid-review-warning"));
  }

  const fit = quotePoolCheck(quote.job,quote.result);
  if (fit) content.append(fit);
  submissionReview = {quote, timingKey};
  el("paid-review-action").hidden = false;
  updateSubmitAction();
  reviewExpiry = setTimeout(() => {
    const hadFocus = box.contains(document.activeElement);
    clearEstimate();
    content.replaceChildren(title,element("p", "Quote expired. Review costs again before submitting."));
    box.hidden = false;
    if (hadFocus) el("submit").focus();
  }, Math.max(0, quote.expires - Date.now()));
}
let pendingSubmission;
let submissionRecoveryLoading = false;

function isSubmissionId(value) {
  return typeof value === "string" && /^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/i.test(value);
}

async function loadSubmissionRecovery() {
  if (pendingSubmission || submissionRecoveryLoading) return;
  submissionRecoveryLoading = true;
  const notice = el("submission-recovery-unavailable");
  try {
    const saved = await (await request("/submission-recovery")).json();
    if (saved.request_id !== null && !isSubmissionId(saved.request_id)) {
      throw Error("Invalid saved request reference.");
    }
    if (!pendingSubmission && saved.request_id) {
      pendingSubmission = {requestId:saved.request_id};
      renderSubmissionRecovery("This client saved an unconfirmed request. Check its status with the pool.");
    }
    notice.hidden = true;
  } catch {
    notice.hidden = Boolean(pendingSubmission);
  } finally {
    submissionRecoveryLoading = false;
  }
}

el("submission-recovery-reload").onclick = loadSubmissionRecovery;

function renderSubmissionRecovery(update, focus = false) {
  const nav = document.querySelector("[data-view=new-job]");
  nav.textContent = pendingSubmission ? "Resolve submission" : "New job";
  nav.toggleAttribute("data-submission-pending",Boolean(pendingSubmission));
  const panel = el("submission-recovery");
  const fields = el("submission-fields");
  const resolving = Boolean(pendingSubmission);
  el("run-title").textContent = resolving ? "Resolve submission" : "Submit a pool job";
  el("run-intro").hidden = resolving;
  panel.hidden = !resolving;
  fields.inert = resolving;
  fields.hidden = resolving && !pendingSubmission.payload;
  if (!pendingSubmission) return;
  el("submission-recovery-unavailable").hidden = true;
  el("submission-reference-id").textContent = pendingSubmission.requestId;
  el("submission-resend").hidden = !pendingSubmission.payload;
  const sending = Boolean(pendingSubmission.sending);
  panel.setAttribute("aria-busy",String(sending));
  for (const id of ["submission-check","submission-resend","submission-withdraw"]) el(id).disabled = sending;
  el("submission-recovery-status").textContent = update ??
    "We haven’t confirmed whether the pool accepted this request. Check before editing or submitting another job.";
  if (focus && !el("new-job").hidden) el("submission-recovery-title").focus();
}

async function forgetSubmission(entry) {
  await request("/submission/" + entry.requestId + "/acknowledge", "POST", {});
  if (pendingSubmission === entry) pendingSubmission = undefined;
  renderSubmissionRecovery();
}

async function finishSubmission(result, entry, viewAtStart) {
  if (result.state === "rejected") {
    if (typeof result.message !== "string" || !result.message.trim()) throw Error("The pool returned an invalid rejection receipt.");
    entry.payload = undefined;
    const detail = result.message.slice(0, 300);
    try {
      await forgetSubmission(entry);
    } catch {
      throw Error(detail + " Check pool status again to clear this request.");
    }
    resetPreview();
    el("submission-rejection-status").textContent = detail;
    el("submission-rejection").hidden = false;
    if (selectedView === viewAtStart && !el("new-job").hidden) el("submission-rejection-title").focus();
    else notify(detail, true);
    return;
  }
  if (isSubmissionId(result.job) === isSubmissionId(result.schedule)) throw Error("The pool did not return one job or schedule ID.");
  if (pendingSubmission !== entry) return;
  entry.payload = undefined;
  const confirmation = el("confirmation");
  const open = async () => {
    if (result.job) {
      showView("job-history");
      await showJob(result.job);
    } else {
      showView("schedule-workspace");
      await Promise.all([loadSchedules(), openSchedule(result.schedule)]);
    }
  };
  const addLink = () => confirmation.append(" ", buttonFor(result.job ? "View job" : "View schedule", open));
  confirmation.textContent = result.schedule ? "Schedule saved." : "Job submitted.";
  if (result.schedule) scheduleListLoaded = false;
  try {
    await forgetSubmission(entry);
  } catch {
    addLink();
    throw Error("The pool accepted this request. Check pool status again to clear its saved reference.");
  }
  if (selectedView !== viewAtStart || el("new-job").hidden) addLink();
  el("submit").hidden = true;
  el("another").hidden = false;
  clearEstimate();
  el("job-name").value = "";
  draftJobName();
  updateJobSummary();
  refresh().catch(error => notify("Submission accepted. Overview refresh failed. " + error.message, true));
  if (selectedView === viewAtStart && !el("new-job").hidden) await open();
}

async function sendSubmission(entry, viewAtStart) {
  if (entry.sending) return;
  entry.sending = true;
  renderSubmissionRecovery("Sending your submission to the pool…");
  try {
    const result = await (await request("/submit", "POST", {...entry.payload, request_id:entry.requestId})).json();
    await finishSubmission(result,entry,viewAtStart);
  } catch (error) {
    entry.sending = false;
    if (pendingSubmission !== entry) throw error;
    if (error.code === "submission_pending" && isSubmissionId(error.requestId)) {
      pendingSubmission = {requestId:error.requestId};
      renderSubmissionRecovery("There is already a saved request for this account. Resolve it to continue.", true);
      return;
    }
    if (["submission_invalid", "submission_storage_unavailable"].includes(error.code) && !entry.previouslySent) {
      pendingSubmission = undefined;
      renderSubmissionRecovery();
      if (error.code === "submission_storage_unavailable") el("submission-recovery-unavailable").hidden = false;
      throw error;
    }
    entry.previouslySent = true;
    const message = entry.payload ? "We couldn’t confirm this submission. " + error.message : error.message;
    renderSubmissionRecovery(message,true);
  }
}

async function recoverSubmission(action) {
  const entry = pendingSubmission;
  if (!entry || entry.sending) return;
  const view = selectedView;
  if (action === "retry") {
    if (entry.payload) await sendSubmission(entry,view);
    return;
  }
  if (action === "withdraw" && !window.confirm("Withdraw this request if it hasn’t been accepted? If it has, you’ll open the existing job or schedule.")) return;
  entry.sending = true;
  renderSubmissionRecovery(action === "withdraw" ? "Withdrawing the unconfirmed request…" : "Checking pool status…");
  let update;
  try {
    const path = "/submission/" + entry.requestId;
    const receipt = await (await (action === "withdraw" ? request(path + "/withdraw","POST",{}) : request(path))).json();
    if (pendingSubmission !== entry) return;
    if (["accepted","rejected"].includes(receipt.state)) await finishSubmission(receipt,entry,view);
    else if (receipt.state === "withdrawn") {
      entry.payload = undefined;
      try {
        await forgetSubmission(entry);
      } catch {
        throw Error("The pool withdrew this request. Check pool status again to clear its saved reference.");
      }
      clearEstimate();
      notify("Request withdrawn. You can edit and submit again.");
      if (!el("new-job").hidden) el("submit").focus();
    } else if (receipt.state === "unconfirmed") {
      update = entry.payload
        ? "The pool has no committed result yet. Check again, resend the same request, or withdraw it to edit your draft."
        : "The pool has no committed result yet. Check again or withdraw the original request before submitting a new one.";
    } else throw Error("The pool returned an unknown submission status.");
  } catch (error) {
    if (pendingSubmission !== entry) throw error;
    update = error.message;
  } finally {
    entry.sending = false;
    if (pendingSubmission === entry) renderSubmissionRecovery(update);
  }
}

el("submission-check").onclick = action(() => recoverSubmission());
el("submission-resend").onclick = action(() => recoverSubmission("retry"));
el("submission-withdraw").onclick = action(() => recoverSubmission("withdraw"));

async function submitDraft(job, t, options, viewAtStart, label) {
  const payload = {job, timing:t};
  if (label) payload.label = label;
  if (options.max_active_runs !== 1 || options.catch_up_count) payload.options = options;
  if (pendingSubmission || selectedView !== viewAtStart || el("new-job").hidden) return;
  el("submission-rejection").hidden = true;
  const entry = {requestId:crypto.randomUUID(),payload};
  pendingSubmission = entry;
  await sendSubmission(entry, viewAtStart);
}

el("submit").onclick = action(async () => {
  const fields = el("submission-fields");
  if (pendingSubmission || fields.disabled || el("submit").disabled || el("submit").hidden) return;
  const label = draftJobName();
  if (!el("job-name").reportValidity()) return;
  const selection = selectedJobDefinition(true);
  const viewAtStart = selectedView;
  const options = scheduleOptions("", el("timing").value);
  fields.disabled = true;
  let reviewShown = false;
  try {
    const t = await jobTiming.read();
    if (selectedView !== viewAtStart || el("new-job").hidden) return;
    if (selection.job.quote.asset !== "owner") {
      const timingKey = display({t, options});
      const review = submissionReview;
      if (review?.timingKey === timingKey && quoteMatches(review.quote, selection.inputs)) {
        await submitDraft(review.quote.job, t, options, viewAtStart, label);
      } else {
        clearSubmissionReview();
        await reviewPaidSubmission(selection, t, timingKey);
        reviewShown = !el("paid-review").hidden;
      }
    } else if (t.kind !== "immediate" && previewKey !== display(t)) {
      await previewDates(t, "dates");
      previewKey = display(t);
      updateSubmitAction();
      el("dates").querySelector("h3").focus();
    } else {
      await stageInputs(selection.job, selection.inputs);
      await submitDraft(selection.job, t, options, viewAtStart, label);
    }
  } finally {
    fields.disabled = false;
    if (reviewShown && selectedView === viewAtStart && !el("new-job").hidden) {
      el("paid-review").scrollIntoView({block:"start"});
      el("paid-review").focus({preventScroll:true});
    }
  }
});
el("refresh").onclick=action(async () => {
  await loadJobHistory();
    if (selectedJob) await showJob(selectedJob, {focus:false, taskFilter:jobInspection?.taskFilter});
});
async function showClient(session) {
  if (!session) await request("/session-ready");
  const paired = location.search === "?tour=workspace";
  if (paired) history.replaceState(history.state, "", location.pathname);
  import("/client-unlock.js").then(({mountWorkspaceGuide}) => {
    updateGuide = mountWorkspaceGuide(el("workspace-guide"), { start: paired || !session, navigate: openView });
    updateGuide(guideProgress);
  }).catch(() => {
    el("workspace-guide").textContent = "Could not load the workspace tour. Reload to retry.";
  });
  void loadSubmissionRecovery();
  void restoreSavedPickup();
  void loadHomeSchedules();
  el("client-unlock").hidden = true;
  document.querySelector("main").hidden = false;
  el("signout").hidden = false;
  try { await refresh(); }
  catch (error) {
    el("home-jobs").replaceChildren(element("p", "Could not load recent jobs.", "subtle"),
      buttonFor("Retry loading jobs", refresh));
    for (const [id] of homeJobCounts) el(id).textContent = "Unavailable";
    el("home-summary-status").textContent = "Account job counts unavailable.";
    for (const balance of el("client-home").querySelectorAll("[data-balance]")) {
      if (balance.textContent === "…") balance.textContent = "Unavailable";
    }
    notify(error.message,true);
  }
}
action(async () => {
  let session;
  try { session = await (await request("/session-ready")).json(); }
  catch (error) {
    if (error.status !== 401) throw error;
    document.querySelector("main").hidden = true;
    el("signout").hidden = true;
    const panel = el("client-unlock");
    panel.hidden = false;
    const { mountUnlock } = await import("/client-unlock.js");
    const unmount = mountUnlock(panel, async code => {
      await request("/unlock-client","POST",{code});
      await showClient();
      unmount();
    });
    return;
  }
  await showClient(session);
})();

async function loadPeerHealth() {
  const status = el("peer-status");
  try {
    const peer = await (await request("/peer-status")).json();
    status.textContent = "Local input policy: " + peer.input_receivers.mode + " · Checked " + new Date().toLocaleTimeString();
    el("peer-metrics").replaceChildren(
      metric("Input access reports pending", peer.admission_reports_pending),
      metric("Sender reports pending", peer.source_reports_pending),
      metric("Transfers awaiting confirmation", peer.source_transfers_unconfirmed),
      metric("Send allowance used this hour (bytes)", integer(peer.hourly_reserved_bytes)),
    );
  } catch (error) {
    status.textContent = "Peer health is unavailable.";
    el("peer-metrics").replaceChildren();
    throw error;
  }
}
el("peer-refresh").onclick = action(loadPeerHealth);

let paymentSettingsRead = 0;
async function loadPaymentSettings() {
  const read = ++paymentSettingsRead;
  const status = el("payment-status");
  const purchase = el("purchase-flow");
  const provider = el("provider-payment-controls");
  provider.hidden = true;
  purchase.replaceChildren();
  status.textContent = "Checking pool payment settings…";
  try {
    const [config] = await Promise.all([request("/payment-settings").then(r => r.json()), loadCheckoutRecovery()]);
    if (read !== paymentSettingsRead || el("payments-workspace").hidden) return;
    provider.hidden = !(config.enabled && config.mode === "test" && config.can_purchase);
    status.textContent = provider.hidden ? "Test payment actions are unavailable." : "Stripe test mode";
    checkoutRecovery.mount(purchase,{
      surface:"client", config,
      createOrder: ({order,cents}) => request("/payment-checkout","POST",{id:order,cents}).then(r => r.json()),
      readOrder: order => request("/payment-record/orders/" + order).then(r => r.json()),
      listOrders: () => request("/payment-orders").then(r => r.json()),
    });
  } catch {
    if (read === paymentSettingsRead) {
      status.textContent = "Payment settings are unavailable. Open Payments again to retry.";
    }
  }
}
function paymentLink(target, result, host, label) {
  const url = new URL(result.url);
  if (result.mode !== "test" || url.protocol !== "https:" || url.hostname !== host || url.port || url.username || url.password) {
    throw Error("The pool did not return a valid test payment link.");
  }
  const link = element("a", label, "button secondary");
  link.href = url.href;
  link.target = "_blank";
  link.rel = "noopener noreferrer";
  el(target).replaceChildren(link);
}

function amountInCents(id) {
  const field = el(id);
  if (!field.checkValidity()) throw Error("Enter a valid USD amount.");
  const cents = Math.round(field.valueAsNumber * 100);
  if (!Number.isSafeInteger(cents) || cents < 1 || cents > 100000) throw Error("Enter a valid USD amount.");
  return cents;
}

const uuidPattern = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i;
async function withSubmitDisabled(form, handler) {
  const button = form.querySelector("button");
  if (button.disabled) return;
  button.disabled = true;
  try { await handler(); } finally { button.disabled = false; }
}

el("payment-lookup").onsubmit = action(async event => {
  event.preventDefault();
  await withSubmitDisabled(event.currentTarget, async () => {
    const id = el("payment-id").value.trim();
    if (!uuidPattern.test(id)) throw Error("Enter a complete payment record ID.");
    el("payment-record").replaceChildren();
    const kind = el("payment-kind").value;
    const result = await (await request("/payment-record/" + kind + "/" + id)).json();
    const amount = result.cents == null ? null : (result.cents / 100).toLocaleString(undefined, {style:"currency",currency:"USD"});
    table("payment-record", ["Test record", "Status", "Amount", "Review reason"], [[id, readableCode(result.state), amount, result.review_reason]]);
  });
});
el("payment-onboard").onclick = action(async () => {
  const button = el("payment-onboard");
  button.disabled = true;
  try {
    const result = await (await request("/payment-onboard", "POST", {})).json();
    paymentLink("onboard-link", result, "connect.stripe.com", "Open Stripe test onboarding");
  } finally { button.disabled = false; }
});

el("operation-kind").onchange = () => {
  const refund = el("operation-kind").value === "refund";
  el("operation-order-label").hidden = !refund;
  el("operation-order").required = refund;
};
el("payment-operation").onsubmit = action(async event => {
  event.preventDefault();
  await withSubmitDisabled(event.currentTarget, async () => {
    const cents = amountInCents("operation-amount");
    const order = el("operation-kind").value === "refund" ? el("operation-order").value.trim() : null;
    if (order !== null && !uuidPattern.test(order)) throw Error("Enter a complete purchase order ID.");
    if (!window.confirm(order ? "Request the test refund?" : "Request a transfer of test provider earnings?")) return;
    const key = await pendingKey(JSON.stringify(["test-operation", cents, order]));
    const operation = sessionStorage.getItem(key) || crypto.randomUUID();
    sessionStorage.setItem(key, operation);
    const result = await (await request("/payment-operation", "POST", {operation, cents, order})).json();
    if (result.mode !== "test" || result.operation !== operation) throw Error("Test payment request could not be confirmed.");
    sessionStorage.removeItem(key);
    el("operation-result").textContent = "Request recorded. Operation " + operation + ".";
    el("payment-kind").value = "operations";
    el("payment-id").value = operation;
  });
});
let renderSubmission;
const batchUploadKey = "pool-batch-upload";
let batchUpload = readBatchUpload();
let batchUploadMissing = false;
let batchReceipt;
let batchSending = false;
let batchReceiptStale = false;
let batchReceiptFetch = 0;
let batchReceiptPoll;
let batchTools;
let batchPage = 0;
const BATCH_PAGE_SIZE = 25;
let batchFiltersMount;
let batchJobIds = [];
let batchJobEntries = new Map();
let batchProgress = new Map();
let batchProgressCells = new Map();
let batchProgressFilter = "";
let batchProgressPage = 0;
let batchProgressPoll;
let batchProgressRequest;
let batchProgressCheckedAt;
let batchProgressFailures = 0;
let batchProgressAccessLost = false;
let batchProgressStale = true;
let batchInspectorTrigger;
function readBatchUpload() {
  try {
    const saved = JSON.parse(sessionStorage.getItem(batchUploadKey));
    if (isSubmissionId(saved?.id) && /^[a-f0-9]{64}$/.test(saved.digest)) return saved;
  } catch { /* The browser has no readable pending upload reference. */ }
  return null;
}
function rememberBatchUpload(upload) {
  if (upload) {
    sessionStorage.setItem(batchUploadKey, JSON.stringify(upload));
  } else {
    try { sessionStorage.removeItem(batchUploadKey); }
    catch { /* The saved receipt can still be checked after reload. */ }
  }
  batchUpload = upload;
  batchUploadMissing = false;
}

function readyBatchJobs() {
  if (batchProgressStale) return [];
  const deadline = id => Date.parse(batchProgress.get(id)?.first_pickup_deadline) || Infinity;
  return batchJobIds.filter(id => batchProgress.get(id)?.ready_to_collect > 0)
    .sort((a,b) => deadline(a) - deadline(b));
}

const batchPickup = resultBatchControls({
  acrossJobs:true,
  target: () => {
    const pending = resultBatch?.receipt && (resultBatch.running || (batchHasFiles(resultBatch) && !resultBatch.saved));
    return {receipt:pending ? resultBatch.receipt : batchReceipt?.id};
  },
  readyCount: () => readyBatchJobs().length,
  startPickup: () => collectReadyFiles({receipt:batchReceipt.id},readyBatchJobs().map(id => {
    const entry = batchJobEntries.get(id);
    return {id,label:entry.label || `Request ${entry.number}`};
  })),
});
batchPickup.panel.hidden = true;
el("batch-pickup").append(batchPickup.panel);

function batchStates(job) {
  const tasks = job?.task_states ?? {};
  return {
    queued: Boolean(tasks.queued),
    running: !job?.cancelled && Boolean(tasks.leased || tasks.started),
    attention: Boolean(queueFinding(job) || tasks.failed || tasks.expired ||
      tasks.recovering || tasks.completed_uncollected || tasks.cancel_requested ||
      tasks.termination_unconfirmed || tasks.awaiting_delivery > (job?.ready_to_collect ?? 0)),
    pickup: job?.ready_to_collect > 0,
  };
}

function batchNextStep(job) {
  if (!job) return "Waiting for coordinator status.";
  const states = job.task_states ?? {};
  const notes = [];
  if (job.ready_to_collect) notes.push("Collect by " + formatDate(job.first_pickup_deadline));
  if (states.awaiting_delivery > job.ready_to_collect) notes.push("Some outputs are unavailable. Check task details.");
  if (states.queued && !job.cancelled) {
    const finding = queueFinding(job);
    notes.push(finding ? "Last dispatch finding: " + finding : "Waiting for assignment.");
    if (finding) {
      const funding = queueFundingRows(job);
      if (funding.length) notes.push(funding.map(([label, value]) => label + " " + value).join(" · ") + ".");
    }
  }
  const deadline = states.queued && !job.cancelled && startDeadlineText(job.first_start_deadline);
  if (deadline) notes.push(deadline + ".");
  if (states.recovering) notes.push("Waiting for the provider to reconnect.");
  if (states.cancel_requested || states.termination_unconfirmed) notes.push("Waiting for provider stop confirmation.");
  if (states.failed) notes.push("Open task details to inspect the failure before running again.");
  if (states.expired) notes.push("Start deadline passed.");
  if (states.completed_uncollected) notes.push("Pickup window closed.");
  return notes.join(" ");
}

function updateBatchTaskProgress(cell, job) {
  const singleState = job?.task_count === 1 && Object.entries(job.task_states ?? {}).find(([,count]) => count === 1)?.[0];
  if (!singleState) {
    updateJobProgress(cell, job ?? {}, false);
    return;
  }
  const state = singleState === "awaiting_delivery"
    ? job.ready_to_collect ? "ready_to_collect" : "output_unavailable"
    : singleState;
  if (cell.dataset.summary === state) return;
  cell.dataset.summary = state;
  delete cell.dataset.progress;
  cell.replaceChildren(resultBadge(state));
}

function updateBatchProgressRows() {
  for (const [id, {identity, workload, progress, next, open}] of batchProgressCells) {
    const job = batchProgress.get(id);
    const entry = batchJobEntries.get(id);
    if (!entry) continue;
    const kind = job ? workloadName(job.template) : "";
    const title = entry.label || kind || "Job";
    if (identity.textContent !== title) identity.textContent = title;
    if (workload.textContent !== (entry.label ? kind : "")) workload.textContent = entry.label ? kind : "";
    updateBatchTaskProgress(progress, job);
    const note = batchNextStep(job);
    if (next.textContent !== note) next.textContent = note;
    const label = !batchProgressStale && job?.ready_to_collect ? "Collect outputs" : "View tasks";
    if (open.textContent !== label) {
      open.textContent = label;
    }
    const accessible = label + " for " + (entry.label ? entry.label + ", request " : "request ") + entry.number;
    if (open.getAttribute("aria-label") !== accessible) open.setAttribute("aria-label",accessible);
  }
}

function renderBatchProgress() {
  batchPickup.paint();
  const query = el("batch-progress-search").value.trim().toLowerCase();
  const matched = batchJobIds.filter(id => {
    const job = batchProgress.get(id);
    if (batchProgressFilter && !batchStates(job)[batchProgressFilter]) return false;
    return !query || [id, batchJobEntries.get(id).request, batchJobEntries.get(id).label, job && workloadName(job.template)]
      .some(value => value?.toLowerCase().includes(query));
  });
  renderBatchFilters();
  el("batch-progress-clear").hidden = !batchProgressFilter && !query;
  const box = el("batch-progress-rows");
  if (box.contains(document.activeElement)) {
    updateBatchProgressRows();
    return;
  }
  batchProgressPage = Math.min(batchProgressPage, Math.max(0, Math.ceil(matched.length / BATCH_PAGE_SIZE) - 1));
  const offset = batchProgressPage * BATCH_PAGE_SIZE;
  const page = matched.slice(offset, offset + BATCH_PAGE_SIZE);
  el("batch-progress-prev").disabled = offset === 0;
  el("batch-progress-next").disabled = offset + page.length >= matched.length;
  el("batch-progress-prev").hidden = el("batch-progress-next").hidden = matched.length <= BATCH_PAGE_SIZE;
  const pageLabel = page.length ? `Showing ${offset + 1}–${offset + page.length} of ${matched.length} jobs` : "No jobs match this filter.";
  if (el("batch-progress-page").textContent !== pageLabel) el("batch-progress-page").textContent = pageLabel;
  const visible = [...batchProgressCells.keys()];
  if (visible.length !== page.length || !visible.every((id, index) => id === page[index]) || !box.childNodes.length) {
    batchProgressCells = new Map(page.map(id => {
      const identity = element("bdi",null,"batch-request-name");
      const workload = element("small",null,"subtle batch-request-workload");
      const heading = element("div", null, "batch-job-id");
      const label = element("small", `Entry ${batchJobEntries.get(id).number} · `, "subtle");
      label.append(element("code", id.slice(0, 8)));
      heading.append(identity, workload, label);
      const progress = element("div", null, "job-progress");
      const next = element("p", null, "batch-job-next");
      const open = recordButton("View tasks", id, () => openBatchJob(id));
      return [id, {identity, workload, heading, progress, next, open}];
    }));
    table("batch-progress-rows", ["Job", "Task progress", "What happens next", ""],
      [...batchProgressCells.values()].map(row => [row.heading, row.progress, row.next, row.open]), "No jobs match this filter.");
    if (page.length) box.setAttribute("aria-label", "Batch jobs table");
  }
  updateBatchProgressRows();
}

function openBatchJob(id, taskFilter = !batchProgressStale && batchProgress.get(id)?.ready_to_collect > 0 ? "ready" : "all") {
  batchInspectorTrigger = batchProgressCells.get(id)?.open;
  el("batch-job-inspector").hidden = false;
  el("batch-job-inspector").append(el("job-inspector"));
  return showJob(id, {taskFilter});
}

function closeBatchJob(focus = true) {
  stopJobInspection();
  ++selectedView;
  el("detail").replaceChildren();
  clearOutput();
  el("jobs-inspector").append(el("job-inspector"));
  el("batch-job-inspector").hidden = true;
  if (focus) (batchInspectorTrigger?.isConnected ? batchInspectorTrigger : el("batch-progress-title")).focus();
  batchInspectorTrigger = null;
}

function renderBatchFilters() {
  if (el("batch-workspace").hidden || !batchJobIds.length) return;
  const panel = el("batch-state-filters");
  batchFiltersMount ??= import("/client-unlock.js").then(({ mountBatchProgressFilters }) =>
    mountBatchProgressFilters(panel, selectBatchProgress));
  void batchFiltersMount.then(render => {
    const jobs = batchProgress.size ? batchJobIds.map(id => batchStates(batchProgress.get(id))) : null;
    render(batchProgressFilter, jobs);
  }).catch(() => {
    batchFiltersMount = undefined;
    panel.textContent = "Progress filters are unavailable. Refresh progress to retry.";
  });
}
function selectBatchProgress(filter) {
  batchProgressFilter = filter;
  batchProgressPage = 0;
  renderBatchProgress();
}

function setBatchProgressFreshness(message, time = "") {
  setJobText(el("batch-progress-state"),message);
  const separator = message.endsWith(".") || message.endsWith("…") ? " " : " · ";
  setJobText(el("batch-progress-time"),message && time ? separator + time : time);
}

function stopBatchProgress() {
  clearTimeout(batchProgressPoll);
  batchProgressStale = true;
  if (!batchProgressRequest) return;
  batchProgressRequest.abort();
  batchProgressRequest = undefined;
  el("batch-progress-refresh").removeAttribute("aria-busy");
}

async function refreshBatchProgress({replace = false} = {}) {
  if (!batchJobIds.length || el("batch-workspace").hidden || document.hidden) return;
  if (replace) stopBatchProgress();
  if (batchProgressRequest) return;
  clearTimeout(batchProgressPoll);
  const controller = new AbortController();
  const deadline = setTimeout(() => controller.abort(),8000);
  const refresh = el("batch-progress-refresh");
  batchProgressRequest = controller;
  refresh.setAttribute("aria-busy","true");
  const lastChecked = batchProgressCheckedAt ? "Last checked " + batchProgressCheckedAt : "";
  if (batchProgressStale && !batchProgressAccessLost) {
    setBatchProgressFreshness("Checking batch progress…",lastChecked);
    updateBatchProgressRows();
    batchPickup.paint();
  }
  const expected = new Set(batchJobIds);
  try {
    const jobs = await (await request("/job-progress", "POST", {jobs:[...expected]}, undefined, {}, controller.signal)).json();
    if (controller !== batchProgressRequest) return;
    batchProgress = new Map(jobs.filter(job => expected.has(job?.job) && job.task_states)
      .map(job => [job.job,job]));
    batchProgressCheckedAt = new Date().toLocaleTimeString();
    batchProgressFailures = 0;
    batchProgressAccessLost = false;
    batchProgressStale = false;
    const missing = expected.size - batchProgress.size;
    const unavailable = missing ? `${missing} ${missing === 1 ? "job status" : "job statuses"} unavailable` : "";
    setBatchProgressFreshness(unavailable,"Checked " + batchProgressCheckedAt);
    renderBatchProgress();
  } catch (error) {
    if (controller !== batchProgressRequest) return;
    batchProgressStale = true;
    if ([401,403].includes(error.status)) {
      batchProgressAccessLost = true;
      batchProgressCheckedAt = undefined;
      batchProgress.clear();
      if (!el("batch-job-inspector").hidden) {
        if (el("batch-job-inspector").contains(document.activeElement)) refresh.focus();
        closeBatchJob(false);
      }
      setBatchProgressFreshness(error.status === 401
        ? "Sign in again to see batch progress."
        : "This account cannot read batch progress.");
      renderBatchProgress();
    } else {
      batchProgressFailures = Math.min(batchProgressFailures + 1,3);
      setBatchProgressFreshness(batchProgress.size
        ? "Live progress unavailable. Showing last known job states."
        : "Progress unavailable. Use Refresh progress to try again.",lastChecked);
      updateBatchProgressRows();
      batchPickup.paint();
    }
  } finally {
    clearTimeout(deadline);
    if (controller === batchProgressRequest) {
      batchProgressRequest = undefined;
      refresh.removeAttribute("aria-busy");
      if (!batchProgressAccessLost && (batchProgressFailures || batchProgress.size < expected.size ||
          [...batchProgress.values()].some(job => Object.entries(job.task_states).some(([state,count]) =>
            count && !finishedTaskStates.has(state))))) {
        batchProgressPoll = setTimeout(() => refreshBatchProgress(),15000 * 2 ** batchProgressFailures);
      }
    }
  }
}

function showBatchRestore(message, loading = false) {
  const note = el("batch-restore-status");
  const button = el("batch-restore-retry");
  if (!message && document.activeElement === button) {
    if (batchReceipt) el("batch-receipt-title").focus();
    else focusView("batch-workspace");
  }
  el("batch-restore").hidden = !message;
  if (note.textContent !== message) note.textContent = message;
  button.disabled = loading;
  el("batch-restore-close").hidden = !batchUpload || loading;
}

async function restoreLatestBatch(delay = 4000, id = batchUpload?.id ?? batchReceipt?.id) {
  clearTimeout(batchReceiptPoll);
  const read = ++batchReceiptFetch;
  const checkingUpload = id && id === batchUpload?.id;
  if (checkingUpload) {
    batchUploadMissing = false;
    updateBatchControls();
  }
  if (checkingUpload || !batchReceipt) showBatchRestore("Checking for a saved batch receipt…", true);
  let receipt;
  try {
    const path = id ? "/batch-receipts/" + encodeURIComponent(id) : "/latest-batch";
    receipt = await (await request(path, "GET", undefined, undefined, {}, AbortSignal.timeout(8_000))).json();
    if (id && receipt?.id !== id) throw Error("Receipt reference did not match.");
  } catch (error) {
    if (read !== batchReceiptFetch) return;
    batchReceiptStale = Boolean(batchReceipt);
    if (checkingUpload) {
      batchUploadMissing = error.status === 404;
      const context = batchReceipt && batchReceipt.id !== id ? " The receipt below is from an earlier batch." : "";
      showBatchRestore((batchUploadMissing
        ? "The client has not saved a receipt for this upload yet. Check again or resume with the original batch file."
        : "Could not check the receipt for this upload. Check the pool connection and local client storage, then try again.") + context);
      updateBatchControls();
      return;
    }
    if (batchUpload) return;
    showBatchRestore(batchReceipt
      ? "Showing the last checked receipt. Reconnect to the pool and check your local storage before retrying."
      : "Could not load a saved batch receipt. Check the pool connection and local client storage, then try again.");
    updateBatchControls();
    return;
  }
  if (read !== batchReceiptFetch) return;
  batchReceiptStale = false;
  if (checkingUpload && !receipt?.sending) rememberBatchUpload(null);
  if (receipt) showBatchReceipt(receipt);
  if (checkingUpload || !batchUpload) showBatchRestore("");
  updateBatchControls();
  if (receipt?.sending) {
    if (!el("batch-workspace").hidden) {
      batchReceiptPoll = setTimeout(() => {
        if (!el("batch-workspace").hidden && !batchSending) {
          void restoreLatestBatch(Math.min(delay * 2, 30000), id);
        }
      }, delay);
    }
  } else if (batchReceipt) {
    await refreshBatchProgress();
  }
  return receipt;
}

function loadBatchTools() {
  batchTools ??= import("/client-unlock.js").then(({ mountBatchTools, mountBatchSubmission }) => {
    renderSubmission = mountBatchSubmission(el("batch-submission"), {
      review: async (bytes, signal) => (await request("/review-batch", "POST", bytes, "application/json", {}, signal)).json(),
      submit: (bytes, digest, name) => submitReviewedBatch(bytes, digest, name).catch(error => {
        notify(error.message, true);
        throw error;
      }),
      formatAmount, formatDate, formatMillionths,
      assetName: asset => assetNames.get(asset) ?? asset,
      gpuOverflowTerms: (tariff, pricing) => attemptActivity.gpuOverflowTerms(tariff, pricing, (value, asset) => formatAmount(asset, value)),
      poolFitLabel: status => poolFitLabels[status],
      viewBalances: () => openView("account-usage"),
    }, batchSubmissionState());
    return mountBatchTools(el("batch-history-action"), el("batch-history-panel"), el("batch-input-registration"), {
      list: async (params, signal) => (await request("/batch-receipts?" + params, "GET", undefined, undefined, {}, signal)).json(),
      openReceipt: async id => {
        const receipt = await restoreLatestBatch(4000, id);
        if (receipt?.id !== id) return false;
        el("batch-receipt-title").focus();
        return true;
      },
      formatDate,
      registerInput: async file => (await request("/input", "POST", file, "application/octet-stream")).json(),
      downloadHashes: records => downloadJson(records, "compute-pool-input-hashes.json"),
    });
  }).catch(error => { batchTools = undefined; throw error; });
  return batchTools;
}

el("batch-progress-clear").onclick = () => {
  el("batch-progress-search").value = "";
  selectBatchProgress("");
  el("batch-progress-search").focus();
};
el("batch-progress-search").oninput = () => {
  batchProgressPage = 0;
  renderBatchProgress();
};
el("batch-progress-prev").onclick = () => { batchProgressPage--; renderBatchProgress(); };
el("batch-progress-next").onclick = () => { batchProgressPage++; renderBatchProgress(); };
el("batch-progress-refresh").onclick = () => refreshBatchProgress();
el("batch-job-close").onclick = () => closeBatchJob();
el("batch-progress-rows").addEventListener("focusout", event => {
  if (!event.currentTarget.contains(event.relatedTarget)) {
    setTimeout(() => {
      if (el("batch-workspace")?.hidden === false) renderBatchProgress();
    }, 0);
  }
});
document.addEventListener("visibilitychange", () => {
  if (document.hidden) stopBatchProgress();
  else if (!batchProgressAccessLost) void refreshBatchProgress();
});
async function loadBatchExample() {
  try {
    const response = await fetch("/examples/job-batch.json",{cache:"no-store"});
    if (!response.ok) throw Error("Example unavailable");
    const example = await response.json();
    el("batch-example").textContent = display(example);
    const download = el("batch-example-ten");
    download.onclick = () => downloadJson({version: example.version, requests: Array.from({length: 10}, (_,index) => ({
      ...example.requests[0], request_id: crypto.randomUUID(),
      label: "Sample text check " + (index + 1),
    }))}, "compute-pool-10-cpu-jobs.json");
    download.hidden = false;
  } catch { el("batch-example").textContent = "Use the Download a batch example link to retry."; }
}

function labelResponsiveTable(id) {
  const region = el(id);
  for (const [selector, role] of [["table", "table"], ["thead, tbody", "rowgroup"], ["tr", "row"], ["th", "columnheader"], ["td", "cell"]]) {
    for (const node of region.querySelectorAll(selector)) node.setAttribute("role", role);
  }
}

function batchSubmissionState() {
  return {
    sending: batchSending || Boolean(batchReceipt?.sending),
    upload: batchUpload ? {digest: batchUpload.digest, missing: batchUploadMissing} : null,
  };
}
function updateBatchControls() {
  const state = batchSubmissionState();
  renderSubmission?.(state);
  const sending = state.sending;
  const reconcile = el("batch-reconcile");
  const retryable = batchReceipt?.retryable ?? 0;
  if (!retryable && document.activeElement === reconcile) el("batch-receipt-title").focus();
  reconcile.hidden = !retryable;
  reconcile.disabled = sending || batchReceiptStale || Boolean(batchUpload);
  reconcile.textContent = `Retry ${retryable} unconfirmed`;
  el("batch-recovery").hidden = !retryable && !batchReceipt?.sending;
  el("batch-recovery-note").textContent = sending
    ? "Waiting for the pool to confirm submissions."
    : batchUpload && batchReceipt?.id !== batchUpload.id
      ? "This receipt is from an earlier batch. Finish checking the new upload before retrying these requests."
      : "Only unconfirmed requests are retried, using their original IDs and spending caps. The pool returns any job or schedule it already accepted.";
}

function showBatchReceipt(receipt) {
  const previous = batchReceipt;
  const same = previous?.id === receipt.id && Boolean(receipt.id);
  batchReceipt = receipt;
  if (!same) {
    if (!el("batch-job-inspector").hidden) closeBatchJob(false);
    batchPage = 0;
    el("batch-search").value = "";
    el("batch-status-filter").value = "";
    el("batch-progress-search").value = "";
    batchProgress.clear();
  }
  el("batch-receipt").hidden = false;
  el("batch-receipt-link").hidden = false;
  const sharing = receipt.pool_registered === true ? "Visible in pool Batch history" :
    receipt.pool_registered === false ? "Saved on this client" : null;
  const details = [receipt.name, receipt.created_at ? formatDate(receipt.created_at) : null, sharing].filter(Boolean);
  el("batch-receipt-name").textContent = details.join(" · ");
  el("batch-receipt-name").hidden = !details.length;
  el("batch-download").onclick = () => downloadJson(batchReceipt, "compute-pool-batch-receipt.json");
  const changes = receipt.records.filter(row => row.status === "needs_changes").length;
  const rejected = receipt.records.filter(row => row.status === "rejected").length;
  const conflicts = receipt.records.filter(row => row.status === "conflict").length;
  const withdrawn = receipt.records.filter(row => row.status === "withdrawn").length;
  const summary = [
    `${receipt.accepted} of ${receipt.total} accepted`,
    receipt.retryable ? `${receipt.retryable} unconfirmed` : null,
    rejected ? `${rejected} rejected` : null,
    conflicts ? `${conflicts} ID ${conflicts === 1 ? "conflict" : "conflicts"}` : null,
    withdrawn ? `${withdrawn} withdrawn` : null,
    changes ? `${changes} ${changes === 1 ? "needs" : "need"} changes` : null,
  ].filter(Boolean).join(" · ");
  if (el("batch-receipt-summary").textContent !== summary) el("batch-receipt-summary").textContent = summary;
  updateBatchControls();
  batchJobEntries = new Map();
  receipt.records.forEach((row, index) => {
    const id = row.result?.job;
    if (row.status === "accepted" && id && !batchJobEntries.has(id)) {
      batchJobEntries.set(id, {number: index + 1, request: row.request_id, label: row.label});
    }
  });
  const nextJobs = [...batchJobEntries.keys()];
  if (!same || nextJobs.length !== batchJobIds.length ||
      nextJobs.some((job, index) => batchJobIds[index] !== job)) {
    stopBatchProgress();
    if (el("batch-progress-rows").contains(document.activeElement)) {
      el("batch-progress-title").focus({preventScroll:true});
    }
    batchProgressCells.clear();
    batchProgress.clear();
    batchProgressCheckedAt = undefined;
    batchProgressFailures = 0;
    batchProgressAccessLost = false;
    batchJobIds = nextJobs;
    el("batch-progress").hidden = !batchJobIds.length;
    el("batch-track-jobs").hidden = !batchJobIds.length;
    el("batch-progress-context").textContent = `${batchJobIds.length} ${batchJobIds.length === 1 ? "job" : "jobs"} for ${receipt.name || "the selected batch"}.`;
    setBatchProgressFreshness("Waiting for first update…");
  }
  if (!same || receipt.records.some((row, index) => {
    const old = previous.records[index];
    return row.status !== old?.status || row.message !== old?.message;
  })) {
    renderBatchReceipt();
  }
}

function renderBatchReceipt() {
  if (!batchReceipt) return;
  const query = el("batch-search").value.trim().toLowerCase();
  const status = el("batch-status-filter").value;
  const records = batchReceipt.records.map((row,index) => ({...row,number:index + 1})).filter(row =>
    (!status || row.status === status)
    && [row.label, row.request_id, row.result?.job, row.result?.schedule].some(value => value?.toLowerCase().includes(query))
  );
  const start = batchPage * BATCH_PAGE_SIZE;
  const page = records.slice(start, start + BATCH_PAGE_SIZE);
  el("batch-prev").disabled = batchPage === 0;
  el("batch-next").disabled = start + page.length >= records.length;
  el("batch-page-summary").textContent = page.length
    ? `Showing ${start + 1}–${start + page.length} of ${records.length} records`
    : "No requests match these filters.";
  table("batch-result", ["Request", "Status", "Job or schedule", "Details"], page.map(row => {
    const heading = element("div",null,"batch-job-id");
    const number = "Request " + row.number;
    heading.append(element("bdi",row.label || number,"batch-request-name"));
    if (row.label) heading.append(element("small",number,"subtle"));
    heading.append(element("code",row.request_id));
    return [
      heading,
      ({accepted: "Accepted", not_confirmed: "Unconfirmed", needs_changes: "Needs changes", rejected: "Rejected by pool", conflict: "Request ID conflict", withdrawn: "Withdrawn"})[row.status] ?? row.status,
      row.result?.job
        ? recordButton("View job", row.result.job, async () => {
          showView("job-history");
          await showJob(row.result.job);
        })
        : row.result?.schedule
          ? recordButton("View schedule", row.result.schedule, async () => {
            showView("schedule-workspace");
            await openSchedule(row.result.schedule);
          })
          : "—",
      row.message ?? "—",
    ];
  }), "No matching requests.");
  if (page.length) labelResponsiveTable("batch-result");
}

for (const id of ["batch-search", "batch-status-filter"]) {
  el(id).oninput = () => { batchPage = 0; renderBatchReceipt(); };
}
el("batch-prev").onclick = () => { batchPage--; renderBatchReceipt(); };
el("batch-next").onclick = () => { batchPage++; renderBatchReceipt(); };
el("batch-track-jobs").onclick = () => {
  if (!batchPickup.panel.hidden) {
    batchPickup.focus();
    return;
  }
  el("batch-progress-title").focus();
  el("batch-progress").scrollIntoView({block:"start"});
};

el("batch-receipt-refresh").onclick = action(() => restoreLatestBatch(4000, batchReceipt?.id));
el("batch-restore-retry").onclick = action(() => restoreLatestBatch());
el("batch-restore-close").onclick = action(async () => {
  if (!batchUpload || batchSending || batchReceipt?.sending) return;
  if (!window.confirm("Close this receipt check? Any upload already received can still complete. Use Batch history to find its receipt.")) return;
  rememberBatchUpload(null);
  showBatchRestore("");
  el("batch-file")?.focus();
  await restoreLatestBatch(4000, null);
});
async function performBatchAction(path, {payload, contentType, headers, receiptId, uploadDigest}) {
  batchSending = true;
  ++batchReceiptFetch;
  clearTimeout(batchReceiptPoll);
  updateBatchControls();
  try {
    if (uploadDigest && !receiptId) {
      const reserved = await (await request("/batch-receipt-id")).json();
      if (!isSubmissionId(reserved.id)) throw Error("The client did not issue a valid batch receipt reference.");
      rememberBatchUpload({id:reserved.id, digest:uploadDigest});
      receiptId = reserved.id;
    }
    const requestHeaders = uploadDigest ? {...headers, "x-batch-receipt-id":receiptId} : headers;
    const receipt = await (await request(path, "POST", payload, contentType, requestHeaders)).json();
    if (receipt?.id !== receiptId) throw Error("The response did not match this batch receipt.");
    ++batchReceiptFetch;
    if (batchUpload?.id === receiptId && !receipt.sending) rememberBatchUpload(null);
    batchReceiptStale = false;
    showBatchReceipt(receipt);
    showBatchRestore("");
    if (!el("batch-workspace").hidden) {
      void refreshBatchProgress();
      if (el("batch-history")?.hidden === false) (await batchTools)?.refreshHistory();
    }
    return receipt;
  } catch (error) {
    if (receiptId) {
      const restored = await restoreLatestBatch(4000, receiptId);
      if (restored && (uploadDigest || !error.status)) return restored;
      if (batchUpload?.id === receiptId && !el("batch-workspace").hidden) {
        el("batch-restore-status").focus();
      }
      if (!error.status) throw new Error("Connection interrupted. Check this upload's receipt before retrying.");
    }
    throw error;
  } finally {
    batchSending = false;
    updateBatchControls();
  }
}
el("batch-reconcile").onclick = action(async () => {
  if (batchSending || batchReceiptStale || batchUpload || batchReceipt?.sending || !batchReceipt?.retryable) return;
  const {id, revision, retryable} = batchReceipt;
  if (!confirm(`Retry ${retryable} unconfirmed requests? A request the pool has yet to receive may start under its original spending cap.`)) return;
  const receipt = await performBatchAction("/reconcile-batch", {payload:{id, revision}, receiptId:id});
  notify(`${receipt.accepted} of ${receipt.total} accepted.`);
});

async function submitReviewedBatch(bytes, digest, name) {
  if (batchSending || batchReceipt?.sending || (batchUpload && (!batchUploadMissing || digest !== batchUpload.digest))) {
    throw Error("Check the current submission receipt before sending this batch.");
  }
  const headers = name ? {"x-batch-name": btoa(String.fromCharCode(...new TextEncoder().encode(name)))} : undefined;
  notify("Sending batch to the coordinator…");
  const receipt = await performBatchAction("/submit-batch", {
    payload:bytes, contentType:"application/json", headers,
    receiptId:batchUpload?.id, uploadDigest:digest,
  });
  notify(`${receipt.accepted} of ${receipt.total} accepted.`);
  if (!el("batch-workspace").hidden) {
    if (receipt.accepted === receipt.total && batchJobIds.length) el("batch-track-jobs").click();
    else el("batch-receipt-title").focus();
  }
}
el("signout").onclick=action(async()=>{
  await request("/logout","POST",{});
  poolMachineDirectory.unmount(el("my-machines-directory"));
  releaseResultBatch();
  stopJobInspection();
  ++selectedView;
  stopBatchProgress();
  document.querySelector("main").replaceChildren(document.createTextNode("Session ended. Start the desktop client to sign in again."));
  el("signout").disabled=true;
  clearTimeout(jobsPoll);
});
