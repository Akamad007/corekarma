"use strict";
function bindNavigation(id) {
  const nav = document.getElementById(id);
  const toggle = document.querySelector(`[aria-controls="${id}"]`);
  const close = () => toggle.setAttribute("aria-expanded", "false");
  toggle.onclick = () => toggle.setAttribute("aria-expanded", String(toggle.getAttribute("aria-expanded") === "false"));
  nav.addEventListener("keydown", event => {
    if (event.key !== "Escape" || toggle.getAttribute("aria-expanded") !== "true") return;
    close();
    toggle.focus();
  });
  return close;
}


function consoleAmountParts(amount, asset) {
  if (asset === "owner") return {text:"No charge"};
  if (amount == null) return {text:"Not recorded"};
  if (typeof amount === "number" && !Number.isSafeInteger(amount)) return {text:"Exact amount unavailable"};
  const value = BigInt(amount);
  const absolute = value < 0n ? -value : value;
  const decimal = (absolute % 1000000n).toString().padStart(6,"0").replace(/0+$/,"");
  const total = (value < 0n ? "−" : "") + (absolute / 1000000n).toLocaleString() + (decimal ? "."+decimal : "");
  const unit = asset === "contribution" ? "credits" : asset?.endsWith("-usd") ? "USD" : asset ?? "units";
  return {number:total, unit};
}
function formatConsoleAmount(amount, asset) {
  const value = consoleAmountParts(amount, asset);
  return value.text ?? `${value.number} ${value.unit}`;
}
function consoleUsageBilling(row) {
  const asset = row.tariff?.asset;
  const provider = row.role === "provider";
  const amount = value => formatConsoleAmount(value,asset);
  switch (row.hold_state) {
    case "held": {
      const label = provider ? "Customer funds reserved" : "Funds reserved";
      const reserved = amount(row.reserved_base_units);
      return {label,summary:label,preview:reserved,fields:[["Currently reserved",reserved]]};
    }
    case "settled": {
      const charge = amount(row.charge_base_units ?? row.charge);
      const summary = `${charge} ${provider ? "earned" : "charged"}`;
      const fields = [
        [provider ? "Recorded earnings" : "Final charge",charge],
        ["Originally reserved",amount(row.reserved_base_units)],
        ["Released to job owner",amount(row.released_base_units)],
      ];
      if (provider && asset === "purchased-usd") fields.push(["Earnings balance","Provider payable (USD)"]);
      return {label:"Settled",summary,preview:summary,fields};
    }
    case "released": {
      const label = "Hold released";
      const released = amount(row.released_base_units);
      return {label,summary:label,preview:released,fields:[
        ["Originally reserved",amount(row.reserved_base_units)],
        ["Released to job owner",released],
      ]};
    }
    default:
      return asset === "owner"
        ? {label:"Own machines",summary:"Own machines · No charge",preview:"No charge",fields:[]}
        : {label:"Settlement status unavailable",summary:"Settlement status unavailable",fields:[]};
  }
}
function consoleUsageCpuTime(value) {
  const parts = consoleAmountParts(value);
  return parts.text ?? `${parts.number} s`;
}
function serializeConsoleBody(value) {
  return JSON.stringify(value,(_key,entry) => typeof entry === "bigint" ? JSON.rawJSON(entry.toString()) : entry);
}

(() => {
const el = id => document.getElementById(id);
const root = el("member-workspace");
const names = new Map([
  ["line-stats", "Text statistics"], ["wav-flac", "WAV to FLAC"],
  ["vector-add", "GPU vector addition"], ["embeddings", "GPU text embeddings"],
]);
const pages = {overview:"Overview", jobs:"Jobs", batches:"Batch history", schedules:"Schedules", catalog:"Workload catalog",
  compute:"Compute & pools", machines:"My machines", billing:"Usage & billing", settings:"Settings"};
const assets = {owner:"My machines (no charge)", contribution:"Contribution credits", "purchased-usd":"Purchased compute (USD)"};
const node = (tag, text, cls) => {
  const result = document.createElement(tag);
  if (text != null) result.textContent = text;
  if (cls) result.className = cls;
  return result;
};
const button = (label, run, cls = "secondary") => {
  const result = node("button", label, cls);
  result.type = "button";
  result.onclick = async () => {
    result.disabled = true;
    try { await run(); } catch (error) { message(error.message); }
    finally { result.disabled = false; }
  };
  return result;
};
const message = text => { el("member-feedback").textContent = text; };
const time = value => value ? new Date(value).toLocaleString(undefined, {dateStyle:"medium", timeStyle:"short"}) : "—";
  const collectionTime = value => new Date(value).toLocaleString(undefined, {
    month:"short",day:"numeric",year:"numeric",hour:"numeric",minute:"2-digit",timeZoneName:"short",
  });
const kind = id => names.get(id) ?? id;
const state = id => ({
  accepted:"Result verified", awaiting_delivery:"Awaiting collection", termination_unconfirmed:"Stop unconfirmed",
  cancel_requested:"Cancellation requested", completed_uncollected:"Collection window closed", leased:"Assigned",
  started:"Running", queued:"Queued", expired:"Start deadline passed",
  recovering:"Waiting for provider", terminated:"Stopped", failed:"Failed", cancelled:"Canceled",
})[id] ?? String(id ?? "Unknown").replaceAll("_", " ");
const units = formatConsoleAmount;
const inputFingerprint = /^[a-f0-9]{64}$/;
function table(title, columns, rows, empty) {
  const panel = node("section", null, "panel member-section");
  panel.append(node("h3", title));
  if (!rows.length) { panel.append(node("p", empty, "subtle")); return panel; }
  const region = node("div", null, "table-wrap");
  region.tabIndex = 0;
  region.setAttribute("role","region");
  region.setAttribute("aria-label",title);
  const grid = node("table");
  const headings = grid.createTHead().insertRow();
  for (const label of columns) {
    const th = node("th",label);
    th.scope = "col";
    headings.append(th);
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
  region.append(grid);
  panel.append(region);
  return panel;
}
function fields(rows) {
  const list = node("dl",null,"member-kv");
  for (const [label,value] of rows) {
    const item = node("dd");
    if (value != null) item.append(value);
    list.append(node("dt",label),item);
  }
  return list;
}
function amountLabel(amount, asset, suffix = "") {
  const value = consoleAmountParts(amount, asset);
  const label = node("span",value.text,"quote-amount");
  if (!value.text) label.append(node("span",value.number,"exact-amount-number"), " " + value.unit + suffix);
  return label;
}

function quoteMetrics(rows) {
  const list = node("dl",null,"quote-metrics");
  for (const [label,value] of rows) {
    const item = node("div");
    item.append(node("dt",label));
    const metric = node("dd");
    metric.append(value);
    item.append(metric);
    list.append(item);
  }
  return list;
}

function request(path, {method = "GET", body, key, signal, submissionPhase, asBlob = false} = {}) {
  const headers = {"X-Compute-Console":"1"};
  if (body !== undefined) headers["Content-Type"] = "application/json";
  if (key) headers["Idempotency-Key"] = key;
  if (submissionPhase) headers["X-Pool-Submission-Recovery"] = submissionPhase;
    return consoleFetch(path, {method,headers,body:body === undefined ? undefined : serializeConsoleBody(body),cache:"no-store",redirect:"error",signal})
    .then(async result => {
      if (!result.ok) {
        let detail;
        try { detail = await result.json(); } catch { /* Response has no public detail. */ }
        throw Object.assign(Error(detail?.error ?? ({401:"Sign in again to continue.",403:"Your account cannot perform this action.",
          404:"This record is unavailable to this account.",429:"The service is busy. Try again shortly."})[result.status] ??
          "The pool could not complete this request. Check the values and retry."), {status:result.status, code:detail?.code});
      }
    return asBlob ? result.blob() : result.json();
    });
}
function buildShell() {
  const shell = node("div",null,"navigation-shell");
  const toggle = node("button","Workspace menu","navigation-toggle secondary");
  toggle.type = "button";
  toggle.setAttribute("aria-controls","member-navigation");
  toggle.setAttribute("aria-expanded","false");
  const nav = node("nav",null,"admin-nav member-nav");
  nav.id = "member-navigation";
  nav.setAttribute("aria-label","Compute workspace");
  for (const [label, ids] of [
    ["Work", ["overview", "jobs", "batches", "schedules", "catalog"]],
    ["Pool and account", ["compute", "machines", "billing", "settings"]]
  ]) {
    const group = node("div",null,"nav-group");
    group.setAttribute("role","group");
    group.setAttribute("aria-label",label);
    group.append(node("p",label,"nav-label"));
    for (const id of ids) {
      const link = button(pages[id], () => navigate(id));
      link.dataset.page = id;
      group.append(link);
    }
    nav.append(group);
  }
  shell.append(toggle,nav);
  const content = node("div",null,"member-content");
  const toolbar = node("div",null,"member-context");
  const heading = node("div");
  const health = node("p","Connecting…","subtle");
  health.id = "member-health";
  health.setAttribute("role","status");
  const title = node("h1","Overview","member-title");
  title.tabIndex = -1;
  title.id = "member-title";
  heading.append(title,health);
  const createJob = button("New job",() => navigate("new"),"primary");
  createJob.id = "member-create-job";
  toolbar.append(heading,createJob);
  const data = node("div",null,"member-data");
  data.id = "member-data";
  const queueReturn = node("div",null,"queue-return");
  queueReturn.id = "member-queue-return";
  queueReturn.hidden = true;
  const feedback = node("p",null,"feedback");
  feedback.id = "member-feedback";
  feedback.setAttribute("role","status");
  content.append(toolbar,queueReturn,feedback,data,el("member-settings"));
  root.append(shell,content);
  root.classList.add("member-layout");
}
buildShell();
const closeMemberNavigation = bindNavigation("member-navigation");
const data = el("member-data");
let active = false;
let setupState = {};
let page = "overview";
let view = 0;
let timer;
let detailMonitor;
let failures = 0;
let lastSuccess;
let draft;
let jobPages = [null];
let jobFilters = {search:"",state:"",sort:"desc"};
const isId = x => /^[0-9a-f-]{36}$/i.test(x ?? "");
const jobLink = (id, label = "View job") => button(label, () => navigate("jobs", id));
const focusTitle = () => el("member-title").focus();
function urlPage() {
  const query = new URLSearchParams(location.search);
  const target = query.get("view");
  const parameter = {jobs:"job", batches:"batch", schedules:"schedule"}[target];
  const id = parameter && query.get(parameter);
  return [Object.hasOwn(pages,target) || target === "new" ? target : "overview", isId(id) ? id : null];
}
function health(ok) {
  if (ok) {
    lastSuccess = new Date();
    failures = 0;
  } else failures++;
  const clock = lastSuccess ? lastSuccess.toLocaleTimeString(undefined,{hour:"numeric",minute:"2-digit"}) : "";
  el("member-health").dataset.connected = String(ok);
  updateText(el("member-health"),ok ? "Pool connected · " + clock
    : clock ? "Update failed · Last checked " + clock : "Pool data unavailable · Retry");
}
function refreshTimer() {
  clearTimeout(timer);
  if (!active || page !== "overview" || document.hidden) return;
  timer = setTimeout(() => overview(view, true), Math.min(120000,15000 * (2 ** Math.min(failures,3))));
}
function stopDetailMonitor() {
  detailMonitor?.close();
  detailMonitor = null;
}
function navigate(target, id = null, remember = true, focus = true, fromQueue = null) {
  if (!active) return;
  closeMemberPanel();
  poolMachineDirectory.unmount(data.querySelector(".machine-directory-content"));
  closeMemberNavigation();
  page = target;
  updateJobBuilderLink();
  const current = ++view;
  clearTimeout(timer);
  stopDetailMonitor();
  for (const link of root.querySelectorAll("[data-page]")) {
    if (link.dataset.page === page) link.setAttribute("aria-current","page");
    else link.removeAttribute("aria-current");
  }
  if (remember) {
    const url = new URL(location.href);
    url.search = new URLSearchParams({view:target});
    if (id) url.searchParams.set({jobs:"job",batches:"batch",schedules:"schedule"}[target],id);
    if (target === "jobs" && !id) writeJobFilters(url);
    const entry = fromQueue ? {queueJob:fromQueue} : null;
    if (url.href !== location.href) history.pushState(entry,"",url);
    else if (!entry && history.state?.queueJob) history.replaceState(null,"",url);
  }
  const queueReturn = el("member-queue-return");
  const queueJob = history.state?.queueJob;
  queueReturn.hidden = !((target === "billing" || target === "compute") && isId(queueJob));
  queueReturn.replaceChildren();
  if (!queueReturn.hidden) {
    const identity = node("p","Job ","subtle");
    identity.append(node("code",queueJob.slice(0,8)));
    queueReturn.append(button("Back to job",() => history.back()),identity);
  }
  el("member-settings").hidden = target !== "settings";
  setClientTokenPanel(target === "settings");
  el("member-title").textContent = target === "new" ? "Create a job" : id ? ({jobs:"Job details",batches:"Batch receipt",schedules:"Schedule details"}[target] ?? pages[target]) : pages[target];
  if (focus) focusTitle();
  message("");
  data.replaceChildren(node("p","Loading…","subtle"));
  const loads = {overview:() => overview(current), jobs:() => id ? details(current,id) : jobs(current),
    batches:() => id ? batchReceipt(current,id) : batchHistory(current), schedules:() => schedules(current,id), catalog:() => catalog(current), compute:() => compute(current),
    machines:() => machines(current), billing:() => billing(current), new:() => builder(current), settings:async () => data.replaceChildren()};
  Promise.resolve().then(loads[target]).then(() => {
    if (view === current && !["overview", "settings", "machines"].includes(target) && (target !== "jobs" || id)) health(true);
  }).catch(error => {
    if (view !== current) return;
    health(false);
    data.replaceChildren(node("p",error.message),button("Retry",() => navigate(target,id,false)));
  });
}
function usageLink(label, criteria) {
  const link = node("a",label,"button secondary");
  link.href = "?" + new URLSearchParams({view:"billing",...criteria});
  link.onclick = event => {
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    history.pushState(null,"",link.href);
    navigate("billing",null,false);
  };
  return link;
}

async function machines(current) {
  const panel = node("section", null, "panel member-section machine-directory");
  panel.append(node("h3", "Registered machines"), node("p",
    "Give registered machines recognizable names. Change sharing permissions on the machine itself.", "subtle"));
  const directory = node("div");
  directory.className = "machine-directory-content";
  panel.append(directory);
  data.replaceChildren(panel);
  await poolMachineDirectory.mount(directory, {
    usageLink: id => usageLink("View usage", {machine:id}),
    initialQuery: new URLSearchParams(location.search).get("q") ?? "",
    onSearch: query => {
      if (view !== current) return;
      const url = new URL(location.href);
      if (query) url.searchParams.set("q", query); else url.searchParams.delete("q");
      history.replaceState(history.state, "", url);
    },
    list: async (params, signal) => {
      try {
        const result = await request(`/v1/machines?${params}`, {signal});
        if (view === current && !signal) health(true);
        return result;
      } catch (error) {
        if (view === current && !signal) health(false);
        throw error;
      }
    },
    rename: (id, body) => request(`/v1/machines/${id}/label`, {method:"PUT", body}),
  });
}
const startDeadlineFormat = new Intl.DateTimeFormat(undefined,{dateStyle:"medium",timeStyle:"long"});

function startDeadlineText(when) {
  return Number.isFinite(Date.parse(when)) ? "Start by " + startDeadlineFormat.format(new Date(when)) : "";
}

function queueFinding(job) {
  return !job?.cancelled && job?.task_states?.queued ? job.pending_reason : null;
}
const ownedRuntimeUnavailableMessage = "A machine you own in this pool reported a runtime problem. Open Diagnostics in Machine Console to check what failed.";
function jobAttentionNote(job) {
  const states = job.task_states ?? {};
  const unavailable = Number.isSafeInteger(job.ready_to_collect) && states.awaiting_delivery - job.ready_to_collect;
  return [
    queueFinding(job),
    states.queued && !job.cancelled && startDeadlineText(job.first_start_deadline),
    states.failed && (states.failed + " failed"),
    states.expired && (states.expired + " past start deadline"),
    states.termination_unconfirmed && (states.termination_unconfirmed + " stops unconfirmed"),
    states.recovering && (states.recovering + " waiting for provider reconnect"),
    states.completed_uncollected && (states.completed_uncollected + " with pickup window closed"),
    unavailable > 0 && (unavailable + " with pickup unavailable"),
  ].filter(Boolean).join(" · ");
}

const queueActions = new Map([
  ["insufficient_available_funds", ["View balances", "billing"]],
  ["daily_spending_cap", ["View spending allowances", "billing"]],
  ["monthly_spending_cap", ["View spending allowances", "billing"]],
  ["owned_machine_required", ["Find compute", "compute"]],
  ["pool_access_required", ["Find compute", "compute"]],
  ["offer_pool_access_unavailable", ["Find compute", "compute"]],
  ["usd_authorization_unavailable", ["Find compute", "compute"]],
  ["provider_policy_denied", ["Find compute", "compute"]],
  ["workload_unavailable", ["Browse approved workloads", "catalog"]],
]);
const fundingLabels = new Map([
  ["insufficient_available_funds", "Available balance"],
  ["job_spending_cap", "Remaining job allowance"],
  ["daily_spending_cap", "Remaining daily allowance"],
  ["monthly_spending_cap", "Remaining monthly allowance"],
]);

function queuePanel(job, id) {
  if (!job?.task_states?.queued || job.cancelled) return null;
  const finding = queueFinding(job);
  const runtimeUnavailable = job.queue_capacity?.status === "owned_runtime_unavailable";
  const panel = node("section",null,"panel member-section queue-finding");
  panel.append(node("h3",finding ? "Last dispatch finding" : "Waiting for assignment"),
    node("p",finding ?? (runtimeUnavailable ? ownedRuntimeUnavailableMessage
      : "The pool has no specific dispatch finding for the queued tasks.")));
  if (runtimeUnavailable) {
    if (finding) panel.append(node("p",ownedRuntimeUnavailableMessage));
    panel.append(node("p","Runtime update " + time(job.queue_capacity.observed_at),"subtle"));
  }
  const deadline = startDeadlineText(job.first_start_deadline);
  if (deadline) {
    const stamp = node("time",deadline,"queue-deadline");
    stamp.dateTime = job.first_start_deadline;
    panel.append(stamp,node("p","Queued tasks close if they miss their start deadline.","subtle"));
  }
  const funding = job.pending_funding;
  const label = fundingLabels.get(job.pending_reason_code);
  if (finding && funding && label) {
    const amounts = fields([
      ["Required reservation",units(funding.required_base_units,funding.asset)],
      [label,units(funding.remaining_base_units,funding.asset)],
    ]);
    amounts.classList.add("queue-funding");
    panel.append(amounts);
  }
  if (finding && job.pending_reason_since) {
    panel.append(node("p","Observed " + time(job.pending_reason_since),"subtle"));
  }
  if (job.pending_reason_code === "job_spending_cap") {
    panel.append(node("p","To change the cap, cancel remaining work before submitting a revised job.","subtle"));
  }
  const action = finding && queueActions.get(job.pending_reason_code);
  if (action) panel.append(button(action[0],() => navigate(action[1],null,true,true,id)));
  return panel;
}

function jobIdentity(job) {
  const identity = node("div",null,"job-identity");
  const workload = kind(job.template);
  identity.append(node("bdi",job.label || workload,"job-display-name"));
  if (job.label) identity.append(node("small",workload,"subtle"));
  return identity;
}
function jobQueueLink(label, filter) {
  const link = node("a",label);
  link.href = "?view=jobs&" + new URLSearchParams({status:filter});
  link.addEventListener("click",event => {
    if (event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    jobFilters = {search:"",state:filter,sort:"desc"};
    jobPages = [null];
    navigate("jobs");
  });
  return link;
}
function workPanel(title, jobs, empty, supporting, filter) {
  const panel = node("section",null,"panel member-section");
  const heading = node("div",null,"overview-section-heading");
  heading.append(node("h3",title));
  if (jobs.length) {
    const link = jobQueueLink("View all",filter);
    link.setAttribute("aria-label","View all: " + title);
    heading.append(link);
  }
  panel.append(heading);
  if (!jobs.length) { panel.append(node("p",empty,"subtle")); return panel; }
  const list = node("ul",null,"work-list");
  for (const job of jobs) {
    const item = node("li");
    const context = node("div",null,"work-name");
    const result = job.task_states?.accepted ?? 0;
    context.append(jobIdentity(job),
      node("small",supporting(job, result),"subtle"));
    item.append(context,jobLink(job.job));
    list.append(item);
  }
  panel.append(list);
  return panel;
}
function balancesPanel(wallets) {
  const panel = table("Balances",["Asset","Available","Reserved"],wallets.map(w => [
    assets[w.asset] ?? w.asset,units(w.available_base_units ?? w.available,w.asset),
    units(w.reserved_base_units ?? w.reserved,w.asset),
  ]),"Your account has no funded balances.");
  panel.classList.add("wallet-balances");
  return panel;
}
function spendingAllowancesPanel(wallets) {
  const eligible = wallets.filter(w => ["contribution","purchased-usd"].includes(w.asset));
  const snapshot = eligible.find(w => w.spending_allowances)?.spending_allowances;
  function periodCell(period, asset) {
    if (!period) return "Unavailable";
    const cell = node("div",null,"allowance-amount");
    cell.append(node("strong",units(period.remaining_base_units,asset)),
      node("small","of " + units(period.cap_base_units,asset),"subtle"));
    return cell;
  }
  const panel = table("Spending allowances",["Payment method","Daily remaining","Monthly remaining"],
    eligible.map(w => [assets[w.asset] ?? w.asset,periodCell(w.spending_allowances?.daily,w.asset),
      periodCell(w.spending_allowances?.monthly,w.asset)]),"Allowances appear when you have a compute balance.");
  panel.classList.add("allowances-panel");
  if (snapshot) {
    panel.append(node("p","Includes held reservations and settled charges for each UTC period. Your available balance also applies at dispatch.","subtle"),
      node("p",`Next resets in your local time. Daily ${time(snapshot.daily.resets_at)} · Monthly ${time(snapshot.monthly.resets_at)}`,"subtle"),
      node("p","Checked " + time(snapshot.observed_at),"subtle"));
  }
  return panel;
}

const quoteFundingMessages = new Map([
  ["dispatch_funding_unavailable", "Choose an enabled payment method or ask the pool operator which methods are available."],
  ["job_spending_cap", "The job cap is below the required reservation."],
  ["insufficient_available_funds", "The available balance is below the required reservation."],
  ["daily_spending_cap", "The remaining daily allowance is below the required reservation."],
  ["monthly_spending_cap", "The remaining monthly allowance is below the required reservation."],
]);

function quoteFundingPanel(quote,asset) {
  if (asset === "owner" || !Array.isArray(quote.funding_blockers)) return null;
  const periods = quote.spending_allowances;
  const rows = [["Available balance",amountLabel(quote.available_wallet_base_units ?? quote.available_wallet,asset)]];
  if (periods?.daily && periods?.monthly) {
    rows.push(["Daily remaining",amountLabel(periods.daily.remaining_base_units,asset)],
      ["Monthly remaining",amountLabel(periods.monthly.remaining_base_units,asset)]);
  }
  const panel = node("section",null,"quote-funding-review");
  const blockers = quote.funding_blockers;
  panel.append(node("h4","Funding at this check"),quoteMetrics(rows));
  for (const code of blockers) {
    const warning = code === "daily_spending_cap" && periods?.daily?.over_limit
      ? "This account is already over its daily spending cap."
      : code === "monthly_spending_cap" && periods?.monthly?.over_limit
        ? "This account is already over its monthly spending cap."
        : quoteFundingMessages.get(code);
    if (warning) panel.append(node("p",warning,"quote-funding-warning"));
  }
  panel.append(node("p","The pool checks funding again when it assigns each attempt.","subtle"));
  if (blockers.some(code => code !== "job_spending_cap")) {
    panel.append(button(blockers.includes("insufficient_available_funds") ? "View balances" : "View spending allowances",
      () => navigate("billing")));
  }
  return panel;
}

function setupChecklist(checklistFor, sections) {
  const count = sections.recent?.count;
  const tasks = checklistFor(setupState, count, sections.verified?.count);
  const panel = node("details",null,"panel setup-checklist" + (count === 0 ? " entry-first" : ""));
  panel.open = data.querySelector(".setup-checklist")?.open ?? (count === 0);
  const summary = node("summary","Getting started · " + (count === 0 ? "Run your first job" : "Setup checklist"));
  panel.append(summary,node("p","Use Refresh data after changing your machine or client. Peer registration does not confirm a live connection.","subtle"));
  const items = node("ol");
  for (const task of tasks) {
    const item = node("li");
    const status = task.done === true ? "Done" : task.done === false ? "To do" : "Unknown";
    const description = node("div");
    description.append(node("strong",task.title),node("p",task.text));
    item.append(node("span",status,task.done ? "setup-done" : "setup-next"),
      description,button(task.action,() => navigate(task.page)));
    items.append(item);
  }
  panel.append(items);
  return panel;
}
async function overview(current, quiet = false) {
  const [queue, upcoming, availability, wallets, recentUsage, guide] = await Promise.allSettled([
    request("/v1/jobs/overview"),request("/v1/schedules/upcoming?limit=4"),request("/v1/capacity"),request("/v1/balances"),request("/v1/usage"),
    import("/server-signin.js"),
  ]);
  if (current !== view) return;
  const results = [queue,upcoming,availability,wallets,recentUsage];
  const healthy = results.every(record => record.status === "fulfilled");
  health(healthy);
  refreshTimer();
  if (quiet && (!healthy || data.contains(document.activeElement))) return;
  const failed = title => table(title,[],[],"Could not load this section. Use Refresh data to retry.");
  const sections = queue.value?.sections ?? {};
  const grid = node("div",null,"overview-grid");
  const work = node("div",null,"member-stack");
  const summary = node("div",null,"member-stack");
  work.append(
    sections.attention ? workPanel("Needs attention",sections.attention.jobs,"No jobs in your account need attention.",jobAttentionNote,"attention") : failed("Needs attention"),
    ...(sections.ready?.count ? [workPanel("Ready to collect",sections.ready.jobs,"",job =>
      job.ready_to_collect + " ready · Collect by " + collectionTime(job.first_pickup_deadline),"ready")] : []),
    sections.running ? workPanel("Assigned or running",sections.running.jobs,"No jobs in your account are assigned or running.",job => {
      const states = job.task_states ?? {};
      return ((states.leased ?? 0) + (states.started ?? 0) + (states.recovering ?? 0)) + " assigned · " + job.task_count + " total";
    },"running") : failed("Assigned or running"),
    ...(sections.queued?.count ? [workPanel("Queued jobs",sections.queued.jobs,"",job =>
      `${job.task_states.queued} queued · ${startDeadlineText(job.first_start_deadline) || time(job.created)}`,"queued")] : []),
    sections.verified ? workPanel("Recent results",sections.verified.jobs.slice(0,4),"Verified results appear here after collection.",
      (job,result) => result + " verified · " + time(job.created),"verified") : failed("Recent results"),
  );
  const pool = node("section",null,"panel member-section");
  const online = availability.value?.totals?.online_cpu_millis;
  const metrics = node("dl",null,"overview-metrics");
  for (const [label, value, detail, filter] of [
    ["Needs attention", sections.attention?.count, "Failures, recovery, or blocked work","attention"],
    ["Ready to collect", sections.ready?.count, "With outputs available","ready"],
    ["Assigned or running", sections.running?.count, "With an assigned task","running"],
    ["Reported CPU capacity", Number.isFinite(online) ? (online/1000).toLocaleString() + " cores" : null, "From all visible recent reports"],
  ]) {
    const card = node("div",null,"overview-metric");
    const name = node("dt");
    if (filter) {
      const link = jobQueueLink(label,filter);
      link.setAttribute("aria-label",label + ", " + (value ?? "count unavailable"));
      name.append(link);
    } else name.textContent = label;
    card.append(name,node("dd",String(value ?? "Unavailable")),node("small",detail));
    metrics.append(card);
  }
  pool.append(node("h3","Compute offers"),node("p",Number.isFinite(online)
    ? `${online/1000} CPU cores in recent visible reports · Updated ${time(availability.value.sampled_at)}`
    : "Could not check current offers.","subtle"));
  if (availability.value?.dispatch_profiles?.["runsc-nvidia-v1"]?.qualified === false) {
    pool.append(node("p","GPU dispatch unavailable.","subtle"));
  }
  pool.append(button("Find compatible compute",() => navigate("compute")));
  const settled = new Map();
  for (const row of recentUsage.value ?? []) {
    if (row.role === "provider" || !row.tariff?.asset || row.tariff.asset === "owner" || row.charge_base_units == null) continue;
    const asset = row.tariff.asset;
    settled.set(asset,(settled.get(asset) ?? 0n) + BigInt(row.charge_base_units));
  }
 summary.append(wallets.status === "fulfilled" ? balancesPanel(wallets.value) : failed("Balances"),
   upcoming.status === "fulfilled" ? upcomingPanel(upcoming.value) : failed("Upcoming schedules"),
   pool,
    recentUsage.status === "fulfilled" ? table("Settled charges · latest usage page",["Asset","Charged"],
      [...settled].map(([asset,amount]) => [assets[asset] ?? asset,units(amount,asset)]),"No charged usage in this page.") : failed("Settled charges"));
  grid.append(work,summary);
  const setup = guide.value?.checklistFor
    ? setupChecklist(guide.value.checklistFor,sections)
    : failed("Setup checklist");
  data.replaceChildren(setup,metrics,grid);
}

function upcomingPanel(report) {
  const panel = node("section",null,"panel member-section overview-upcoming");
  panel.append(node("h3","Upcoming schedules"));
  const list = node("ul",null,"work-list");
  for (const row of report.schedules) {
    const name = row.label || kind(row.template);
    const open = button("View schedule",() => navigate("schedules",row.id));
    open.setAttribute("aria-label", "View schedule for " + name);
    const summary = node("div",null,"overview-upcoming-info");
    summary.append(scheduleTiming.upcomingIdentity(row, kind(row.template)), scheduleTiming.nextTime(row));
    const item = node("li");
    item.append(summary,open);
    list.append(item);
  }
  panel.append(list.childElementCount ? list : node("p","No future eligibility times.","subtle"));
  const due = scheduleTiming.dueMessage(report.due_count);
  if (due) panel.append(node("p",due,"subtle"));
  panel.append(button("View schedule timeline",() => {
    scheduleLayout = "timeline";
    navigate("schedules");
  }));
  return panel;
}
function writeJobFilters(url) {
  const values = {q:jobFilters.search,status:jobFilters.state,sort:jobFilters.sort === "asc" ? "asc" : "",after:jobPages.at(-1)};
  for (const [key,value] of Object.entries(values)) {
    if (value) url.searchParams.set(key,value);
    else url.searchParams.delete(key);
  }
}
function replaceJobFilters() {
  const url = new URL(location.href);
  writeJobFilters(url);
  history.replaceState(null,"",url);
}
let unmountMemberPanel = null;
function closeMemberPanel() {
  unmountMemberPanel?.();
  unmountMemberPanel = null;
}

async function jobs(current) {
  const {mountJobHistory} = await import("/server-signin.js");
  if (view !== current) return;
  const container = node("div", null, "member-data account-job-history");
  data.replaceChildren(container);
  unmountMemberPanel = mountJobHistory(container, {
    query:new URLSearchParams(location.search), pages:jobPages,
    list:(params,signal) => request("/v1/jobs/history?" + params, {signal}),
    remember:(criteria,pages) => { jobFilters = criteria; jobPages = pages; replaceJobFilters(); },
    connected:health, open:id => navigate("jobs",id), state, workload:kind, timestamp:time, finding:jobAttentionNote,
  });
}

function attemptSummary(row) {
  const resources = row.resources;
  const cores = resources?.cpu_millis / 1000;
  const steps = attemptActivity.render({
    assigned:row.assigned_at,started:row.started_at,output_available:row.result_available_at,
    ...row.activity,
  });
  return [...(steps ? [steps] : []),fields([
    ["Status",state(row.state)],["Attempt ID",node("code",row.attempt)],
    ["Provider machine",row.node],["Input digest",row.input_sha256 ?? "Not recorded"],
    ["CPU reserved",Number.isFinite(cores) ? cores + (cores === 1 ? " core" : " cores") : "Unknown"],
    ["GPUs reserved",resources?.gpus ?? "Unknown"],
    ["Lease expires",attemptActivity.timestamp(row.lease_expires) ?? "Not recorded"],
    ["Reconnect until",attemptActivity.timestamp(row.reconnect_until) ?? "Not recorded"],
    ...(row.pickup_until ? [["Output pickup deadline",attemptActivity.timestamp(row.pickup_until) ?? "Not recorded"]] : []),
      ...attemptActivity.gpuFailureFields(row.gpu_memory_failure,units),
      ...attemptActivity.gpuUsageFields(row,consoleUsageCpuTime),
    ["Measured CPU time",row.cpu_us == null ? "Not recorded" : Number(row.cpu_us/1000000).toFixed(6) + " seconds"],
      attemptActivity.cpuQuota(row),
    ["Billing meter",row.tariff?.meter ?? "Not recorded"],["Settlement",row.settlement ?? "No hold recorded"],
    ["Charge",units(row.charge_base_units,row.tariff?.asset)],
  ])];
}

function transferRecord(transfer) {
  const details = node("details",null,"attempt-transfer-record");
  const summary = node("summary");
  const milestones = [
    ["Grant issued",transfer.issued_at],
    ["Source admission recorded",transfer.source_admitted_at],
    ["Sender report recorded",transfer.source_reported_at],
    ["Receiver receipt recorded",transfer.receipt_at],
    ["Validation rejected",transfer.validation_rejected_at],
  ].filter(([,at]) => at);
  const stage = transfer.verified_output ? "Output verified" : milestones.at(-1)?.[0] ?? "Stage unavailable";
  summary.append(node("strong",transfer.kind === "input" ? "Input" : "Encrypted output"),
    node("span",stage,"subtle"));
  const identifier = node("p",null,"attempt-transfer-id");
  identifier.append(node("span","Transfer ID","subtle"),node("code",transfer.id));
  const recorded = [
    ["Received segment",transfer.segment_bytes],
    ["Resume offset",transfer.resume_offset_bytes],
  ].filter(([,value]) => Number.isSafeInteger(value))
    .map(([label,value]) => [label,value.toLocaleString() + " B"]);
  recorded.push(...milestones.map(([label,at]) => [label,attemptActivity.timestamp(at)]));
  details.append(summary,identifier,fields(recorded));
  return details;
}

function attemptTransferPanel(current) {
  const panel = node("div",null,"attempt-transfer-panel");
  panel.hidden = true;
  const status = node("p",null,"console-attempt-status subtle");
  const results = node("section",null,"attempt-transfer-results");
  let attempt;
  const open = pageButton("View peer transfers",[null]);
  panel.append(open,status,results);
  function pageButton(label,pages) {
    const control = node("button",label,"secondary");
    control.type = "button";
    control.addEventListener("click",() => {
      if (attempt) reader.read({attempt,pages,label:"peer transfers, page " + pages.length},control);
    });
    return control;
  }
  const reader = attemptActivity.evidenceReader({
    status,results,isCurrent:() => current === view,
    signInHint:"Sign in again to view peer transfers.",
    async load(selection,signal) {
      const after = selection.pages.at(-1);
      const suffix = after ? "?" + new URLSearchParams({after}) : "";
      const data = await request(`/console/attempts/${selection.attempt}/transfers${suffix}`,{signal});
      if (data.attempt !== selection.attempt || !Array.isArray(data.transfers)) {
        throw Error("Peer transfer response did not match selection");
      }
      return data;
    },
    paint(data,{pages}) {
      updateText(open,"Refresh transfers");
      const heading = node("h4","Peer transfers · page " + pages.length);
      const report = node("p","The report contains recorded transfer details. Use the installed client to download signed evidence.","subtle");
      const list = node("ul",null,"attempt-transfer-list");
      for (const transfer of data.transfers) {
        const item = node("li");
        item.append(transferRecord(transfer));
        list.append(item);
      }
      const actions = node("div",null,"actions");
      if (pages.length > 1) actions.append(pageButton("Previous transfers",pages.slice(0,-1)));
      if (data.next_after) actions.append(pageButton("Next transfers",pages.concat(data.next_after)));
      if (data.transfers.length) actions.append(button("Download this page (JSON)",() => {
        const url = URL.createObjectURL(new Blob([JSON.stringify(data,null,2)],{type:"application/json"}));
        const link = node("a");
        link.href = url;
        link.download = `attempt-${data.attempt}-transfers-${pages.length}.json`;
        link.click();
        setTimeout(() => URL.revokeObjectURL(url),30000);
      }));
      const entries = data.transfers.length ? list : node("p","No peer transfers recorded on this page.","subtle");
      return {heading,content:[heading,entries,report,actions]};
    },
  });
  return {
    forAttempt(id) {
      attempt = id;
      panel.hidden = false;
      return panel;
    },
    clear() {
      reader.clear();
      attempt = null;
      panel.hidden = true;
      updateText(open,"View peer transfers");
    },
  };
}

function attemptPanel(current) {
  const panel = node("section",null,"console-attempt-panel");
  panel.hidden = true;
  const heading = node("h3");
  const status = node("p",null,"console-attempt-status subtle");
  const results = node("div",null,"console-attempt-results");
  const transfers = attemptTransferPanel(current);
  const reader = attemptActivity.evidenceReader({
    status,results,isCurrent:() => current === view,
    signInHint:"Sign in again to view attempt details.",
    async load(selection,signal) {
      const row = await request(`/console/attempts/${selection.attempt}`,{signal});
      if (row.attempt !== selection.attempt) throw Error("Attempt response did not match selection");
      return row;
    },
    paint:row => ({heading,content:[...attemptSummary(row),transfers.forAttempt(row.attempt)]}),
  });
  let source;
  function close(restoreFocus = false) {
    const previous = source;
    source = null;
    previous?.setAttribute("aria-pressed","false");
    transfers.clear();
    reader.clear();
    panel.hidden = true;
    if (restoreFocus && previous?.isConnected) previous.focus();
  }
  const header = node("div",null,"console-attempt-header");
  const closeButton = button("Close",() => close(true));
  closeButton.setAttribute("aria-label","Close attempt details");
  header.append(heading,closeButton);
  panel.append(header,status,results);
  return {
    panel,close,
    open(selection,trigger) {
      if (source && source !== trigger) source.setAttribute("aria-pressed","false");
      source = trigger;
      source.setAttribute("aria-pressed","true");
      transfers.clear();
      updateText(heading,selection.heading);
      panel.hidden = false;
      return reader.read(selection,trigger);
    },
  };
}

async function reviewJobCopy(id, current, panel, trigger, missed = false) {
  const suffix = missed ? "?selection=missed" : "";
  const account = submissionAccount;
  panel.classList.add("job-copy-review");
  function notice(text, job) {
    if (account !== submissionAccount) return;
    message(text);
    el("member-feedback").append(" ",button("View job", () => navigate("jobs",job)));
  }
  const review = jobCopyHistory.submissionReview({
    panel, trigger,
    key:"pool-job-copy-" + id + (missed ? "-missed" : ""),
    isCurrent:() => current === view && panel.isConnected && account === submissionAccount,
    read:requestId => request("/v1/submissions/" + requestId),
    send:requestId => request(`/v1/jobs/${id}/copy${suffix}`, {method:"POST", key:requestId}),
    reviewQuote,
    accepted:(job, open) => {
      if (!open) return notice("New job submitted.", job);
      navigate("jobs",job);
      message("New job submitted.");
    },
    notify:() => notice("The job copy is unconfirmed. Open the original job to check its status.", id),
  });
  await review.open();

  async function reviewQuote() {
    const quote = await request(`/v1/jobs/${id}/copy-quote${suffix}`, {method:"POST"});
    if (!review.active()) return;
    if (missed && (quote.selection !== "missed" || !quote.source_tasks_preview?.length)) {
      throw Error("The coordinator did not confirm a failed or missed task selection. No job was submitted.");
    }
    const asset = quote.asset;
    const title = missed ? "Review failed or missed tasks" : "Review job copy";
    const newJob = asset === "owner" ? "This creates a new job on your own machines." : "This creates a new job with a separate spending cap.";
    panel.setAttribute("aria-label",title);
    const create = button(review.label(), review.submit, "primary");
    panel.replaceChildren(
      node("h3",title),
      node("p",missed ? newJob + " It runs only tasks that failed, missed their start deadline, or ended without a collected output." : "The copy runs when eligible and uses the original input digests. The original job and any schedule keep their existing state."),
      fields([
        ["Workload",kind(quote.template) + " · version " + quote.template_version],
        ["Pool",quote.pool],
        ["Tasks",quote.tasks + " · up to " + quote.concurrency + " in parallel"],
        ...(missed ? [["Original task numbers", quote.source_tasks_preview.join(", ")
          + (quote.tasks > quote.source_tasks_preview.length ? ` and ${quote.tasks - quote.source_tasks_preview.length} more` : "")]] : []),
        ["Per task",`${quote.resources.cpu_millis / 1000} CPU cores · ${quote.resources.ram_mib} MiB RAM · ${quote.resources.scratch_mib} MiB scratch`],
        ["Runtime",`${quote.isolation} · up to ${quote.timeout_s} seconds per task · ${quote.retries} retries`],
        ["Billing meter",quote.meter],
        ["Maximum per attempt",units(quote.maximum_per_attempt,asset)],
        ["Spending cap",units(quote.budget,asset)],
      ])
    );
    const actions = node("div",null,"actions");
      const overflowTerms = attemptActivity.gpuOverflowTerms(quote.tariff,quote.retry_board_pricing,units);
      if (overflowTerms) panel.append(node("p",overflowTerms));
    const funding = quoteFundingPanel(quote,asset);
    if (funding) panel.append(funding);
    if (quote.dispatch_profile_qualified && quote.affordable_first_attempt) actions.append(create);
    else if (!quote.dispatch_profile_qualified) panel.append(node("p","This runtime profile is unavailable on the coordinator."));
    else if (!funding) panel.append(node("p","The current balance or spending cap cannot cover the first attempt."));
    actions.append(button("Close review", review.close));
    panel.removeAttribute("aria-busy");
    panel.append(actions);
    panel.hidden = false;
    panel.focus();
  }
}

const finalTaskStates = new Set(["accepted","completed_uncollected","cancelled","terminated","expired","failed"]);

function updateText(element, value) {
  if (element.textContent !== value) element.textContent = value;
}

function jobTaskRow(task, showAttempt) {
  const stage = node("span");
  const started = node("time");
  const proof = node("details",null,"task-attempt-details");
  const ready = node("small",null,"task-pickup subtle");
  const taskDetails = node("div");
  const attempts = new Set();
  const attemptActions = node("div",null,"actions");
  proof.append(node("summary","Attempts and output"),taskDetails,attemptActions);
  const status = node("div");
  const startBy = node("time",null,"task-pickup subtle");
  const issue = node("small",null,"task-pickup subtle");
  status.append(stage,ready,startBy,issue);
  const taskNumber = node("div",String(task.shard + 1));
  if (Number.isInteger(task.source_shard)) {
    taskNumber.append(node("small","Original task " + (task.source_shard + 1),"task-pickup subtle"));
  }
  let previousFields;
  return {
    cells: [taskNumber,status,started,proof],
    update(t, showIssueSummary) {
      updateText(stage,state(t.stage ?? (t.state === "leased" && t.attempt_state ? t.attempt_state : t.state)));
      ready.hidden = t.state !== "awaiting_delivery";
      if (!ready.hidden) {
          updateText(ready,t.can_download === true
            ? "Ready in installed client" + (t.download_until ? " · Collect by " + collectionTime(t.download_until) : "")
            : t.can_download === false
              ? "Pickup currently unavailable" + (t.download_until ? " · Window deadline " + collectionTime(t.download_until) : "")
              : "Pickup status unknown");
      }
      const deadline = t.state === "queued" && startDeadlineText(t.start_deadline);
      startBy.hidden = !deadline;
      if (deadline) {
        startBy.dateTime = t.start_deadline;
        updateText(startBy,deadline);
      }
      const explanation = showIssueSummary || t.issue?.code === "gpu_memory_exhausted"
        ? attemptActivity.taskIssue(t,{compact:true}) : "";
      issue.hidden = !explanation;
      updateText(issue,explanation);
      updateText(started,time(t.started_at));
      if (t.started_at) started.dateTime = t.started_at;
      const history = t.attempt_history ?? (t.attempt ? [t.attempt] : []);
      const rows = [
        t.stage === "recovering" && ["Last provider contact",time(t.provider_last_seen)],
        t.reconnect_until && ["leased","started"].includes(t.attempt_state) &&
          ["Provider can reconnect until",time(t.reconnect_until)],
        ["Task ID",t.task],["Attempts",history.join(" · ") || "None"],
        ["Output digest",t.output_sha256 ?? "Unavailable"],["Collection deadline",time(t.download_until)],
        ["Recorded CPU time",t.receipt?.cpu_us != null ? (t.receipt.cpu_us/1000000).toFixed(6)+" s" : "Not recorded"],
      ].filter(Boolean);
      if (t.relocations) rows.push(["Recovery requeues",t.relocations]);
      if (t.previous_attempt_state) rows.push(["Previous attempt",state(t.previous_attempt_state)]);
      if (t.issue?.recorded_at) rows.push(["Issue recorded",time(t.issue.recorded_at)]);
      const fieldValues = JSON.stringify(rows);
      if (fieldValues !== previousFields) {
        taskDetails.replaceChildren(fields(rows));
        previousFields = fieldValues;
      }
      history.forEach((attempt,index) => {
        if (attempts.has(attempt)) return;
        attempts.add(attempt);
        const number = index + 1;
        const shard = t.shard + 1;
        const trigger = node("button","View attempt " + number,"secondary");
        trigger.type = "button";
        trigger.setAttribute("aria-pressed","false");
        trigger.addEventListener("click",() => showAttempt({
          attempt,heading:`Task ${shard} · Attempt ${number}`,label:`task ${shard}, attempt ${number}`,
        },trigger));
        attemptActions.append(trigger);
      });
    },
  };
}

function jobCollection(id) {
  const panel = node("section",null,"job-collection");
  panel.hidden = true;
  panel.append(node("h4","Result collection"));
  const state = node("p",null,"job-collection-state");
  const deadline = node("p",null,"job-collection-deadline");
  const instructions = node("p",null,"subtle");
  const fallback = node("label","Job ID","job-collection-reference");
  fallback.hidden = true;
  const reference = node("input");
  reference.value = id;
  reference.readOnly = true;
  fallback.append(reference);
  const feedback = node("span",null,"subtle");
  feedback.setAttribute("role","status");
  let referenceUrl;
  function releaseReference() {
    if (referenceUrl) URL.revokeObjectURL(referenceUrl);
    referenceUrl = undefined;
  }
  const download = button("Download job reference",() => {
    referenceUrl ??= URL.createObjectURL(new Blob([`Compute Pool job reference v1\n${id}\n`],
      {type:"text/plain;charset=utf-8"}));
    const link = node("a");
    link.href = referenceUrl;
    link.download = `compute-job-${id.slice(0,8)}.compute-pool-job`;
    link.click();
    fallback.hidden = true;
    feedback.textContent = "Open the reference file in the installed client.";
  },"primary");
  const copy = button("Copy job ID",async () => {
    try {
      await navigator.clipboard.writeText(id);
      feedback.textContent = "Job ID copied.";
    } catch {
      fallback.hidden = false;
      reference.focus();
      reference.select();
      feedback.textContent = "Copy the selected ID.";
    }
  });
  const actions = node("div",null,"actions");
  actions.append(download,copy,feedback);
  panel.append(state,deadline,instructions,actions,fallback);
  return {
    panel,
    close:releaseReference,
    update(detail, restoreFocus) {
      const states = detail?.task_states ?? {};
      const pending = states.awaiting_delivery ?? 0;
      const ready = detail?.ready_to_collect;
      const verified = states.accepted ?? 0;
      const missed = states.completed_uncollected ?? 0;
      const counts = Number.isSafeInteger(ready)
        ? [[ready,"ready to collect"],[pending - ready,"with pickup unavailable"]]
        : [[pending,"awaiting collection"]];
      updateText(state,[...counts,[verified,"verified"],[missed,"with pickup window closed"]]
        .filter(([count]) => count > 0).map(([count,label]) => count + " " + label).join(" · "));
      const due = ready > 0 && detail.first_pickup_deadline;
      deadline.hidden = !due;
      if (due) updateText(deadline,"Earliest deadline " + collectionTime(due));
      const handoff = pending || verified;
      if (!handoff && panel.contains(document.activeElement)) restoreFocus();
      const guidance = !pending ? "Check downloads on the machine that collected the results. "
        : Number.isSafeInteger(ready) && pending > ready ? "For unavailable results, check each task’s deadline and refresh status. " : "";
      updateText(instructions,guidance
        + "Download the reference file, then choose Open job reference in the installed client. Sign in to the same pool and account.");
      instructions.hidden = actions.hidden = !handoff;
      if (!handoff) {
        fallback.hidden = true;
        releaseReference();
      }
      panel.hidden = !(pending || verified || missed);
    },
  };
}

function details(current,id) {
  if (current !== view) return;
  const queue = node("div");
  const overview = node("section",null,"panel member-section job-monitor");
  const status = node("p",null,"job-monitor-status");
  status.setAttribute("role","status");
  const freshness = node("p",null,"subtle job-monitor-freshness");
  const stopNotice = node("p",null,"job-stop-status");
  stopNotice.setAttribute("role","status");
  const controls = node("div",null,"job-monitor-controls");
  const collection = jobCollection(id);
  const title = node("bdi","Job progress","job-display-name");
  const heading = node("h3");
  heading.append(title);
  const workload = node("p",null,"subtle job-name-workload");
  const editor = node("details",null,"job-name-editor");
  editor.hidden = true;
  const edit = node("summary","Edit job name");
  const form = node("form");
  const field = node("label","Job name");
  const input = node("input");
  input.maxLength = 128;
  input.placeholder = "Use batch or workload name";
  input.setAttribute("aria-describedby","member-job-name-help");
  field.append(input);
  const help = node("p","Use up to 64 characters. Leave blank for the batch or workload name.","subtle");
  help.id = "member-job-name-help";
  const feedback = node("p",null,"subtle");
  feedback.setAttribute("role","status");
  const save = node("button","Save job name","secondary");
  save.type = "submit";
  form.append(field,help,save,feedback);
  editor.append(edit,form);
  editor.ontoggle = () => {
    if (editor.open) {
      input.value = latest?.detail?.custom_label ?? "";
      feedback.textContent = "";
    }
  };
  function paintName(detail) {
    const type = kind(detail?.definition?.template);
    updateText(title,detail?.label || type || "Job progress");
    updateText(workload,detail?.label ? type ?? "" : "");
  }
  form.onsubmit = async event => {
    event.preventDefault();
    const label = input.value.trim();
    if ([...label].length > 64) {
      feedback.textContent = "Enter a name of up to 64 characters.";
      input.focus();
      return;
    }
    save.disabled = true;
    try {
      const result = await request("/v1/jobs/" + id + "/label",{method:"PUT",body:{label:label || null}});
      if (current !== view || !latest) return;
      Object.assign(latest.detail,result);
      paintName(latest.detail);
      editor.open = false;
      edit.focus();
      message("Job name saved.");
      await refresh();
    } catch (error) {
      if (current === view) feedback.textContent = error.message;
    } finally { save.disabled = false; }
  };
  const actions = node("div",null,"actions");
  const copyPanel = node("section",null,"panel");
  copyPanel.hidden = true;
  copyPanel.tabIndex = -1;
  const copy = button("Duplicate job",() => reviewJobCopy(id,current,copyPanel,copy));
  const rerun = button("Run failed or missed tasks",() => {
    if (latest?.detail?.can_run_missed) return reviewJobCopy(id,current,copyPanel,rerun,true);
  });
  rerun.hidden = true;
  rerun.addEventListener("blur",() => { rerun.hidden = !latest?.detail?.can_run_missed; });
  const refreshButton = button("Refresh tasks",() => refresh());
  const cancel = node("button","Request cancellation","secondary job-cancel");
  cancel.type = "button";
  const cancellationNotice = node("p",null,"subtle job-cancellation-notice");
  cancellationNotice.setAttribute("role","status");
  cancellationNotice.hidden = true;
  const cancellationControl = attemptActivity.cancellationControl({
    button:cancel, notice:cancellationNotice, refreshButton,
    isCurrent:() => current === view && overview.isConnected,
    write:signal => request(`/v1/jobs/${id}/cancel`,{method:"POST",body:{},signal}),
    refresh:() => refresh(),
  });
  actions.append(button("Back to jobs",() => navigate("jobs")),refreshButton,usageLink("View job usage",{job:id}),copy,rerun,cancel);
  overview.append(heading,workload,status,freshness,stopNotice,queue,collection.panel,controls,editor);
  const copySource = node("div",null,"actions job-copy-source");
  copySource.hidden = true;
  const copySourceLabel = node("span",null,"subtle");
  const openCopySource = button("View source job",() => {
    const source = latest?.detail?.copy_source?.job;
    if (isId(source)) navigate("jobs",source);
  });
  copySource.append(copySourceLabel,openCopySource);
  const copyHistory = jobCopyHistory.create(job => navigate("jobs",job));
  const scheduleOrigin = scheduleTiming.jobOrigin(schedule => navigate("schedules",schedule));
  controls.append(node("p",id,"record-id"),scheduleOrigin.panel,copySource,copyHistory.panel,actions,cancellationNotice,copyPanel);
  const tasks = node("div");
  const taskAttempt = attemptPanel(current);
  const taskFilters = node("div",null,"actions task-filters");
  taskFilters.setAttribute("role","group");
  taskFilters.setAttribute("aria-label","Filter tasks");
  const savedTaskQuery = new URLSearchParams(location.search);
  const savedTask = attemptActivity.taskNumber(savedTaskQuery.get("task"));
  async function selectTaskFilter(filter,moveFocus = false) {
    if (!await refresh([null],{filter,moveFocus}) || current !== view) return false;
    const url = new URL(location.href);
    url.searchParams.delete("task");
    url.searchParams.delete("tasks");
    if (Number.isInteger(filter)) url.searchParams.set("task",filter);
    else if (filter !== "all") url.searchParams.set("tasks",filter);
    history.replaceState(history.state,"",url);
    return true;
  }
  const taskLookup = attemptActivity.taskLookup(number => selectTaskFilter(number,true),savedTask);
  const taskFilterButtons = [["all","All tasks"],["ready","Ready to collect"],["attention","Needs attention"]].map(([filter,label]) => {
    const control = node("button",label,"secondary");
    control.type = "button";
    control.addEventListener("click", () => selectTaskFilter(filter));
    taskFilters.append(control);
    return {control,filter};
  });
  const paging = node("div",null,"pages");
  const previous = button("Previous tasks",() => refresh(pages.slice(0,-1),{moveFocus:true}));
  const next = button("Next tasks",() => refresh([...pages,nextAfter],{moveFocus:true}));
  paging.append(previous,next);

  let latest, checkedAt, inFlight, pollTimer, queueKey, taskKey, nextAfter;
  let rowViews = [];
  let diagnosis;
  let pages = [null];
  const savedFilter = savedTaskQuery.get("tasks");
  let taskFilter = savedTask ?? (["ready","attention"].includes(savedFilter) ? savedFilter : "all");
  let failures = 0;
  let watching = false;
  let accessLost = false;
  function updateQueue() {
    // Keep the action under keyboard focus until focus leaves the notice.
    if (queue.contains(document.activeElement)) return;
    const job = latest?.detail;
    const key = JSON.stringify([Boolean(job?.task_states?.queued),job?.cancelled,
      job?.pending_reason,job?.pending_reason_code,job?.pending_reason_since,job?.pending_funding,job?.first_start_deadline,job?.queue_capacity]);
    if (key === queueKey) return;
    const finding = queuePanel(job,id);
    queue.replaceChildren(...(finding ? [finding] : []));
    queueKey = key;
  }
  queue.addEventListener("focusout",() => queueMicrotask(updateQueue));

  function paint(result, moveFocus) {
    paintName(result.detail);
    copyHistory.update(result.detail);
    scheduleOrigin.update(result.detail?.scheduled_run);
    const source = result.detail?.copy_source;
    copySource.hidden = !isId(source?.job);
    if (!copySource.hidden) {
      const caption = source.selection === "missed" ? "Rerun of " : "Duplicate of ";
      updateText(copySourceLabel,caption + (source.label || "an earlier job"));
    }
    rerun.hidden = !result.detail?.can_run_missed && document.activeElement !== rerun;
    rerun.setAttribute("aria-disabled",String(!result.detail?.can_run_missed));
    editor.hidden = false;
    const counts = Object.entries(result.detail?.task_states ?? {}).filter(([,count]) => count > 0);
    const cancellation = result.detail?.cancellation;
    watching = Boolean(cancellation?.awaiting_provider || cancellation?.unconfirmed || jobCopyHistory.hasActive(result.detail))
      || !counts.length || counts.some(([phase]) => !finalTaskStates.has(phase));
    const recovering = result.detail?.recovering_tasks ?? 0;
    const labels = counts.flatMap(([phase,count]) => {
      if (phase !== "leased") return [count + " " + (phase === "accepted" ? "verified" : state(phase).toLowerCase())];
      return [count > recovering && `${count - recovering} assigned or running`,
        recovering > 0 && `${recovering} waiting for provider`].filter(Boolean);
    });
    updateText(status,labels.join(" · ") || "Task counts unavailable");
    freshness.dataset.freshness = "current";
    updateText(freshness,(watching ? "Updating automatically" : "Automatic updates finished") + " · Last checked " + checkedAt);

    cancellationControl.update(result.detail,cancellation?.can_request ??
      (!result.detail?.cancelled && result.tasks.some(t => ["queued","leased","awaiting_delivery"].includes(t.state))));
    const stop = [];
    if (result.detail?.cancelled) stop.push("Cancellation recorded.");
    if (cancellation?.awaiting_provider) stop.push(`${cancellation.awaiting_provider} awaiting provider stop confirmation.`);
    if (cancellation?.unconfirmed) stop.push(`Stop unconfirmed for ${cancellation.unconfirmed} ${cancellation.unconfirmed === 1 ? "attempt" : "attempts"}.`);
    stopNotice.hidden = !stop.length;
    stopNotice.dataset.pending = Boolean(cancellation?.awaiting_provider || cancellation?.unconfirmed);
    updateText(stopNotice,stop.join(" "));
    updateQueue();
    collection.update(result.detail,() => refreshButton.focus());
    const lookupActive = Number.isInteger(taskFilter);
    taskLookup.hidden = !lookupActive && result.detail?.task_count === 1;

    for (const {control,filter} of taskFilterButtons) control.setAttribute("aria-pressed",String(taskFilter === filter));
    const key = taskFilter + ":" + result.tasks.map(t => t.task).join(",");
    if (key !== taskKey) {
      taskAttempt.close();
      rowViews = result.tasks.map(t => jobTaskRow(t,taskAttempt.open));
      const titles = {all:"Tasks",ready:"Tasks ready to collect",attention:"Tasks needing attention"};
      const empty = {
        all:"No tasks were returned.",
        ready:"No results ready to collect on this page.",
        attention:"No tasks need attention on this page.",
      };
      const title = lookupActive ? "Task " + taskFilter : titles[taskFilter];
      const noMatch = lookupActive ? "This job has no task with that number." : empty[taskFilter];
      const taskTable = table(title,["Task","Stage","Started",""],
        rowViews.map(row => row.cells),noMatch);
      taskTable.classList.add("job-task-table");
      diagnosis = node("p",null,"task-diagnosis");
      taskTable.querySelector("h3").after(diagnosis);
      tasks.replaceChildren(taskTable,taskAttempt.panel);
      taskKey = key;
    }
    const single = result.tasks.length === 1;
    const explanation = single ? attemptActivity.taskIssue(result.tasks[0],
      {canRunMissed:result.detail?.can_run_missed === true}) : "";
    diagnosis.hidden = !explanation;
    updateText(diagnosis,explanation);
    rowViews.forEach((row,index) => row.update(result.tasks[index],!single));
    nextAfter = result.next_after;
    previous.hidden = pages.length < 2;
    next.hidden = !nextAfter;
    if (moveFocus) {
      const heading = tasks.querySelector("h3");
      heading.tabIndex = -1;
      heading.focus();
    }
  }

  function arm() {
    clearTimeout(pollTimer);
    if (current !== view || document.hidden || !watching || inFlight) return;
    const delay = Math.min(120000,15000 * (2 ** Math.min(failures,3)));
    pollTimer = setTimeout(() => refresh(),delay);
  }
  async function refresh(nextPages = pages,{initial=false,moveFocus=false,filter=taskFilter} = {}) {
    clearTimeout(pollTimer);
    inFlight?.abort();
    const controller = new AbortController();
    inFlight = controller;
    const deadline = setTimeout(() => controller.abort(),8000);
    try {
      const after = nextPages.at(-1);
      const query = new URLSearchParams();
      if (after) query.set("after",after);
      if (filter === "ready") query.set("ready_only","true");
      if (filter === "attention") query.set("needs_attention","true");
    if (Number.isInteger(filter)) query.set("task_number",filter);
      const result = await request(`/v1/jobs/${id}` + (query.size ? "?" + query : ""),{signal:controller.signal});
      if (current !== view || inFlight !== controller) return false;
      if (!Array.isArray(result.tasks)) throw Error("Task status could not be read.");
      latest = result;
      checkedAt = new Date().toLocaleTimeString();
      failures = 0;
      pages = nextPages;
      taskFilter = filter;
      if (!overview.isConnected) {
        data.replaceChildren(overview,taskFilters,taskLookup,tasks,paging);
      } else if (accessLost) {
        overview.after(taskFilters,taskLookup,tasks,paging);
        actions.after(copyPanel);
        copy.hidden = false;
        accessLost = false;
      }
      paint(result,moveFocus);
      if (!initial) health(true);
      return true;
    } catch (error) {
      if (current !== view || inFlight !== controller) return false;
      if (initial) throw error;
      failures++;
      freshness.dataset.freshness = "stale";
      if ([401,403,404].includes(error.status)) {
        health(true);
        watching = false;
        accessLost = true;
        latest = null;
        queueKey = taskKey = undefined;
        rowViews = [];
        cancellationControl.clear();
        if ([copy,cancel].includes(document.activeElement)
          || [queue,collection.panel,taskFilters,taskLookup,tasks,paging,copyPanel,editor,copySource,copyHistory.panel,scheduleOrigin.panel].some(region => region.contains(document.activeElement))) {
          refreshButton.focus();
        }
        copyHistory.update({});
        scheduleOrigin.update(null);
        copySource.hidden = true;
        copyPanel.replaceChildren();
        copyPanel.hidden = copy.hidden = cancel.hidden = true;
        editor.hidden = true;
        editor.open = false;
        paintName(null);
        copyPanel.remove();
        queue.replaceChildren();
          collection.update(null,() => refreshButton.focus());
        taskAttempt.close();
        tasks.replaceChildren();
        taskFilters.remove();
        taskLookup.remove();
        tasks.remove();
        paging.remove();
        updateText(status,"Job status unavailable");
        stopNotice.hidden = true;
        updateText(freshness,(error.status === 401 ? "Sign in again to continue" : "This job is unavailable to your account") + " · Last checked " + checkedAt);
      } else {
        health(false);
        updateText(freshness,"Showing last known status · Last checked " + checkedAt + (watching ? " · Retrying" : " · Refresh to retry"));
      }
      return false;
    } finally {
      clearTimeout(deadline);
      if (inFlight === controller) {
        inFlight = null;
        arm();
      }
    }
  }
  detailMonitor = {
    close() {
      collection.close();
      taskAttempt.close();
      clearTimeout(pollTimer);
      const controller = inFlight;
      inFlight = null;
      controller?.abort();
    },
    visibility() {
      if (document.hidden) clearTimeout(pollTimer);
      else if (watching && !inFlight) void refresh();
    },
  };
  return refresh(pages,{initial:true});
}
let scheduleLayout = "list";

const batchFilters = {all:"All requests",active:"In progress",attention:"Needs attention",pickup:"Ready to collect"};

function stackedTable(title, columns, rows, empty) {
  const panel = table(title,columns,rows,empty);
  panel.classList.add("stacked-table");
  for (const [selector,role] of [["table","table"],["thead, tbody","rowgroup"],["tr","row"],["th","columnheader"],["td","cell"]]) {
    for (const element of panel.querySelectorAll(selector)) element.setAttribute("role",role);
  }
  return panel;
}

function batchCounts(row) {
  return [
    `${row.accepted} of ${row.total} accepted`,
    row.unconfirmed ? `${row.unconfirmed} unconfirmed` : null,
    row.rejected ? `${row.rejected} rejected` : null,
    row.needs_changes ? `${row.needs_changes} ${row.needs_changes === 1 ? "needs" : "need"} changes` : null,
    row.conflicts ? `${row.conflicts} ID ${row.conflicts === 1 ? "conflict" : "conflicts"}` : null,
    row.withdrawn ? `${row.withdrawn} withdrawn` : null,
  ].filter(Boolean).join(" · ");
}

function batchProgressLink(row, filter, label) {
  const link = node("a",label,"batch-progress-link");
  link.setAttribute("aria-label",label + " in " + (row.name || "untitled batch"));
  const url = new URL(location.href);
  url.search = new URLSearchParams({view:"batches",batch:row.id,filter});
  link.href = url;
  link.onclick = event => {
    if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey || event.button !== 0) return;
    event.preventDefault();
    history.pushState(null,"",url);
    navigate("batches",row.id,false);
  };
  return link;
}

function batchExecution(row) {
  const progress = row.execution;
  if (!progress) return "Execution summary unavailable";
  if (!progress.jobs) return "No jobs confirmed";
  const items = node("ul",null,"batch-execution");
  for (const [count,filter,label] of [
    [progress.ready_to_collect,"pickup","ready to collect"],
    [progress.needs_attention,"attention",progress.needs_attention === 1 ? "needs attention" : "need attention"],
    [progress.in_progress,"active","in progress"],
  ]) {
    if (!count) continue;
    const item = node("li");
    item.append(batchProgressLink(row,filter,count + " " + label));
    items.append(item);
  }
  if (progress.unavailable) items.append(node("li",progress.unavailable + (progress.unavailable === 1 ? " job status unavailable" : " job statuses unavailable"),"subtle"));
  return items.childElementCount ? items : "No current action";
}

async function batchHistory(current) {
  let batchQuery = new URLSearchParams(location.search).get("q") ?? "";
  const form = node("form",null,"toolbar batch-history-controls");
  const label = node("label","Find a batch");
  const search = node("input");
  search.type = "search";
  search.maxLength = 120;
  search.value = batchQuery;
  search.placeholder = "Batch name, request name or ID";
  label.append(search);
  const submit = node("button","Search","secondary");
  submit.type = "submit";
  let currentCursors = [null];
  let checkedAt;
  const refresh = button("Refresh history",() => load(currentCursors,true));
  form.append(label,submit,refresh);
  const feedback = node("p",null,"subtle batch-history-feedback");
  feedback.setAttribute("role","status");
  const results = node("div",null,"flow");
  let read = 0;
  async function load(cursors = [null],keepOnFailure = false) {
    const version = ++read;
    feedback.textContent = "Checking saved batches…";
    const params = new URLSearchParams();
    if (batchQuery) params.set("q",batchQuery);
    if (cursors.at(-1)) params.set("before",cursors.at(-1));
    try {
      const result = await request("/v1/batches?" + params);
      if (current !== view || version !== read) return;
      currentCursors = cursors;
      checkedAt = result.checked_at;
      const controls = node("nav",null,"pages");
      controls.setAttribute("aria-label","Batch history pages");
      if (cursors.length > 1) controls.append(button("Newer batches",() => load(cursors.slice(0,-1))));
      if (result.next_before) controls.append(button("Older batches",() => load([...cursors,result.next_before])));
      const tablePanel = stackedTable("Batch receipts",["Batch","Confirmation","Job execution","Receipt"],
        result.receipts.map(row => {
          const name = row.name || "Untitled batch";
          const identity = node("div",null,"batch-identity");
          identity.append(node("strong",name),node("span",time(row.created_at),"subtle"));
          const open = button("Open receipt",() => navigate("batches",row.id));
          open.setAttribute("aria-label","Open receipt for " + name);
          return [identity,batchCounts(row),batchExecution(row),open];
        }), batchQuery ? "No batches match this search." : "No account batch receipts yet.");
      tablePanel.classList.add("batch-history-table");
      results.replaceChildren(tablePanel,controls);
      feedback.textContent = result.receipts.length && checkedAt ? "Job execution checked " + time(checkedAt) : "";
    } catch (error) {
      if (current !== view || version !== read) return;
      if (keepOnFailure && results.querySelector("table") && ![401,403,404].includes(error.status)) {
        feedback.textContent = (checkedAt ? "Showing last known job execution from " + time(checkedAt) + ". " : "") + "Refresh history to try again.";
        return;
      }
      feedback.textContent = error.message;
      results.replaceChildren(button("Retry",() => load(cursors)));
    }
  }
  form.onsubmit = event => {
    event.preventDefault();
    batchQuery = search.value.trim();
    const url = new URL(location.href);
    if (batchQuery) url.searchParams.set("q",batchQuery);
    else url.searchParams.delete("q");
    history.replaceState(null,"",url);
    void load();
  };
  data.replaceChildren(node("p","Find batches submitted to this pool from any of your clients."),
    form,feedback,results);
  await load();
}

function batchTaskStatus(job) {
  const tasks = job.task_states;
  const ready = job.ready_to_collect;
  const closed = Object.entries(tasks).reduce((sum,[stage,count]) => sum + (finalTaskStates.has(stage) ? count : 0),0);
  const stages = Object.entries(tasks).filter(([stage,count]) => count && stage !== "awaiting_delivery")
    .map(([stage,count]) => [state(stage),count]);
  if (ready) stages.unshift(["Ready to collect",ready]);
  if (tasks.awaiting_delivery > ready) stages.push(["Output unavailable",tasks.awaiting_delivery - ready]);
  const singleTask = job.task_count === 1;
  return {
    label:singleTask ? stages[0]?.[0] ?? "Task status unavailable" : closed + " of " + job.task_count + " tasks closed",
    stages:singleTask ? "" : stages.map(([label,count]) => count + " " + label.toLowerCase()).join(" · "),
    next:[ready && "Collect by " + time(job.first_pickup_deadline), queueFinding(job),
      tasks.queued && !job.cancelled && startDeadlineText(job.first_start_deadline),
      tasks.recovering && "Waiting for provider to reconnect",
      (tasks.cancel_requested || tasks.termination_unconfirmed) && "Waiting for provider to confirm stop",
      (tasks.failed || tasks.expired) && "Open the job to review what stopped it",
    ].filter(Boolean).join(" · "),
    active:Boolean(tasks.queued || tasks.leased || tasks.started || tasks.recovering || tasks.cancel_requested || tasks.termination_unconfirmed),
    attention:Boolean(queueFinding(job) || tasks.failed || tasks.expired || tasks.recovering || tasks.completed_uncollected || tasks.termination_unconfirmed || tasks.awaiting_delivery > ready),
    pickup:Boolean(ready),
    watching:closed < job.task_count,
  };
}

async function batchReceipt(current,id) {
  const path = "/v1/batches/" + id;
  let receipt = await request(path);
  if (current !== view) return;
  const statuses = {
    accepted:"Accepted", unconfirmed:"No pool confirmation", needs_changes:"Skipped by submitting client", conflict:"Request ID has different content", withdrawn:"Withdrawn", rejected:"Rejected by pool",
  };
  const header = node("section",null,"panel");
  const actions = node("div",null,"actions");
  const refreshButton = node("button","Refresh batch","secondary");
  refreshButton.type = "button";
  refreshButton.onclick = () => refresh(true);
  actions.append(button("Back to batch history",() => navigate("batches")),refreshButton);
  const freshness = node("p",null,"subtle batch-freshness");
  freshness.setAttribute("role","status");
  const identity = node("div");
  identity.append(node("h2",receipt.name || "Untitled batch"));
  const metadata = node("details",null,"batch-receipt-metadata");
  metadata.append(node("summary","Receipt details"),fields([["Batch ID",receipt.id],["Recorded",time(receipt.created_at)]]));
  header.append(identity,actions,freshness,metadata);
  const summary = node("p",null,"subtle");
  const filters = node("div",null,"actions batch-progress-filters");
  filters.setAttribute("role","group");
  filters.setAttribute("aria-label","Filter batch requests");
  const searchLabel = node("label","Find a request","batch-request-search");
  const search = node("input");
  search.type = "search";
  search.maxLength = 120;
  search.placeholder = "Request name, workload or ID";
  search.value = new URLSearchParams(location.search).get("find") ?? "";
  searchLabel.append(search);
  const empty = node("p","No requests match this filter.","subtle");
  const retryHint = node("p","To retry unconfirmed requests, open this receipt on the client that submitted the batch.","subtle");
  const rows = new Map(receipt.records.map(({request_id},index) => {
    const identity = node("div",null,"batch-identity");
    const name = node("bdi",null,"batch-request-title");
    const description = node("small",null,"subtle");
    const number = "Request " + (index + 1);
    identity.append(name,description,node("code",request_id));
    const submission = node("span");
    const progress = node("div",null,"batch-task-status");
    const label = node("strong");
    const stages = node("span");
    const next = node("span",null,"subtle");
    progress.append(label,stages,next);
    const action = node("div");
    return [request_id,{cells:[identity,submission,progress,action],name,number,description,submission,label,stages,next,action}];
  }));
  const panel = stackedTable("Requests",["Request","Submission","Execution","Details"],
    [...rows.values()].map(row => row.cells),"No requests in this receipt.");
  panel.classList.add("batch-progress-table");
  panel.querySelector("h3").after(summary,filters,searchLabel);
  panel.append(empty,retryHint);
  data.replaceChildren(header,panel);

  const initialFilter = new URLSearchParams(location.search).get("filter");
  let filter = Object.hasOwn(batchFilters,initialFilter) ? initialFilter : "all";
  let snapshot = new Map();
  let checkedAt;
  let failures = 0;
  let accessLost = false;
  let inFlight;
  let pollTimer;
  const controls = Object.entries(batchFilters).map(([key,label]) => [key,label,button(label,() => {
    filter = key;
    const url = new URL(location.href);
    if (key === "all") url.searchParams.delete("filter");
    else url.searchParams.set("filter",key);
    history.replaceState(null,"",url);
    paint();
  })]);
  for (const [key,,control] of controls) control.dataset.batchFilter = key;
  filters.append(...controls.map(([, ,control]) => control));
  search.oninput = () => {
    const url = new URL(location.href);
    if (search.value) url.searchParams.set("find",search.value);
    else url.searchParams.delete("find");
    history.replaceState(null,"",url);
    paint();
  };
  panel.addEventListener("focusout",() => queueMicrotask(() => {
    if (current === view && !accessLost && (filter !== "all" || search.value)) paint();
  }));

  function paint() {
    const counts = {all:receipt.records.length,active:0,attention:0,pickup:0};
    let accepted = 0;
    let schedules = 0;
    let visible = 0;
    let unconfirmed = false;
    const query = search.value.trim().toLowerCase();
    for (const record of receipt.records) {
      const row = rows.get(record.request_id);
      const job = snapshot.get(record.job);
      const status = job ? batchTaskStatus(job) : null;
      const identity = record.job ?? record.schedule;
      const workload = job ? kind(job.template) : record.job ? "Job" : record.schedule ? "Schedule" : "";
      const name = record.label || row.number;
      if (record.job) accepted++;
      if (record.schedule) schedules++;
      if (record.status === "unconfirmed") unconfirmed = true;
      const matches = {
        all:true, active:status?.active, pickup:status?.pickup,
        attention:status?.attention || (record.status !== "accepted") || (checkedAt && record.job && !status),
      };
      for (const key of ["active","attention","pickup"]) if (matches[key]) counts[key]++;
      const element = row.name.closest("tr");
      const found = !query || [record.label,row.number,workload,record.request_id,identity]
        .some(value => value?.toLowerCase().includes(query));
      element.hidden = !(matches[filter] && found) && !element.contains(document.activeElement);
      if (!element.hidden) visible++;
      updateText(row.name,name);
      updateText(row.description,[record.label && row.number,workload].filter(Boolean).join(" · "));
      updateText(row.submission,statuses[record.status] ?? "Unknown");
      updateText(row.label,status?.label ?? (record.job ? checkedAt ? "Job status unavailable" : "Checking job status…" : record.schedule ? "See schedule for its runs" : "No job confirmed"));
      updateText(row.stages,status?.stages ?? "");
      updateText(row.next,status?.next ?? record.message ?? "");
      if (identity && row.action.dataset.id !== identity) {
        row.action.dataset.id = identity;
        const link = record.job ? jobLink(identity) : button("View schedule",() => navigate("schedules",identity));
        link.setAttribute("aria-label",link.textContent + " for " + (record.label ? name + ", " : "") + row.number);
        row.action.replaceChildren(link);
      }
    }
    const totals = [accepted && accepted + (accepted === 1 ? " job" : " jobs"), schedules && schedules + (schedules === 1 ? " schedule" : " schedules")].filter(Boolean);
    updateText(summary,totals.length ? totals.join(" · ") + " accepted" : "No jobs or schedules accepted");
    for (const [key,label,control] of controls) {
      updateText(control,label + " (" + counts[key] + ")");
      control.setAttribute("aria-pressed",String(key === filter));
    }
    empty.hidden = visible > 0 || !counts.all;
    retryHint.hidden = !unconfirmed;
  }

  const hasUnconfirmed = () => receipt.records.some(record => record.status === "unconfirmed");
  function arm() {
    clearTimeout(pollTimer);
    if (current !== view || document.hidden || accessLost || inFlight) return;
    const watching = receipt.records.some(({job}) => job && (!snapshot.has(job) || batchTaskStatus(snapshot.get(job)).watching));
    if (failures || watching || hasUnconfirmed()) pollTimer = setTimeout(() => refresh(),Math.min(120000,15000 * 2 ** failures));
  }

  async function refresh(manual = false,initial = false) {
    if (inFlight || current !== view) return;
    clearTimeout(pollTimer);
    const controller = new AbortController();
    const {signal} = controller;
    const deadline = setTimeout(() => controller.abort(),8000);
    inFlight = controller;
    refreshButton.setAttribute("aria-busy","true");
    try {
      const next = !initial && (manual || hasUnconfirmed()) ? await request(path,{signal}) : receipt;
      const jobs = [...new Set(next.records.flatMap(record => record.job ? [record.job] : []))];
      const progress = jobs.length ? await request("/v1/jobs/progress",{method:"POST",body:{jobs},signal}) : [];
      if (current !== view) return;
      receipt = next;
      snapshot = new Map(progress.map(job => [job.job,job]));
      checkedAt = new Date().toLocaleTimeString();
      failures = 0;
      accessLost = false;
      identity.hidden = false;
      metadata.hidden = false;
      panel.hidden = false;
      const missing = jobs.length - snapshot.size;
      updateText(freshness,(missing ? missing + (missing === 1 ? " job status" : " job statuses") + " unavailable · " : "") + "Checked " + checkedAt);
      paint();
    } catch (error) {
      if (current !== view) return;
      if ([401,403,404].includes(error.status)) {
        accessLost = true;
        snapshot = new Map();
        if (panel.contains(document.activeElement)) refreshButton.focus();
        identity.hidden = true;
        metadata.hidden = true;
        panel.hidden = true;
        updateText(freshness,error.status === 401 ? "Sign in again to see this batch." : "This batch is unavailable to your account.");
      } else {
        failures = Math.min(failures + 1,3);
        updateText(freshness,accessLost ? "Batch access could not be checked. Refresh batch to try again." : checkedAt ? "Showing last known job states · Last checked " + checkedAt + " · Retrying" : "Job progress unavailable · Retrying");
      }
    } finally {
      clearTimeout(deadline);
      inFlight = null;
      refreshButton.removeAttribute("aria-busy");
      arm();
    }
  }
  detailMonitor = {
    close() { clearTimeout(pollTimer); inFlight?.abort(); },
    visibility() {
      if (document.hidden) clearTimeout(pollTimer);
      else if (!accessLost) void refresh();
    },
  };
  freshness.textContent = "Checking batch progress…";
  paint();
  await refresh(false,true);
}

function scheduleRule(timing) {
  return timing.kind === "once"
    ? scheduleTiming.previewLabel(timing.at, timing) : scheduleTiming.patternLabel(timing);
}
function scheduleDates(dates, timing) {
  const list = node("ol",null,"schedule-date-list");
  const zone = timing.timezone ? node("p",timing.timezone,"subtle schedule-preview-zone") : null;
  for (const date of dates.slice(0,10)) {
    const item = node("li");
    const label = scheduleTiming.previewLabel(date,timing);
    if (timing.timezone && timing.timezone !== "UTC" && label.includes(" · ")) {
      const [local,utc] = label.split(" · ");
      item.append(node("time",local.replace(" " + timing.timezone,"")),
        node("span",utc,"subtle schedule-preview-utc"));
    } else {
      item.append(node("time",label));
    }
    item.firstElementChild.dateTime = date;
    list.append(item);
  }
  const next = node("details");
  const count = Math.min(dates.length,10);
  next.append(node("summary",count === 1 ? "Eligible start time" : `Next ${count} eligible start times`));
  if (zone) next.append(zone);
  next.append(list);
  next.open = true;
  return next;
}
const resolveLocalStart = body => request("/v1/schedules/resolve-time",{method:"POST",body});
function scheduleTimingEditor(record, endpoint, {cancel, saved, isCurrent}) {
  const form = node("form",null,"schedule-timing-editor");
  const heading = node("h4","Edit schedule timing");
  heading.tabIndex = -1;
  const fieldset = node("fieldset");
  const type = node("select");
  type.id = "schedule-edit-kind";
  type.append(new Option("Run once later","once"),new Option("Repeat on a schedule","cron"));
  type.value = record.timing.kind;
  const typeLabel = node("label","Schedule type");
  typeLabel.append(type);
  let expected = record.revision;
  let reviewed = null;
  let conflict = false;
  const preview = node("div",null,"schedule-edit-preview");
  const latest = node("div",null,"schedule-edit-latest");
  const feedback = node("p",null,"schedule-edit-feedback");
  feedback.setAttribute("role","alert");
  const submit = node("button","Preview changes","primary");
  submit.type = "submit";
  const discard = button("Discard changes",cancel);
  function clearReview() {
    reviewed = null;
    preview.replaceChildren();
    submit.textContent = "Preview changes";
    submit.disabled = conflict;
    if (!conflict) feedback.textContent = "";
  }
  const editor = scheduleTiming.build("schedule-edit-",scheduleTiming.createState(),clearReview,resolveLocalStart);
  editor.load(record.timing);
  type.onchange = () => { editor.setKind(type.value); clearReview(); };
  fieldset.append(typeLabel,editor.element);
  const reload = button("Review latest revision",async () => {
    try {
      const current = await request(endpoint + "/definition");
      if (!isCurrent()) return;
      expected = current.revision;
      conflict = false;
      clearReview();
      const title = node("h5",`Saved revision ${expected}`);
      title.tabIndex = -1;
      const timing = current.timing;
      latest.replaceChildren(title,fields([
        ["Saved timing",scheduleRule(timing)],
        ...(timing.expression ? [["Cron expression",timing.expression],["Time zone",timing.timezone]] : []),
      ["State",scheduleTiming.scheduleState(current)],
        ["Per-run cap",amountLabel(current.budget_base_units ?? current.job.quote.budget,current.job.quote.asset)],
      ]),node("p","Your draft is below. Review it against these saved settings before previewing again.","subtle"));
      reload.hidden = true;
      title.focus();
    } catch (error) {
      if (isCurrent()) feedback.textContent = error.message;
    }
  });
  reload.hidden = true;
  const actions = node("div",null,"actions");
  actions.append(submit,discard,reload);
  form.append(heading,node("p","Choose when future runs become eligible. Runs already created keep their original schedule.","subtle"),
    latest,fieldset,preview,feedback,actions);
  form.onsubmit = async event => {
    event.preventDefault();
    if (conflict || fieldset.disabled) return;
    let saving = false;
    let completed = false;
    fieldset.disabled = submit.disabled = discard.disabled = true;
    feedback.textContent = "";
    submit.textContent = "Checking eligible times…";
    try {
      const timing = await editor.read();
      if (!isCurrent()) return;
      const key = JSON.stringify(timing);
      saving = reviewed === key;
      if (saving) {
        submit.textContent = "Saving timing…";
        const result = await request(endpoint + "/timing",{method:"PATCH",body:{revision:expected,timing}});
        if (!isCurrent()) return;
        completed = true;
        await saved(result,timing);
        return;
      }
      const dates = await request("/console/schedule-preview",{method:"POST",body:timing});
      if (!isCurrent()) return;
      if (!dates.length) throw Error("Choose a start time in the future.");
      reviewed = key;
      const title = node("h5","Review timing before saving");
      title.tabIndex = -1;
      preview.replaceChildren(title,scheduleDates(dates,timing));
      title.focus();
    } catch (error) {
      if (!isCurrent()) return;
      if (saving && error.code === "schedule_revision_conflict") {
        conflict = true;
        clearReview();
        reload.hidden = false;
        feedback.textContent = "This schedule changed while you were editing. Review the saved revision before applying your draft.";
        reload.focus();
      } else if (saving && error.code === "schedule_deadline_elapsed") {
        clearReview();
        feedback.textContent = "The first eligible time passed before saving. Preview again or choose a later time.";
      } else if (saving && (!error.status || error.status >= 500)) {
        feedback.textContent = "The pool could not confirm the save. Try again to check it against the same saved revision.";
      } else {
        feedback.textContent = error.message;
      }
    } finally {
      if (!completed) {
        fieldset.disabled = discard.disabled = false;
        submit.disabled = conflict;
        submit.textContent = reviewed ? "Save timing" : "Preview changes";
      }
    }
  };
  return {form,heading};
}
async function schedules(current, selected=null) {
  const nav = node("nav",null,"pages");
  nav.setAttribute("aria-label","Schedule pages");
  const form = node("form",null,"record-context schedule-search");
  form.setAttribute("role","search");
  form.setAttribute("aria-label","Find schedules");
  const search = node("input");
  search.type = "search";
  search.maxLength = 128;
  search.placeholder = "Name, workload or schedule ID";
  search.setAttribute("aria-label","Search schedules");
  const status = node("select");
  status.setAttribute("aria-label","Filter schedules by status");
  for (const [value,label] of [["","All statuses"],["scheduled","Scheduled"],["paused","Paused"],["finished","No future runs"]]) {
    status.add(new Option(label,value));
  }
  const submit = node("button","Find schedules","secondary");
  submit.type = "submit";
  const clear = button("Clear filters",() => {
    search.value = status.value = "";
    search.focus();
    return load(filters(),[null],true);
  });
  const feedback = node("p",null,"subtle schedule-search-feedback");
  feedback.setAttribute("role","status");
  feedback.tabIndex = -1;
  form.append(search,status,submit,clear);

  const urlFilters = new URLSearchParams(location.search);
  search.value = (urlFilters.get("q") || "").slice(0,128);
  status.value = urlFilters.get("status") || "";
  const filters = () => ({q:search.value.trim(),status:status.value});
  let applied = filters();
  let pages = [null];
  let rows = [];
  let loaded = false;
  let listRequest = 0;
  let dueCount = 0;
  async function load(criteria, cursors, remember = false) {
    const requested = ++listRequest;
    const fromPageControl = nav.contains(document.activeElement);
    const timeline = scheduleLayout === "timeline";
    const inactive = timeline && ["paused","finished"].includes(criteria.status);
    const query = timeline
      ? scheduleTiming.upcomingParameters(criteria,cursors.at(-1))
      : scheduleTiming.searchParameters(criteria,cursors.at(-1));
    const route = timeline ? "/v1/schedules/upcoming" : "/v1/schedules/search";
    updateText(feedback,timeline ? "Loading next runs…" : "Loading schedules…");
    list.setAttribute("aria-busy","true");
    try {
      const response = inactive ? {schedules:[]} : await request(route + (query.size ? "?" + query : ""));
      if (current !== view || requested !== listRequest) return;
      rows = response.schedules;
      dueCount = response.due_count ?? 0;
      applied = criteria;
      pages = cursors;
      loaded = true;
      if (remember) {
        const url = new URL(location.href);
        for (const [key,value] of Object.entries(applied)) {
          if (value) url.searchParams.set(key,value);
          else url.searchParams.delete(key);
        }
        window.history.replaceState(window.history.state,"",url);
      }
      const pagination = [];
      if (pages.length>1) pagination.push(button(timeline ? "Earlier times" : "Previous schedules",() => load(applied,pages.slice(0,-1))));
      if (timeline ? isId(response.next_after?.id) : isId(response.next_after)) {
        pagination.push(button(timeline ? "Later times" : "Next schedules",() => load(applied,[...pages,response.next_after])));
      }
      nav.replaceChildren(...pagination);
      updateText(feedback,timeline ? scheduleTiming.dueMessage(dueCount) :
        rows.length ? `${rows.length} ${rows.length === 1 ? "schedule" : "schedules"} on this page` : "");
      draw();
      if (fromPageControl) feedback.focus();
    } catch (error) {
      if (current !== view || requested !== listRequest) return;
      health(false);
      updateText(feedback,error.message + (loaded ? " Showing the previous results." : ""));
      const retry = button("Retry schedule search",() => load(criteria,cursors,remember));
      feedback.append(" ",retry);
    } finally {
      if (current === view && requested === listRequest) list.removeAttribute("aria-busy");
    }
  }
  form.onsubmit = event => {
    event.preventDefault();
    void load(filters(),[null],true);
  };
  status.onchange = () => form.requestSubmit();
  const history = node("div");
  const list = node("div");
  const tabs = node("div",null,"actions schedule-view-switch");
  tabs.setAttribute("role","group");
  tabs.setAttribute("aria-label","Schedule view");
  let selection = 0;

  async function open(row, confirmed, notice) {
    row = rows.find(entry => entry.id === row.id) ?? row;
    const requested = ++selection;
    const endpoint = `/v1/schedules/${row.id}`;
    const read = () => request(endpoint + "/definition");
    const record = confirmed ?? await read();
    if (current !== view || requested !== selection || !history.isConnected) return;
    Object.assign(row,{kind:record.timing.kind,timezone:record.timing.timezone ?? null,paused:record.paused,
      next_at:record.next_at,revision:record.revision});
    const box = node("section",null,"panel schedule-detail");
    const availability = node("span",scheduleTiming.scheduleState(record));
    const eligibility = !record.paused && record.next_at
      ? node("span",scheduleTiming.previewLabel(record.next_at,record.timing))
      : null;
    box.append(node("h3",record.label || kind(record.job.template)),fields([
      ...(record.label ? [["Workload",kind(record.job.template)]] : []),
      ["Time rule",scheduleRule(record.timing)],
      ...(record.timing.expression ? [["Cron expression",record.timing.expression]] : []),
      ["Time zone",record.timing.timezone ?? "Fixed instant"],
      ["State",availability],
      ...(eligibility ? [["Next eligibility",eligibility]] : []),
      ["Revision",record.revision],
      ["Per-run spending cap",amountLabel(record.budget_base_units ?? record.job.quote.budget,record.job.quote.asset)],
      ["Maximum overlapping runs",record.options.max_active_runs],
      ["Missed-run catch-up limit",record.options.catch_up_count],
    ]));
    const statusFeedback = node("p",notice,"subtle");
    statusFeedback.setAttribute("role","status");
    statusFeedback.hidden = !notice;
    box.append(statusFeedback);
    const actions = node("div",null,"actions");
    const back = button("Back to schedules",() => {
      ++selection;
      history.replaceChildren();
      const url = new URL(location.href);
      if (url.searchParams.has("schedule")) {
        url.searchParams.delete("schedule");
        window.history.replaceState(window.history.state,"",url);
        updateText(el("member-title"),"Schedules");
      }
      (list.querySelector(`[data-schedule="${row.id}"]`) ?? (scheduleLayout === "list" ? listToggle : timelineToggle)).focus();
    });
    if (record.paused || record.next_at) {
      const change = button(record.paused ? "Resume schedule" : "Pause future runs",async () => {
        const wanted = !record.paused;
        const operation = wanted ? "/pause" : "/resume";
        message("Checking schedule status…");
        const outcome = await scheduleTiming.reconcileControl({
          id:row.id, paused:wanted, read,
          write:() => request(endpoint + operation + scheduleTiming.controlQuery(record),{method:"POST",body:{}}),
        });
        if (current !== view || requested !== selection || !box.isConnected) return;
        if (!outcome.record) {
          availability.textContent = "Last known: " + scheduleTiming.scheduleState(record);
          if (eligibility) eligibility.closest("div").hidden = true;
          const refresh = button("Refresh schedule status",async () => {
            try {
              const refreshed = await read();
              if (current !== view || requested !== selection || !box.isConnected) return;
              if (await open(row,refreshed)) {
                message("Schedule status refreshed.");
                if (scheduleLayout === "timeline" || applied.status) await load(applied,scheduleLayout === "timeline" ? [null] : pages);
              }
            } catch {
              if (current === view && requested === selection && box.isConnected) {
                statusFeedback.textContent = "Current schedule status is still unavailable. Try refreshing again.";
              }
            }
          });
          change.replaceWith(refresh);
          statusFeedback.hidden = false;
          statusFeedback.textContent = outcome.feedback;
          message("");
          refresh.focus();
          return;
        }
        if (await open(row,outcome.record,outcome.warning ? outcome.feedback : null)) {
          message(outcome.warning ? "" : outcome.feedback);
          if (scheduleLayout === "timeline" || applied.status) await load(applied,scheduleLayout === "timeline" ? [null] : pages);
        }
      });
      actions.append(change);
    }
    const edit = button("Edit schedule timing",() => {
      actions.hidden = true;
      const editor = scheduleTimingEditor(record,endpoint,{
        isCurrent:() => current === view && requested === selection && editor.form.isConnected,
        cancel:() => {
          editor.form.remove();
          actions.hidden = false;
          edit.focus();
        },
        saved:async (result,timing) => {
          Object.assign(row,{kind:timing.kind,timezone:timing.timezone ?? null,next_at:result.next[0],revision:result.revision});
          if (scheduleLayout !== "timeline") draw();
          try {
            if (await open(row)) {
              message("Schedule timing saved.");
              if (scheduleLayout === "timeline") await load(applied,[null]);
            }
          } catch {
            if (current !== view) return;
            editor.form.remove();
            const refresh = button("Refresh schedule",() => open(row));
            box.append(node("p","Timing was saved. Refresh to see the updated schedule.","subtle"),refresh);
            refresh.focus();
          }
        },
      });
      box.append(editor.form);
      editor.heading.focus();
    });
    actions.append(edit,back);
    box.append(actions);
    const records = node("div",null,"schedule-run-history");
    function paintRuns(items, cursors) {
      const list = table("Run history",["Eligible at","Status","Revision","Job"],items.map(run => [
        scheduleTiming.runTime(run),scheduleTiming.runState(run),run.revision,run.job ? jobLink(run.job) : "None",
      ]), cursors.length > 1 ? "No older runs." : "No runs recorded.");
      scheduleTiming.layoutTable(list.querySelector("table"),"schedule-run-table");
      const paging = node("nav",null,"pages");
      paging.setAttribute("aria-label","Run history pages");
      async function load(next) {
        const after = next.at(-1);
        const rows = await request(endpoint + (after ? "?" + new URLSearchParams({after}) : ""));
        if (current !== view || requested !== selection || !records.isConnected) return;
        paintRuns(rows,next);
        records.focus();
      }
      if (cursors.length > 1) paging.append(button("Newer runs",() => load(cursors.slice(0,-1))));
      if (items.length === 100 && isId(items.at(-1).id)) paging.append(button("Older runs",() => load([...cursors,items.at(-1).id])));
      records.replaceChildren(list,...(paging.childElementCount ? [paging] : []));
    }
    records.tabIndex = -1;
    history.replaceChildren(box,records);
    draw();
    box.tabIndex = -1;
    box.focus();
    async function loadRuns() {
      records.replaceChildren(node("p","Loading run history…","subtle"));
      try {
        const runs = await request(endpoint);
        if (current === view && requested === selection && records.isConnected) paintRuns(runs,[null]);
      } catch {
        if (current !== view || requested !== selection || !records.isConnected) return;
        records.replaceChildren(node("p","Run history is unavailable.","subtle"),button("Retry run history",loadRuns));
      }
    }
    void loadRuns();
    return true;
  }

  function viewSchedule(row) {
    const control = button("View schedule",() => open(row));
    control.dataset.schedule = row.id;
    control.setAttribute("aria-label",`View schedule for ${row.label || kind(row.template)}`);
    return control;
  }
  function changeLayout(mode) {
    if (scheduleLayout === mode) return;
    scheduleLayout = mode;
    loaded = false;
    rows = [];
    pages = [null];
    list.replaceChildren();
    nav.replaceChildren();
    updateLayout();
    return load(applied,pages);
  }
  const listToggle = button("List", () => changeLayout("list"));
  const timelineToggle = button("Timeline", () => changeLayout("timeline"));
  tabs.append(listToggle,timelineToggle);

  function updateLayout() {
    listToggle.setAttribute("aria-pressed", String(scheduleLayout === "list"));
    timelineToggle.setAttribute("aria-pressed", String(scheduleLayout === "timeline"));
  }
  function draw() {
    if (scheduleLayout === "list") {
      const empty = applied.q || applied.status ? "No schedules match these filters." : "No schedules on this page.";
      const panel = table("Schedules",["Schedule","Status","Schedule time zone","Next eligibility",""],
        rows.map(row => scheduleTiming.scheduleRow(row,kind(row.template),viewSchedule(row))),empty);
      scheduleTiming.layoutTable(panel.querySelector("table"),"schedule-list-table");
      list.replaceChildren(panel);
      return;
    }
    const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
    const upcoming = rows.filter(row => !row.paused && row.next_at);
    list.replaceChildren(node("h3","Next eligible runs"),node("p",
      `One future time per enabled schedule, soonest first. Display time zone: ${zone}.`,"subtle"));
    if (!upcoming.length) {
      const reason = ["paused","finished"].includes(applied.status) ? "This status has no future eligibility times. Choose Scheduled to see upcoming runs."
        : applied.q ? "No upcoming schedules match this search." : pages.length > 1 ?
          "No later eligibility times. Return to earlier times to refresh." : "No future eligibility times.";
      list.append(node("p",reason));
      return;
    }
    const agenda = node("ol",null,"schedule-agenda");
    for (const row of upcoming) {
      const item = node("li");
      const when = scheduleTiming.nextTime(row);
      item.append(when,scheduleTiming.upcomingIdentity(row,kind(row.template)),viewSchedule(row));
      agenda.append(item);
    }
    list.append(agenda);
  }

  data.replaceChildren(node("p","A schedule sets eligibility. Pausing future runs leaves active jobs in place.","subtle"),form,tabs,feedback,list,nav,history);
  updateLayout();
  await Promise.all([load(applied,pages), selected && open({id:selected})]);
}

const templates = () => request("/v1/catalog").then(rows => rows.map(e => JSON.parse(e.payload)));
async function catalog(current) {
  const [rows,profiles] = await Promise.all([templates(),request("/v1/dispatch-profiles").catch(() => null)]);
  if (current !== view) return;
  const grid = node("div",null,"catalog-grid");
  for (const row of rows) {
    const box=node("article",null,"panel");
    const profile = profiles?.[row.max.gpus ? "runsc-nvidia-v1" : "runsc-cpu-v1"];
    const status = row.max.gpus ? (profile?.qualified ? "GPU profile qualified" : "GPU dispatch unavailable") : "CPU workload";
    box.append(node("h3",kind(row.kind)),node("p",`Version ${row.version} · ${status}`,"subtle"),
      fields([["Publisher",row.publisher],["Executable image",row.image],["Max CPU",row.max.cpu_millis+" millicores"],
        ["Max memory",row.max.ram_mib+" MiB"],["Task time limit",row.timeout_s+" seconds"],["License",row.license]]));
    if (row.max.gpus && profile?.qualified === false && profile.reason) box.append(node("p",profile.reason,"subtle"));
    if (row.max.gpus && profile?.qualified) {
      box.append(node("p",row.kind === "vector-add" && row.version === 1 && profile.gpu_results === true
        ? "Submit in the installed client. Your own GPU is free. Choose fixed GPU results for 1 credit per job split across accepted tasks."
        : "Submit in the installed client using your own qualified GPU at no charge.","subtle"));
    }
    if (!row.max.gpus && names.has(row.kind)) box.append(button("Create job with this version",() => {
      navigate("new");
      draft.preselect = `${row.kind}/${row.version}`;
    }));
    grid.append(box);
  }
  data.replaceChildren(grid);
  if (!rows.length) data.append(node("p","No approved versions are available."));
}
async function compute(current,pages=[null]) {
  const after = pages.at(-1);
  const [offers,account] = await Promise.all([request("/v1/capacity"+(after ? "?"+new URLSearchParams({after}) : "")),request("/console/workspace")]);
  if (current !== view) return;
  const paging=node("div",null,"pages");
  if (pages.length>1) paging.append(button("Previous owners",() => compute(current,pages.slice(0,-1))));
  if (offers.next) paging.append(button("Next owners",() => compute(current,[...pages,offers.next])));
  const gpu = offers.dispatch_profiles?.["runsc-nvidia-v1"];
  const readiness = node("section",null,"panel member-section compute-readiness");
  const total = offers.totals;
  const summary = node("dl",null,"overview-metrics compute-metrics");
  for (const [label,value] of [
    ["Machines with recent reports",total?.online_providers],
    ["CPU cores reported",total && total.online_cpu_millis/1000],
    ["GPU devices reported",total?.online_gpus],
  ]) {
    const item = node("div",null,"overview-metric");
    item.append(node("dt",label),node("dd",value == null ? "Unavailable" : value.toLocaleString()));
    summary.append(item);
  }
  readiness.append(node("h3",gpu?.qualified === false ? "GPU dispatch unavailable" :
    gpu?.qualified ? "GPU profile qualified" : "GPU qualification status unavailable"));
  if (gpu?.reason) readiness.append(node("p",gpu.reason,"subtle"));
  data.replaceChildren(summary,readiness,
    node("p",`Updated ${time(offers.sampled_at)} · Reports from the last ${offers.online_window_seconds}s count as recent.`,"subtle"),
    table("Providers visible to your account",["Owner","Recent machines","Visible machines","Reported CPU cores","Reported GPU devices"],
      offers.providers.map(p => [p.owner,p.online_providers,p.providers,p.online_cpu_millis/1000,p.online_gpus]),
      "No eligible offers are visible. Check pool membership and whether your provider is sharing."),
    paging,node("p","Reports show configured limits. The scheduler checks workload fit, availability, existing reservations and funding at dispatch.","subtle"),
    table("Your pools",["Pool"],account.pools.map(pool => [pool]),"This account has no pool memberships."));
}
function checkoutPanel(config) {
  const panel = node("section",null,"panel");
  if (!config) {
    panel.append(node("h3","Buy test compute"),node("p","Payment settings are unavailable. Open Usage & billing again to retry.","subtle"));
  } else {
    checkoutRecovery.mount(panel,{
      surface:"web", config,
      createOrder: ({order,cents}) => request("/v1/payments/checkout",{method:"POST",body:{id:order,cents}}),
      readOrder: order => request("/v1/payments/orders/" + order),
      listOrders: () => request("/v1/payments/orders"),
    });
  }
  return panel;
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
      reject(new Error("The billing controls could not load. Check your connection and retry."));
    };
    document.head.append(script);
  });
}
const loadUsageHistory = billingScript("/usage-history.js");
const loadCheckoutRecovery = billingScript("/checkout-recovery.js");
async function billing(current) {
  await Promise.all([loadUsageHistory(), loadCheckoutRecovery()]);
  if (current !== view) return;
  const finance = node("div",null,"member-stack");
  const historyPanel = node("section", null, "panel member-section");
  const filters = node("div");
  filters.id = "member-usage-search";
  const records = node("div");
  const breakdown=node("div");
  let activeAttemptPanel;
  function renderStatement(usage, filtered) {
    activeAttemptPanel?.close();
    breakdown.replaceChildren();
    records.replaceChildren();
    if (!usage) return;
    const statement = stackedTable("Usage results",["Job","Billing","CPU time",""],usage.map(row => {
      const billing = consoleUsageBilling(row);
      const provider = row.role === "provider";
      const role = provider ? "Provider" : "Job owner";
      const workload = kind(row.workload);
      const identity = poolUsageHistory.jobIdentity(row,workload);
      const settlement = node("div",null,"usage-entry");
      settlement.append(node("strong",billing.summary),node("small",role,"subtle"));
      const trigger = button("View usage",() => {
        const panel = node("section",null,"panel member-section usage-details");
        const heading = node("h3",null,"usage-job-title");
        heading.append(node("bdi",row.job_label || workload)," usage");
        heading.tabIndex = -1;
        const actions = node("div",null,"actions");
        const close = button("Close usage details",() => {
          activeAttemptPanel?.close();
          breakdown.replaceChildren();
          trigger.focus();
        });
        if (!provider) actions.append(jobLink(row.job));
        if (row.machine_id) actions.append(usageLink("View machine usage",{machine:row.machine_id}));
        activeAttemptPanel?.close();
        const attempt = attemptPanel(current);
        activeAttemptPanel = attempt;
        const inspect = node("button","Inspect attempt","secondary");
        inspect.type = "button";
        inspect.setAttribute("aria-pressed","false");
        inspect.addEventListener("click",() => attempt.open({
          attempt:row.attempt,heading:"Attempt status",label:"attempt details",
        },inspect));
        actions.append(inspect,close);
        panel.append(heading, fields([
          ["Billing status",row.hold_state === "settled" ? "Settled" : billing.summary],
          ...billing.fields,["Role",role],
          ["Workload",workload],
          ...attemptActivity.gpuFailureFields(row.gpu_memory_failure,units),
          ["Measured CPU time",consoleUsageCpuTime(row.cpu_us)],
          attemptActivity.cpuQuota(row),
          ["Billing meter",row.tariff?.meter ?? "Not recorded"],
          ...(row.tariff?.meter === "gpu-result-v1" ? [["Pricing","1 credit per job split across accepted tasks. No time charge."]]
            : row.tariff?.asset === "owner" ? [] : [["CPU rate per CPU-second",units(row.tariff?.cpu_rate,row.tariff?.asset)]]),
          ...(row.tariff?.meter === "cpu-v3" ? [["Job minimum","1 credit split across tasks"]] : []),
          ...poolUsageHistory.creditCarryFields(row),
          ...attemptActivity.gpuUsageFields(row,consoleUsageCpuTime),
          ["Attempt",row.attempt],["Job",row.job],...poolUsageHistory.machineValue(row),
        ]),actions,attempt.panel);
        breakdown.replaceChildren(panel);
        heading.focus();
      });
      trigger.setAttribute("aria-label",`View usage for ${row.job_label || workload}, ${role.toLowerCase()}, attempt ${row.attempt}`);
      const cpu = node("div",null,"usage-entry");
      cpu.append(node("span",consoleUsageCpuTime(row.cpu_us)),node("small","CPU time","subtle usage-cpu-label"));
      return [identity,settlement,cpu,trigger];
    }),filtered ? "No usage matches these filters." : "No recorded usage receipts.");
    statement.classList.add("usage-statement");
    statement.classList.remove("panel","member-section");
    statement.firstElementChild.remove();
    records.append(statement);
  }
  historyPanel.append(node("h3","Usage and settlements"),filters,records,breakdown);
  data.replaceChildren(finance,historyPanel);
  const search = poolUsageHistory.mount(filters, {
    initial: new URLSearchParams(location.search),
    list: (params, signal) => request("/v1/usage/search?" + params, {signal}),
    exportCsv: (params, signal) => request("/v1/usage/export?" + params, {signal, asBlob:true}),
    render: renderStatement,
    cpuTime: consoleUsageCpuTime,
    amount: formatConsoleAmount,
    onApply: criteria => {
      if (current !== view) return;
      const url = new URL(location.href);
      poolUsageHistory.writeFilters(url, criteria);
      history.replaceState(history.state,"",url);
    },
  });
  async function loadFinance() {
    finance.replaceChildren(node("p","Loading balances…","subtle"));
    try {
      const [wallets,payments] = await Promise.all([
        request("/v1/balances"),
        request("/v1/payments/settings").catch(()=>null),
      ]);
      if (current !== view) return;
      const balances = balancesPanel(wallets);
      poolUsageHistory.renderCreditActivity(balances, wallets.find(wallet => wallet.asset === "contribution"), formatConsoleAmount);
      finance.replaceChildren(balances,spendingAllowancesPanel(wallets),checkoutPanel(payments));
    } catch (error) {
      if (current === view) finance.replaceChildren(node("p",error.message,"subtle"),button("Retry balances",loadFinance));
    }
  }
  await Promise.all([search.open(),loadFinance()]);
}

const makeDraft = () => ({selected:"", hashes:[""], pool:"", cpu:1000, ram:256, disk:8, parallel:1,
  retries:0, timeout:180, deadline:120, timing:"immediate", schedule:scheduleTiming.createState(),
  asset:"contribution", rate:"0", budget:"1", request:null});
draft = makeDraft();
let submissionAccount;
let submissionVersion = 0;
let pendingSubmission;
let pendingLookup;
let pendingLookupError = false;
let renderPendingSubmission = () => {};

function updateJobBuilderLink() {
  const link = el("member-create-job");
  link.textContent = pendingSubmission ? "Resolve submission" : "New job";
  link.hidden = page === "new";
}

function setPendingSubmission(entry) {
  ++submissionVersion;
  pendingSubmission = entry;
  updateJobBuilderLink();
  renderPendingSubmission();
}

function restoreSubmissionAccount(account) {
  if (submissionAccount === account) return;
  submissionAccount = account;
  pendingLookupError = false;
  let legacy;
  if (account) {
    const storage = "pool-unconfirmed-submission-" + account;
    try {
      const saved = JSON.parse(sessionStorage.getItem(storage));
      if (isId(saved?.key)) legacy = {key:saved.key, account, legacyStorage:storage,
        storeKey:/^pool-job-[a-f0-9]{64}$/.test(saved.storeKey) ? saved.storeKey : undefined};
    } catch { /* The pool copy is independent of browser storage. */ }
  }
  setPendingSubmission(legacy);
}

async function syncPendingSubmission(replace = false) {
  if (!submissionAccount || (pendingSubmission?.sending && !replace)) return;
  const version = submissionVersion;
  const wasIdle = !pendingSubmission;
  if (!replace && pendingLookup?.version === version) return pendingLookup.promise;
  const promise = (async () => {
    try {
      const saved = await request("/console/submission-recovery");
      if (version !== submissionVersion) return;
      if (saved.request_id !== null && !isId(saved.request_id)) throw Error("Invalid submission reference.");
      pendingLookupError = false;
      if (saved.request_id && pendingSubmission?.key !== saved.request_id && (!pendingSubmission || replace)) {
        setPendingSubmission({key:saved.request_id, account:submissionAccount, restored:true});
      } else if (wasIdle) {
        renderPendingSubmission();
      }
    } catch {
      if (version !== submissionVersion) return;
      pendingLookupError = true;
      if (wasIdle) renderPendingSubmission();
    }
  })();
  pendingLookup = {version,promise};
  await promise;
  if (pendingLookup?.promise === promise) pendingLookup = undefined;
}

async function builder(current) {
  void syncPendingSubmission();
  const [all,account,{mountWorkloadInputs,mountSpendingLimits}] = await Promise.all([templates(),request("/console/workspace"),import("/server-signin.js")]);
  if (current !== view) return;
  const supported = all.filter(t => !t.max.gpus && ["line-stats","wav-flac"].includes(t.kind));
  const selection = draft.preselect || draft.selected;
  if (!supported.some(t => `${t.kind}/${t.version}` === selection)) draft.selected = "";
  else draft.selected = selection;
  delete draft.preselect;
  const panel = node("div",null,"builder-layout");
  const form = node("form",null,"member-stack");
  const summary = node("aside",null,"panel builder-summary");
  const notes = node("div");
  const reviewPanel = node("section",null,"panel submission-review-card");
  const reviewTitle = node("h3","Review submission");
  reviewTitle.id = "web-submission-review-title";
  reviewTitle.tabIndex = -1;
  reviewPanel.setAttribute("aria-labelledby",reviewTitle.id);
  const estimate = node("div");
  const submit = button("Submit job",submitJob,"primary");
  submit.hidden = true;
  const reviewActions = node("div",null,"actions");
  const editReviewedJob = button("Edit spending limits", () => pricing.focusBudget());
  editReviewedJob.hidden = true;
  reviewActions.append(submit,editReviewedJob);
  reviewPanel.append(reviewTitle,estimate,reviewActions);
  reviewPanel.hidden = true;
  summary.append(node("h3","Draft summary"),notes);
  const controls = {};
  const output = input => input.type === "number" ? input.valueAsNumber : input.value;
  const control = (key, label, opts = {}) => {
    const wrap = node("label",label);
    const input = node(opts.choices ? "select" : "input");
    if (opts.choices) input.append(...opts.choices.map(([value,title]) => new Option(title,value)));
    else {
      input.type = opts.type ?? "text";
      if (opts.min !== undefined) input.min = opts.min;
      if (opts.max !== undefined) input.max = opts.max;
      if (opts.pattern) input.pattern = opts.pattern;
    }
    input.value = draft[key] ?? "";
    wrap.append(input);
    input.required = true;
    input.oninput = () => { draft[key] = output(input); invalidate(); };
    controls[key] = input;
    return wrap;
  };
  const group = (label, ...children) => {
    const set = node("fieldset",null,"panel builder-step");
    set.append(node("legend",label),...children);
    return set;
  };
  const grid = (...children) => {
    const box = node("div",null,"member-fields");
    box.append(...children);
    return box;
  };
  const numeric = (key,label,min,max) => control(key,label,{type:"number",min,max});
  const selectedTemplate = () => supported.find(t => `${t.kind}/${t.version}` === draft.selected);
  const initial = selection !== draft.selected || !draft.selected;
  if (!draft.selected && supported.length) draft.selected = `${supported[0].kind}/${supported[0].version}`;
  const workloadInputs = node("fieldset",null,"panel builder-step");
  form.append(workloadInputs);
  const pool = control("pool","Pool",{choices:[]});
  const poolHelp = node("p",null,"subtle");
  poolHelp.setAttribute("role","status");
  const resources = grid(pool,numeric("cpu","CPU (millicores)",1,256000),numeric("ram","Memory (MiB)",16,1048576),
    numeric("disk","Temporary disk (MiB)",1,65536));
  const advanced = node("details");
  advanced.append(node("summary","Parallelism and deadlines"),grid(
    numeric("parallel","Parallel tasks",1,10000),numeric("retries","Retries per task",0,3),
    numeric("timeout","Task limit (seconds)",1,3600),numeric("deadline","Start deadline (seconds)",1,86400)));
  form.append(group("Compute and pool",resources,poolHelp,advanced));
  const timing = control("timing","Schedule",{choices:[["immediate","Run now"],["once","Run later"],["cron","Recurring"]]});
  const timingFields = scheduleTiming.build("builder-",draft.schedule,invalidate,resolveLocalStart);
  form.append(group("When to run",timing,timingFields.element,node("p","Schedules set an eligible start, subject to compatible capacity. Recurring runs skip missed times and do not overlap by default.","subtle")));
  const spending = node("fieldset",null,"panel builder-step");
  form.append(spending);
  const review = node("button","Review submission");
  form.append(review);
  form.onsubmit = async event => {
    event.preventDefault();
    if (pendingSubmission) return;
    review.disabled = true;
    try { await reviewJob(); } catch (error) { message(error.message); } finally { review.disabled = false; }
  };
  const recovery = node("section",null,"panel submission-recovery");
  const recoveryTitle = node("h3","Confirm your submission");
  recoveryTitle.tabIndex = -1;
  const recoveryStatus = node("p");
  recoveryStatus.setAttribute("role","status");
  const recoveryActions = node("div",null,"actions");
  const check = button("Check pool status", () => recoverSubmission(),"primary");
  const retry = button("Resend original request", () => recoverSubmission("retry"));
  const withdraw = button("Withdraw unconfirmed request", () => recoverSubmission("withdraw"));
  recoveryActions.append(check,retry,withdraw);
  const reference = node("details",null,"submission-reference");
  const requestId = node("code");
  reference.append(node("summary","Request reference"),requestId);
  recovery.append(recoveryTitle,recoveryStatus,recoveryActions,reference);
  panel.append(form,summary,reviewPanel);
  const recoveryNotice = node("section",null,"panel submission-recovery");
  const noticeStatus = node("p","The pool’s saved request could not be checked. Verify the connection before submitting.");
  noticeStatus.setAttribute("role","status");
  recoveryNotice.append(noticeStatus,button("Check saved request",() => syncPendingSubmission()));
  const refusal = node("section",null,"panel submission-rejection");
  const refusalTitle = node("h3","Submission declined");
  refusalTitle.tabIndex = -1;
  const refusalStatus = node("p");
  refusalStatus.setAttribute("role","status");
  refusal.append(refusalTitle,refusalStatus);
  refusal.hidden = true;
  data.replaceChildren(recovery,recoveryNotice,refusal,panel);
  renderPendingSubmission = (update,focus) => { if (view === current) showRecovery(update,focus); };
  showRecovery();

  function showRecovery(update, focus = false) {
    const resolving = Boolean(pendingSubmission);
    recovery.hidden = !resolving;
    panel.hidden = Boolean(pendingSubmission?.restored);
    recoveryNotice.hidden = resolving || !pendingLookupError;
    form.inert = summary.inert = reviewPanel.inert = resolving;
    el("member-title").textContent = resolving ? "Resolve submission" : "Create a job";
    if (!resolving) return;
    requestId.textContent = pendingSubmission.key;
    retry.hidden = !pendingSubmission.payload;
    recovery.setAttribute("aria-busy",String(Boolean(pendingSubmission.sending)));
    check.disabled = retry.disabled = withdraw.disabled = Boolean(pendingSubmission.sending);
    recoveryStatus.textContent = update ?? "We haven’t confirmed whether the pool accepted this request. Check before editing or submitting another job.";
    if (focus && recovery.isConnected) recoveryTitle.focus();
  }

  function preserveTerminalLink(entry, result, destination) {
    if (submissionAccount !== entry.account) return;
    const schedule = destination[0] === "schedules";
    message(result);
    el("member-feedback").append(" ",button(schedule ? "View schedule" : "View job", () => navigate(...destination)));
  }

  async function acknowledgeSubmission(entry) {
    await request("/console/submission-recovery/" + entry.key + "/acknowledge",{method:"POST"});
    if (entry.legacyStorage) {
      try {
        sessionStorage.removeItem(entry.legacyStorage);
        if (entry.storeKey) sessionStorage.removeItem(entry.storeKey);
      } catch { /* Browser storage is optional. */ }
    }
    if (pendingSubmission === entry) setPendingSubmission(null);
  }

  async function finishSubmission(result, entry) {
    if (result.state === "rejected") {
      if (typeof result.message !== "string" || !result.message.trim()) throw Error("The pool returned an invalid rejection receipt.");
      entry.payload = undefined;
      const detail = result.message.slice(0, 300);
      try {
        await acknowledgeSubmission(entry);
      } catch {
        throw Error(detail + " Check pool status again to clear this request.");
      }
      if (entry.account !== submissionAccount) return;
      if (current !== view) {
        message(detail);
        return;
      }
      invalidate();
      refusalStatus.textContent = detail;
      refusal.hidden = false;
      refusalTitle.focus();
      return;
    }
    const job = isId(result.job), schedule = isId(result.schedule);
    if (job === schedule) throw Error("The pool did not return one job or schedule ID.");
    if (pendingSubmission !== entry) return;
    const destination = schedule ? ["schedules", result.schedule] : ["jobs", result.job];
    const text = schedule ? "Schedule saved." : "Job submitted.";
    entry.payload = undefined;
    try {
      await acknowledgeSubmission(entry);
    } catch {
      preserveTerminalLink(entry,text,destination);
      throw Error("The pool accepted this request. Check pool status again to clear its saved reference.");
    }
    if (submissionAccount !== entry.account) return;
    if (current !== view) {
      preserveTerminalLink(entry,text,destination);
      return;
    }
    navigate(...destination);
    message(text);
  }

  async function sendSubmission(entry) {
    if (entry.sending) return;
    entry.sending = true;
    const path = entry.scheduled ? "/v1/schedules" : "/v1/jobs";
    const options = {method:"POST",body:entry.payload,key:entry.key};
    renderPendingSubmission("Saving your request with the pool…");
    try {
      const prepared = await request(path,{...options,submissionPhase:"prepare"});
      if (pendingSubmission !== entry) return;
      if (!prepared.prepared) {
        await finishSubmission(prepared,entry);
        return;
      }
      renderPendingSubmission("Sending your submission to the pool…");
      const result = await request(path,{...options,submissionPhase:"commit"});
      await finishSubmission(result,entry);
    } catch (error) {
      if (pendingSubmission !== entry) return;
      entry.sending = false;
      if (error.code === "submission_recovery_conflict") {
        await syncPendingSubmission(true);
        if (pendingSubmission !== entry) {
          renderPendingSubmission("Another tab already saved a request. Resolve it before submitting this draft.",true);
          return;
        }
      }
      const detail = entry.payload ? "We couldn’t confirm this submission. " + error.message : error.message;
      renderPendingSubmission(detail, true);
    }
  }

  async function recoverSubmission(action) {
    const entry = pendingSubmission;
    if (!entry || entry.sending) return;
    if (action === "retry") {
      if (entry.payload) await sendSubmission(entry);
      return;
    }
    if (action === "withdraw" && !window.confirm("Withdraw this request if it hasn’t been accepted? If it has, you’ll open the existing job or schedule.")) return;
    entry.sending = true;
    showRecovery(action === "withdraw" ? "Withdrawing the unconfirmed request…" : "Checking pool status…");
    let update;
    try {
      const path = "/v1/submissions/" + entry.key;
      const receipt = await (action === "withdraw" ? request(path + "/withdraw",{method:"POST"}) : request(path));
      if (pendingSubmission !== entry) return;
      if (["accepted","rejected"].includes(receipt.state)) await finishSubmission(receipt,entry);
      else if (receipt.state === "withdrawn") {
        entry.payload = undefined;
        try {
          await acknowledgeSubmission(entry);
        } catch {
          throw Error("The pool withdrew this request. Check pool status again to clear its saved reference.");
        }
        if (current === view) {
          message("Request withdrawn. You can edit and submit again.");
          review.focus();
        }
      } else if (receipt.state === "unconfirmed") {
        update = entry.payload
          ? "The pool has no committed result yet. Check again, resend the same request, or withdraw it to edit your draft."
          : "The pool has no committed result yet. Check again or withdraw the original request before submitting a new one.";
      } else throw Error("The pool returned an unknown submission status.");
    } catch (error) {
      update = error.message;
    } finally {
      entry.sending = false;
      if (pendingSubmission === entry) renderPendingSubmission(update);
    }
  }
  if (!account.pools.length) message("Ask your operator to grant access to a compute pool before submitting.");
  if (!supported.length) message("No supported CPU workload is currently approved for the web builder.");
  controls.timing.onchange = () => timingFields.setKind(draft.timing);
  function updatePools() {
    const own = draft.asset === "owner";
    const names = account.pool_access
      ? account.pool_access.filter(pool => own ? pool.own_machines : pool.membership).map(pool => pool.name)
      : account.pools;
    if (!names.includes(draft.pool)) draft.pool = names.length === 1 ? names[0] : "";
    controls.pool.replaceChildren(new Option("Choose a pool",""),...names.map(name => new Option(name,name)));
    controls.pool.value = draft.pool;
    poolHelp.textContent = names.length ? "Review the job to check recent provider reports for this pool."
      : own ? "Your machines have yet to report a pool for no-charge jobs. Check machine sharing or choose another payment method."
      : "Your account has no listed pool memberships. Ask your pool operator for access.";
  }
  const pricing = mountSpendingLimits(spending,{
    initial:{asset:draft.asset,rate:draft.rate,budget:draft.budget}, labels:{contribution:assets.contribution},
    change(next) {
      const assetChanged = next.asset !== draft.asset;
      Object.assign(draft,next);
      if (assetChanged) updatePools();
      invalidate();
    },
  });
  controls.timing.onchange();
  updatePools();
  applyLimits(initial);
  limitParallelism();
  redraw();
  review.disabled = !supported.length || !account.pools.length;
  const editor = mountWorkloadInputs(workloadInputs,{
    templates:supported.map(t => ({...t,title:kind(t.kind)})),
    selected:draft.selected,
    label:draft.label ?? "",
    inputs:account.inputs,
    tasks:draft.hashes.map((hash,index) => ({hash,compression:String(draft.compression?.[index] ?? 5)})),
    loadInputs:async signal => (await request("/console/workspace",{signal})).inputs,
    openSetup:el("desktop").hidden ? undefined : () => navigate("settings"),
    changeTemplate(id) {
      draft.selected = id;
      applyLimits(true);
      invalidate();
    },
    changeLabel(label) {
      draft.label = label;
      invalidate();
    },
    changeTasks(rows) {
      draft.hashes = rows.map(row => row.hash.trim());
      draft.compression = rows.map(row => row.compression === "" ? null : Number(row.compression));
      limitParallelism();
      invalidate();
    },
  });
  unmountMemberPanel = () => { editor.unmount(); pricing.unmount(); };

  function applyLimits(reset) {
    const template = selectedTemplate();
    if (!template) return;
    for (const [key, max] of [["cpu",template.max.cpu_millis],["ram",template.max.ram_mib],["disk",template.max.scratch_mib],["timeout",template.timeout_s]]) {
      controls[key].max = max;
      if (reset) draft[key] = Math.min(draft[key],max);
      controls[key].value = draft[key];
    }
  }
  function limitParallelism() {
    controls.parallel.max = draft.hashes.length;
    if (draft.parallel > draft.hashes.length) controls.parallel.value = draft.parallel = draft.hashes.length;
  }
  function redraw() {
    const template=selectedTemplate();
    notes.replaceChildren(fields([
      ...((draft.label ?? "").trim() ? [["Job name",(draft.label ?? "").trim()]] : []),
      ["Inputs",`${draft.hashes.filter(sha => inputFingerprint.test(sha)).length} of ${draft.hashes.length} selected`],
      ["Workload",template ? kind(template.kind)+" · v"+template.version : "Choose a workload"],
      ["Tasks",draft.hashes.length+" · "+draft.parallel+" in parallel"],["Pool",draft.pool || "Choose a pool"],
      ["Per task",`${draft.cpu} millicores · ${draft.ram} MiB RAM · ${draft.disk} MiB disk`],
      ["Timing",controls.timing.selectedOptions[0].label],["Billing basis",draft.asset==="owner" ? "No charge" :
        draft.asset === "contribution" ? "Measured CPU time · 1 credit minimum per job" : "Measured CPU time"],
    ]));
  }
  let revision = 0;
  function invalidate() {
    revision++;
    pricing.clearIssue();
    redraw();
    estimate.replaceChildren();
    reviewPanel.hidden=true;
    submit.hidden=true;
    message("");
  }
  let reviewed;
  async function reviewJob() {
    const label = (draft.label ?? "").trim();
    const template=selectedTemplate();
    if (!template || !draft.pool) throw Error("Choose an approved workload and an eligible pool.");
    const missing = draft.hashes.findIndex(sha => !inputFingerprint.test(sha));
    if (missing >= 0) {
      editor.focusInput(missing);
      throw Error(`Choose a registered input or enter its full SHA-256 fingerprint for task ${missing+1}.`);
    }
    const own = draft.asset === "owner";
    const {rate,budget} = pricing.read();
    const formRevision = revision;
    const timing = await timingFields.read();
    if (current !== view || revision !== formRevision) return;
    const job={version:1,confidentiality:"recipient-encrypted",template:template.kind,template_version:template.version,
      tasks:draft.hashes.map((input_sha256,index) => ({input_sha256,parameters:{kind:template.kind,
        ...(template.kind==="wav-flac" ? {compression:draft.compression?.[index] ?? 5} : {})}})),
      concurrency:draft.parallel,retries:draft.retries,timeout_s:draft.timeout,max_start_delay_s:draft.deadline,
      resources:{cpu_millis:draft.cpu,ram_mib:draft.ram,scratch_mib:draft.disk,gpus:0},
      pool:draft.pool,isolation:"runsc-cpu-v1",quote:{asset:draft.asset,meter:own?"cpu-v1":draft.asset==="contribution"?"cpu-v3":"cpu-v2",cpu_rate:Number(rate),gpu_rate:0,budget:budget <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(budget) : budget},
      max_output_bytes:template.output_bytes};
    const [quote,dates]=await Promise.all([request("/v1/quote",{method:"POST",body:job}),
      timing.kind==="immediate" ? [] : request("/console/schedule-preview",{method:"POST",body:timing})]);
    if (current!==view || revision!==formRevision) return;
    if (timing.kind!=="immediate" && !dates.length) throw Error("Choose a future eligible time.");
    const maximum = quote.maximum_per_attempt_base_units ?? quote.maximum_per_attempt;
    const isSchedule = timing.kind !== "immediate";
    reviewTitle.textContent = isSchedule ? "Review scheduled run" : "Review job submission";
    const amounts = own
      ? [["Maximum per attempt",amountLabel(0,"owner")]]
      : [
          ["Maximum per attempt",amountLabel(maximum,job.quote.asset)],
          ...(quote.maximum_per_run_base_units != null && job.tasks.length > 1
            ? [["Maximum for one attempt per task",amountLabel(quote.maximum_per_run_base_units,job.quote.asset)]] : []),
          [isSchedule ? "Cap per scheduled run" : "Cap across attempts",amountLabel(quote.budget_base_units ?? budget,job.quote.asset)],
          ["Maximum CPU rate",amountLabel(rate,job.quote.asset," per CPU-second")],
        ];
    estimate.replaceChildren(
      ...(label ? [node("p",label,"review-job-name")] : []),
      node("p", `${job.tasks.length} ${job.tasks.length === 1 ? "task" : "tasks"} · Pool ${job.pool}`, "subtle"),
      quoteMetrics(amounts),
      node("p", own ? "Capacity is checked at dispatch." : job.quote.meter === "cpu-v3"
        ? "Measured aggregate CPU time with a 1 credit minimum per run, split across tasks. Only accepted results are charged."
        : "Billed by measured aggregate CPU time. Capacity is checked at dispatch.", "subtle"),
    );
    reviewPanel.hidden = false;
    editReviewedJob.hidden = own;
    const funding = quoteFundingPanel(quote,job.quote.asset);
    if (funding) estimate.append(funding);
    const profileUnavailable = quote.dispatch_profile_qualified === false;
    if (profileUnavailable) estimate.append(node("p","This pool has no qualified runtime for this workload. Choose a different workload or contact the operator."));
    if (profileUnavailable || quote.funding_blockers?.includes("dispatch_funding_unavailable")) {
      reviewPanel.scrollIntoView({block:"start"});
      reviewTitle.focus({preventScroll:true});
      return;
    }
    if (quote.affordable_first_attempt === false) {
      if ((typeof maximum === "string" || Number.isSafeInteger(maximum)) && budget < BigInt(maximum)) {
        pricing.rejectBudget(`Raise the cap to at least ${units(maximum,job.quote.asset)} for the first attempt.`);
      }
      if (!funding) {
        const available = quote.available_wallet_base_units ?? quote.available_wallet;
        if (available != null) estimate.append(node("p",`Available balance: ${units(available,job.quote.asset)}.`));
        estimate.append(button("View balances",() => navigate("billing")));
      }
      if (timing.kind === "immediate") {
        reviewPanel.scrollIntoView({block:"start"});
        reviewTitle.focus({preventScroll:true});
        throw Error(funding ? "The account cannot cover the first attempt at this check."
          : "The available balance cannot cover the first attempt. Add funds or choose another payment method.");
      }
      estimate.append(node("p","You can still save this schedule.","subtle"));
    }
    reviewed={job,timing,label};
    const fit = quote.pool_fit;
    const fitLabels = {
      reported_match:"A recent provider report matches this workload. The coordinator checks capacity and payment again at dispatch.",
      owned_runtime_unavailable:ownedRuntimeUnavailableMessage,
      no_recent_report:"No recent provider report matches this pool and payment method. Check that a provider is sharing this pool, or choose another pool.",
      no_policy_match:"Recent providers in this pool did not match this draft. Check the workload, resource limits, timing, and rate.",
      sample_inconclusive:"Pool compatibility could not be confirmed from the available reports.",
    };
    if (Object.hasOwn(fitLabels,fit?.status)) {
      const check = node("div",null,"builder-pool-fit");
      check.append(node("strong",`Pool check · ${job.pool}`),node("p",fitLabels[fit.status]),node("small",`Checked ${time(fit.sampled_at)}`,"subtle"));
      estimate.append(check);
    }
    if (dates.length) estimate.append(scheduleDates(dates,timing));
    submit.textContent=timing.kind==="immediate" ? "Submit job" : "Save schedule";
    submit.hidden=false;
    reviewPanel.scrollIntoView({block:"start"});
    reviewTitle.focus({preventScroll:true});
  }
  async function submitJob() {
    if (pendingSubmission || !reviewed || submit.hidden) return;
    const {job,timing,label}=reviewed;
    const scheduled=timing.kind!=="immediate";
    const definition=scheduled ? {job,timing} : job;
    const payload=label ? {definition,label} : definition;
    if (current !== view) return;
    refusal.hidden = true;
    const entry = {key:crypto.randomUUID(),scheduled,payload,account:submissionAccount};
    setPendingSubmission(entry);
    await sendSubmission(entry);
  }
}
document.addEventListener("pool-session",event => {
  setupState = event.detail.setup ?? {};
  const wasActive = active;
  active=event.detail.scope==="consumer";
  restoreSubmissionAccount(active ? event.detail.account : undefined);
  if (active) void syncPendingSubmission();
  root.hidden=!active;
  if (active) {
    // A verified overview establishes contact even on direct Settings links.
    health(true);
    document.querySelector(".product-label").textContent = "Customer workspace";
    document.body.classList.add("member-mode");
    if (wasActive && page === "new") return;
    navigate(...urlPage(),false,false);
  } else {
    ++view;
    clearTimeout(timer);
    stopDetailMonitor();
    closeMemberPanel();
    poolMachineDirectory.unmount(data.querySelector(".machine-directory-content"));
    el("member-settings").hidden=false;
    document.querySelector(".product-label").textContent = "Pool administration";
    document.body.classList.remove("member-mode");
  }
});
document.addEventListener("pool-signed-out",() => {
  setupState = {};
  active=false;
  root.hidden=true;
  document.body.classList.remove("member-mode");
  document.querySelector(".product-label").textContent = document.querySelector("#signin")?.classList.contains("admin-entry") ? "Administration" : "Sign in";
  ++view;
  closeMemberPanel();
  poolMachineDirectory.unmount(data.querySelector(".machine-directory-content"));
  data.replaceChildren();
    message("");
  draft=makeDraft();
  restoreSubmissionAccount(undefined);
  renderPendingSubmission = () => {};
  jobPages=[null];
  jobFilters={search:"",state:"",sort:"desc"};
  lastSuccess=null;
  clearTimeout(timer);
  stopDetailMonitor();
});
window.onpopstate=()=>navigate(...urlPage(),false);
document.addEventListener("visibilitychange",() => {
  refreshTimer();
  detailMonitor?.visibility();
  if (!document.hidden && active) void syncPendingSubmission();
});
window.addEventListener("focus", () => {
  if (active) void syncPendingSubmission();
});
})();
