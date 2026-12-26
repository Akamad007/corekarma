"use strict";
const byId = id => document.getElementById(id);
const adminEntry = ["/admin","/admin/"].includes(globalThis.location?.pathname);
if (adminEntry) {
  document.title = "Administration | CoreKarma Hub";
  byId("console-label").textContent = "Administration";
  byId("console-intro").hidden = true;
  byId("signin").className = "admin-entry";
  byId("auth-loading").textContent = "Checking administrator access…";
  byId("auth-reload").href = "/admin";
}
let expiryTimer, generation = 0;
let recordsGeneration = 0, nextRecord = null, recordPages = [null];
let recordFilters = {};
let detailTrigger, inspectedMachine;
let investigationGeneration = 0;
let adminPage = adminEntry && location.hash === "#database" ? "database" : "customers";
let auditGeneration = 0;
let catalogGeneration = 0;
let catalogDraft = null;
let consoleSession = null;
let checkingSession = null;
let authState = {admin:adminEntry, signup:false, feedback:"", handoff:"", reset:0};
let authMount;
let renderSignIn;

function updateSignIn(changes) {
  authState = {...authState, ...changes};
  if (byId("signin").hidden) return;
  if (renderSignIn) {
    renderSignIn(authState);
    return;
  }
  authMount ??= import("/server-signin.js").then(({mountSignIn}) => {
    renderSignIn = mountSignIn(byId("auth-root"), {authenticate, openSession: openCurrentSession});
    if (!byId("signin").hidden) renderSignIn(authState);
  }).catch(() => {
    authMount = null;
    byId("auth-loading").textContent = "The sign-in form could not load.";
    byId("auth-reload").hidden = false;
  });
}
const sessionEvents = typeof BroadcastChannel === "function"
  ? new BroadcastChannel("compute-pool-console-session") : null;

function signedOut(message = "", changed = false) {
  closeDatabase();
  setBrowserSessions(null);
  closeTour(false);
  consoleSession?.requests.abort();
  consoleSession = null;
  closeCustomerActivity();
  closeCatalogDetail(true);
  closeRecordDetail();
  closeInvitations();
  generation++;
  recordsGeneration++;
  adminPage = adminEntry && !changed && location.hash === "#database" ? "database" : "customers";
  byId("record-kind").replaceChildren();
  clearTimeout(expiryTimer);
  for (const id of ["identity","jobs","nodes","wallets","records","capacity-totals","capacity-sample","capacity-reservations","customer-summary","record-count"]) byId(id).replaceChildren();
  byId("fleet-query").value = "";
  byId("workspace").hidden = true;
  byId("session-actions").hidden = true;
  document.dispatchEvent(new Event("pool-signed-out"));
  byId("administration").hidden = true;
  setClientTokenPanel(false);
  byId("signin").hidden = false;
  byId("feedback").textContent = "";
  updateSignIn({feedback:changed ? "" : message, handoff:changed ? message : "", reset:authState.reset + 1});
  if (changed) {
    const url = new URL(location.href);
    url.search = "";
    url.hash = "";
    history.replaceState(null,"",url);
    window.scrollTo(0,0);
  }
}
async function consoleFetch(path, options, unbound = false) {
  if (unbound) return fetch(path, options);
  const context = consoleSession;
  const interrupted = () => new DOMException("Sign in to continue.", "AbortError");
  if (!context) throw interrupted();
  const headers = new Headers(options.headers);
  headers.set("X-Compute-Session-View", context.view);
  const signal = options.signal
    ? AbortSignal.any([context.requests.signal, options.signal])
    : context.requests.signal;
  const response = await fetch(path, {...options, headers, signal});
  if (context !== consoleSession) throw interrupted();
  const changed = response.status === 409
    && (await response.clone().json().catch(() => null))?.code === "console_session_changed";
  if (context !== consoleSession) throw interrupted();
  if (changed || response.status === 401) {
    signedOut(changed
      ? "Your sign-in changed. This tab’s unsaved work was cleared. Open the current session to continue."
      : "This tab is signed out. Sign in again.", changed);
    throw interrupted();
  }
  return response;
}

async function request(path, method = "GET", token, data, unbound = false) {
  const headers = {"X-Compute-Console":"1"};
  if (token) headers.Authorization = "Bearer " + token;
  if (data) headers["Content-Type"] = "application/json";
  const signal = unbound ? AbortSignal.timeout(15_000) : undefined;
  return consoleFetch(path, {method, headers, signal, body:data instanceof File ? data : data && JSON.stringify(data), credentials:"same-origin", cache:"no-store", redirect:"error"}, unbound);
}
function table(id, columns, rows, empty) {
  const box = byId(id);
  box.replaceChildren();
  box.removeAttribute("tabindex");
  box.removeAttribute("role");
  box.removeAttribute("aria-label");
  if (!rows.length) { box.textContent = empty; return; }
  const t = document.createElement("table");
  const heading = t.createTHead().insertRow();
  for (const name of columns) {
    const cell = document.createElement("th"); cell.scope = "col"; cell.textContent = name; heading.append(cell);
  }
  const body = t.createTBody();
  for (const row of rows) {
    const tr = body.insertRow();
    for (const value of row) {
      const cell = tr.insertCell();
      if (value instanceof Node) cell.append(value);
      else cell.textContent = value ?? "Unavailable";
    }
  }
  box.append(t);
  box.tabIndex = 0;
  box.setAttribute("role", "region");
  box.setAttribute("aria-label", (box === byId("records") ? byId("record-title").textContent : columns[0]) + " table");
}
async function refresh() {
  const current = ++generation;
  const response = await request("/console/overview", "GET", null, null, !consoleSession);
  if (current !== generation) return;
  if (response.status === 401 || response.status === 403) { signedOut(); return; }
  if (!response.ok) throw Error("The console could not load the account.");
  const v = await response.json();
  if (current !== generation) return;
  if (!/^[a-f0-9]{64}$/.test(v.session_view)) throw Error("The console could not confirm your sign-in.");
  if (adminEntry && (v.scope !== "admin" || v.admin_database !== true)) {
    signedOut();
    return;
  }
  consoleSession ??= {view:v.session_view,requests:new AbortController(),scope:v.scope, database:adminEntry};
  byId("identity").textContent = ({admin:"Pool administrator",audit:"Pool auditor",consumer:"Account"}[v.scope]) + " · " + (v.account_name || v.account);
  const isAdmin = v.scope === "admin";
  byId("signin").hidden = true;
  renderSignIn?.(null);
  byId("workspace").hidden = false;
  byId("session-actions").hidden = false;
  setBrowserSessions(v);
  byId("feedback").textContent = "";
  byId("customer-overview").hidden = isAdmin;
  byId("administration").hidden = !isAdmin;
  byId("desktop").hidden = v.scope !== "consumer" || !v.can_issue_client_token;
  if (byId("desktop").hidden) setClientTokenPanel(false);
  if (isAdmin) {
    byId("admin-database-login").hidden = adminEntry;
    byId("database-nav").hidden = !adminEntry;
    renderCustomerSummary(v.customers);
    if (adminPage === "database" && databaseView) databaseView.refresh();
    else if (byId("record-kind").options.length) await loadRecords(undefined, {preserveFleet:true});
    else showAdminPage(adminPage);
  } else {
    byId("audit-provider-overview").hidden = v.scope !== "audit";
    if (v.scope === "audit") {
      table("nodes", ["Machine", "Last check-in", "Admission"],
        v.nodes.map(n => [n.label || n.id, formatDate(n.last_seen) ?? "Never", n.revoked ? "Revoked" : n.draining ? "Draining" : "Enabled"]),
        "No machines registered.");
    }
    table("jobs", ["Job", "Workload", "Created", "Cancellation"],
      v.jobs.map(j => [j.id, j.template, j.created, j.cancelled ? "Requested" : "None"]), "No jobs recorded.");
    table("wallets", ["Asset", "Balance (base units)", "Held (base units)"],
      v.wallets.map(w => [w.asset, w.balance, w.held]), "No balances recorded.");
  }
  if (current !== generation) return;
  const setup = v.scope === "consumer" ? {
    has_peer:v.has_peer, has_inputs:v.has_inputs,
    hasNode:v.has_node,
    contribution_credits:v.contribution_credits,
    registration_bonus_status:v.registration_bonus_status,
    canIssueToken:v.can_issue_client_token,
  } : undefined;
  document.dispatchEvent(new CustomEvent("pool-session", {detail:{scope:v.scope, account:v.account, setup}}));
  clearTimeout(expiryTimer);
  expiryTimer = setTimeout(()=>signedOut("Your session expired. Sign in again."),Math.max(0,Date.parse(v.expires)-Date.now()));
}
function showError(e) {
  if (e.name === "AbortError") return;
  const disconnected = e instanceof TypeError || e.name === "TimeoutError";
  const feedback = disconnected ? "The pool could not be reached. Try again." : e.message;
  if (byId("signin").hidden) byId("feedback").textContent = feedback;
  else updateSignIn({feedback});
}
function checkConsoleSession() {
  if (!consoleSession || document.hidden) return;
  const context = consoleSession;
  if (checkingSession?.context === context) {
    checkingSession.again = true;
    return;
  }
  const check = {context,again:false};
  checkingSession = check;
  void request("/console/session").catch(() => {
    // Network failures leave the workspace in place. Each action still checks the session.
  }).finally(() => {
    if (checkingSession === check) checkingSession = null;
    if (consoleSession === context && check.again) checkConsoleSession();
  });
}

sessionEvents?.addEventListener("message", checkConsoleSession);
document.addEventListener("visibilitychange", checkConsoleSession);
window.addEventListener("focus", checkConsoleSession);
window.addEventListener("pageshow", checkConsoleSession);
let tourVersion = 0;
let unmountTour;
function closeTour(restore = true) {
  tourVersion++;
  unmountTour?.();
  unmountTour = null;
  byId("workspace-tour").hidden = true;
  byId("show-tour").setAttribute("aria-expanded","false");
  if (restore) byId("show-tour").focus();
}
async function openTour() {
  const session = consoleSession;
  if (!session) return;
  closeTour(false);
  const version = tourVersion;
  const {mountTour} = await import("/server-signin.js");
  if (session !== consoleSession || version !== tourVersion) return;
  const host = byId("workspace-tour");
  host.hidden = false;
  byId("show-tour").setAttribute("aria-expanded","true");
  unmountTour = mountTour(host, {
    scope:session.scope, canIssueToken:!byId("desktop").hidden, database:session.database,
    close:() => closeTour(),
    open:page => {
      closeTour(false);
      if (session.scope === "admin") openAdminPage(page);
      else if (session.scope === "consumer") {
        const link = page === "new" ? byId("member-create-job")
          : document.querySelector(`#member-navigation [data-page="${page}"]`);
        link?.click();
      } else {
        const target = byId(page);
        target.tabIndex = -1;
        target.focus();
      }
    },
  });
  byId("main-content").focus();
}
function startTour() {
  openTour().catch(() => {
    if (consoleSession) byId("feedback").textContent = "The tour could not load. Select Workspace tour to retry.";
  });
}
byId("show-tour").onclick = () => byId("workspace-tour").hidden ? startTour() : closeTour();

async function openCurrentSession() {
  await refresh();
  if (consoleSession) startTour();
  else updateSignIn({feedback:"This tab is signed out. Sign in again."});
}

async function authenticate(credentials) {
  if (adminEntry && credentials.mode !== "password") throw Error("Administrator password required.");
  let response;
  if (credentials.mode === "token") {
    let token = credentials.token;
    if (credentials.method === "oidc") {
      const exchanged = await request("/v1/oidc/exchange","POST",token,null,true);
      if (!exchanged.ok) throw Error(exchanged.status === 429
        ? "Too many requests. Try again shortly."
        : "The identity provider token was rejected.");
      token = (await exchanged.json()).token;
      if (typeof token !== "string" || !token) throw Error("The identity provider exchange could not be confirmed.");
    }
    response = await request("/console/session","POST",token,null,true);
  } else {
    const {mode, ...data} = credentials;
    const path = {
      password:adminEntry ? "/console/admin/password-session" : "/console/password-session",
      signup:"/console/signup",
      invite:"/console/invitation/accept",
    }[mode];
    response = await request(path,"POST",null,data,true);
  }
  if (!response.ok) throw Error(signInFailure(credentials.mode, response.status));
  sessionEvents?.postMessage("changed");
  await refresh();
  if (consoleSession) startTour();
  else updateSignIn({feedback:"The pool could not confirm your sign-in. Try again."});
}

function signInFailure(mode, status) {
  if (status === 429) return "Too many sign-in requests or active sessions. Wait and try again.";
  if (status >= 500) return "The pool could not process your request. Try again.";
  if (mode === "invite") return "Check the invited username, a current invitation code, and a password of at least 15 characters.";
  if (mode === "signup") {
    if (status === 403) return "Account signup is closed.";
    if (status === 409) return "That username is unavailable.";
    return "Check your username and choose a password of at least 15 characters.";
  }
  return mode === "token" ? "Sign-in failed. Check the credential and its scope." : "Sign-in failed. Check your username and password.";
}

byId("refresh").onclick = ()=>refresh().catch(showError);
byId("logout").onclick = async ()=>{
  try {
    const r=await request("/console/logout","POST");
    if (!r.ok) throw Error("Sign-out was not confirmed. Retry.");
    signedOut("Signed out.");
    sessionEvents?.postMessage("changed");
  } catch(e){showError(e);}
};
refresh().catch(showError);

const recordFields = {
  accounts: ["username", "account", "role", "disabled"],
  jobs: ["job", "template", "task_count", "pending_reason", "created", "cancelled"],
  providers: ["provider", "account", "last_seen", "revoked", "draining"],
  schedules: ["schedule", "workload", "next_at", "paused", "revision"],
  occurrences: ["occurrence", "scheduled_for", "status", "revision"],
  tasks: ["task", "shard", "state", "accepted_attempt"],
  attempts: ["attempt", "provider", "state", "cpu_us", "reconnect_until", "pickup_until"],
  transfers: ["transfer", "kind", "status", "issued", "received", "transferred_bytes"],
  holds: ["attempt", "asset", "maximum", "charged", "state"],
  ledger: ["journal", "asset", "debit", "credit", "amount", "created"],
  audit: ["sequence", "event", "entity", "created", "details"],
  purchases: ["order", "account", "cents", "state", "started"],
  payment_operations: ["operation", "kind", "state", "cents", "retries", "created"],
};
const fieldLabels = {
  job: "Job ID", provider: "Provider ID", account: "Account ID", task: "Task ID",
  attempt: "Attempt ID", transfer: "Transfer ID", schedule: "Schedule ID", occurrence: "Run ID",
  entity: "Affected record ID", sequence: "Event number", template: "Workload", kind: "Type",
  state: "Status", task_count: "Tasks", pending_reason: "Last dispatch finding", cancelled: "Cancel requested",
  cpu_us: "Measured CPU seconds", cents: "Test amount (USD)", maximum: "Reserved (base units)",
  charged: "Charged (base units)", amount: "Amount (base units)", transferred_bytes: "Confirmed bytes",
  reconnect_until: "Reconnect deadline", pickup_until: "Download deadline", next_at: "Next run",
  source_reported: "Sender reported", received: "Receipt recorded", validation_rejected: "Validation rejected",
  issued: "Access granted", resumed_bytes: "Resumed from byte", offer_seen_at: "Last offer",
  reserved: "Reserved by pool", evidence: "Evidence on file", shard: "Task index",
  gpus: "Selected GPUs", cpu_millis: "CPU capacity (millicores)", ram_mib: "Memory (MiB)",
  scratch_mib: "Temporary disk (MiB)", allocated_cpu_millis: "Reserved CPU (millicores)",
  allocated_ram_mib: "Reserved memory (MiB)", allocated_scratch_mib: "Reserved temporary disk (MiB)",
  allocated_gpus: "Reserved GPUs", arch: "CPU architecture", runtime: "Runtime requirement",
};
const dateFields = new Set(["created", "scheduled_for", "started", "started_at", "start_deadline", "last_seen",
  "last_offer", "offer_seen_at", "issued", "received", "source_reported", "validation_rejected", "next_at",
  "lease_expires", "reconnect_until", "pickup_until"]);
function readableCode(value) {
  const words = value.replaceAll("_", " ");
  return words ? words[0].toUpperCase() + words.slice(1) : "";
}
const workloadNames = new Map([
  ["line-stats", "Text statistics"], ["wav-flac", "WAV to FLAC conversion"],
  ["vector-add", "GPU vector addition"], ["embeddings", "GPU text embeddings"],
]);
const workloadName = kind => workloadNames.get(kind) ?? kind;
const recordLabel = field => fieldLabels[field] ?? readableCode(field);
const stateLabels = new Map([
  ["leased", "Assigned to provider"], ["started", "Running"], ["awaiting_delivery", "Awaiting download"],
  ["accepted", "Result verified"], ["cancel_requested", "Cancellation requested"],
  ["termination_unconfirmed", "Waiting for stop confirmation"], ["completed_uncollected", "Download window closed"],
  ["terminated", "Stopped"], ["cancelled", "Canceled"],
  ["requires_reconciliation", "Needs reconciliation"],
  ["encrypted_result", "Encrypted result"], ["input", "Job input"],
]);
const formatDate = value => value ? new Date(value).toLocaleString() : null;
const transferStatus = row => row.validation_rejected ? "Validation rejected" :
  row.received ? "Receipt recorded" : row.source_reported ? "Sender reported" : "Awaiting receipt";

function recordValue(field, value) {
  if (value == null) return null;
  if (dateFields.has(field)) return formatDate(value);
  if (field === "cpu_us") return (Number(value) / 1e6).toFixed(6);
  if (field === "template" || field === "workload") return workloadName(value);
  if (field === "cents") return (value / 100).toLocaleString(undefined, {style:"currency",currency:"USD"});
  if (typeof value === "string" && ["state", "status", "kind"].includes(field)) return stateLabels.get(value) ?? readableCode(value);
  if (typeof value === "boolean") return value ? "Yes" : "No";
  if (typeof value === "object") return JSON.stringify(value, null, 2);
  return value;
}

const adminViews = {
  database: {title:"Database", description:"Inspect PostgreSQL records and manage pool membership and admission limits.", kinds:{}},
  invitations: {title:"Invitations",description:"Issue and revoke one-time customer invitation codes.",kinds:{invitations:"Invitation history"}},
  customers: {title:"Customers", description:"Manage account access and review each customer's contribution and usage.", kinds:{accounts:"Customer accounts"}},
  capacity: {title:"Fleet", description:"See which machines are connected, offering compute, or holding reservations.", kinds:{providers:"Machines"}},
  catalog: {title:"Workloads", description:"Review approved workload versions and verify publisher evidence.", kinds:{catalog:"Workload versions"}},
  jobs: {title:"Jobs and schedules", description:"Follow jobs through their tasks, attempts and scheduled runs.", kinds:{jobs:"Job history", schedules:"Schedules", occurrences:"Scheduled runs", tasks:"Tasks", attempts:"Attempts"}},
  transfers: {title:"Peer transfers", description:"Check when access was granted, whether the sender reported a transfer, and whether the recipient confirmed it.", kinds:{transfers:"Transfer history"}},
  audit: {title:"Audit log", description:"Look up events by sequence or by the affected record ID.", kinds:{audit:"Activity log"}},
  billing: {title:"Billing", description:"Review reservations, ledger entries and test payment reconciliation.", kinds:{holds:"Spending holds", ledger:"Ledger", purchases:"Test purchases", payment_operations:"Test payment operations"}},
};
const adminLinks = document.querySelectorAll("[data-admin-page]");
const closeAdminNavigation = bindNavigation("admin-navigation");
const cores = millicores => (millicores / 1000).toLocaleString(undefined, {maximumFractionDigits: 3});
const uuidPattern = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i;

let databaseView;
function closeDatabase() {
  databaseView?.close();
  databaseView = null;
  byId("admin-database").hidden = true;
}
async function openDatabase() {
  const current = ++recordsGeneration;
  const host = byId("admin-database");
  host.hidden = false;
  host.textContent = "Opening database…";
  try {
    const {mountDatabase} = await import("/server-signin.js");
    if (current !== recordsGeneration || !consoleSession?.database) return;
    host.replaceChildren();
    databaseView = mountDatabase(host, {request, navigate:openAdminPage, history:table => {
      showAdminPage("audit","audit",{database_table:table, context:"Table history · " + table});
      byId("page-title").focus();
    }});
  } catch {
    if (current === recordsGeneration) host.textContent = "Could not open the database. Choose Refresh data to retry.";
  }
}
function showAdminPage(page, kind, filters = {}) {
  if (page === "database" && !consoleSession?.database) return;
  if (adminEntry && (page === "database" || location.hash === "#database")) {
    history.replaceState(null,"",location.pathname + (page === "database" ? "#database" : ""));
  }
  closeDatabase();
  if (page !== adminPage) byId("feedback").textContent = "";
  closeCustomerActivity();
  closeCatalogDetail(true);
  closeRecordDetail();
  adminPage = page;
  const {title, description, kinds} = adminViews[page];
  const picker = byId("record-kind");
  picker.replaceChildren(...Object.entries(kinds).map(([value, name]) => new Option(name, value)));
  if (kind) picker.value = kind;
  byId("page-title").textContent = title;
  byId("section-description").textContent = description;
  byId("open-invitations").hidden = page !== "customers";
  byId("record-controls").hidden = picker.options.length === 1;
  byId("capacity-summary").hidden = true;
  byId("operator-guide").hidden = page !== "customers";
  byId("customer-summary").hidden = page !== "customers" || !byId("customer-summary").childElementCount;
  byId("catalog-upload").hidden = page !== "catalog";
  byId("admin-invitations").hidden = page !== "invitations";
  byId("admin-record-panel").hidden = page === "invitations" || page === "database";
  closeInvitations();
  byId("record-query").value = "";
  byId("record-role").value = "";
  byId("record-access").value = "";
  for (const button of adminLinks) {
    if (button.dataset.adminPage === page) button.setAttribute("aria-current", "page");
    else button.removeAttribute("aria-current");
  }
  return page === "database" ? openDatabase() : selectRecordKind(filters);
}

function selectRecordKind(filters = {}) {
  const kind = byId("record-kind").value;
  byId("record-title").textContent = adminViews[adminPage].kinds[kind];
  byId("record-search").hidden = ["capacity", "catalog", "invitations"].includes(adminPage);
  const customers = kind === "accounts";
  byId("record-query-label").textContent = customers ? "Find customer" : "Find record";
  byId("record-query").placeholder = customers ? "Username or account ID" : kind === "audit" ? "Entity ID or sequence" : "Record ID";
  for (const id of ["role-filter", "record-role", "access-filter", "record-access"]) byId(id).hidden = !customers;
  recordFilters = filters;
  byId("fleet-controls").hidden = adminPage !== "capacity";
  byId("fleet-search").hidden = adminPage !== "capacity";
  byId("fleet-state").value = filters.state ?? "";
  byId("fleet-query").value = filters.q ?? "";
  byId("record-context").hidden = !filters.context;
  byId("record-context-label").textContent = filters.context ?? "";
  byId("return-to-customer").hidden = adminPage !== "capacity" || !filters.account;
  byId("records").classList.toggle("fleet-records",adminPage === "capacity");
  byId("records").classList.toggle("stacked-table",adminPage === "capacity" || kind === "audit");
  byId("records").classList.toggle("history-records", kind === "audit");
  recordPages = [null];
  return loadRecords().catch(showError);
}
function openAdminPage(page) {
  closeAdminNavigation();
  showAdminPage(page);
  byId("page-title").focus();
}
for (const button of adminLinks) button.onclick = () => openAdminPage(button.dataset.adminPage);
byId("open-invitations").onclick = () => openAdminPage("invitations");
byId("guide-capacity").onclick = () => openAdminPage("capacity");
byId("guide-workloads").onclick = () => openAdminPage("catalog");
byId("record-kind").onchange = () => {
  closeRecordDetail();
  byId("record-query").value = "";
  selectRecordKind();
};
byId("record-search").onsubmit = event => {
  event.preventDefault();
  const kind = byId("record-kind").value;
  const value = byId("record-query").value.trim();
  const related = recordFilters.related;
  const context = recordFilters.context;
  const filters = {related, context, reservation_provider:recordFilters.reservation_provider, database_table:recordFilters.database_table};
  if (value) {
    if (uuidPattern.test(value)) filters[kind === "audit" ? "related" : "id"] = value;
    else if (kind === "accounts") filters.name = value;
    else if (kind === "audit" && /^\d{1,19}$/.test(value) && BigInt(value) <= 9223372036854775807n) filters.sequence = value;
    else { showError(Error("Enter a complete record ID" + (kind === "audit" ? " or event sequence." : "."))); return; }
  }
  if (kind === "accounts") {
    filters.role = byId("record-role").value;
    filters.disabled = byId("record-access").value;
  }
  closeRecordDetail();
  closeCustomerActivity();
  selectRecordKind(filters);
};
byId("clear-record-search").onclick = () => showAdminPage(adminPage, byId("record-kind").value);
byId("clear-context").onclick = () => showAdminPage(adminPage, byId("record-kind").value);
byId("fleet-state").onchange = event => {
  closeRecordDetail();
  selectRecordKind({...recordFilters, state:event.target.value});
};
byId("fleet-search").onsubmit = event => {
  event.preventDefault();
  closeRecordDetail();
  selectRecordKind({...recordFilters, q:byId("fleet-query").value.trim()});
};
byId("fleet-clear-query").onclick = () => {
  closeRecordDetail();
  selectRecordKind({...recordFilters, q:""});
  byId("fleet-query").focus();
};
byId("return-to-customer").onclick = async () => {
  const account = recordFilters.account;
  if (!account) return;
  await showAdminPage("customers","accounts",{id:account,context:"Customer account"});
  if (adminPage === "customers" && recordFilters.id === account) {
    await showCustomerActivity(account).catch(showError);
  }
};

const fleetStates = {
  revoked: ["Revoked", "bad", "Review the revocation in the audit log. Confirm any outstanding work has stopped from the provider machine."],
  suspended: ["Account suspended", "bad", "Review the customer’s access record and audit history."],
  draining: ["Draining", "warning", "Check outstanding reservations and confirm the drain with the machine owner."],
  never_seen: ["Awaiting connection", "neutral", "Ask the owner to start the installed agent and verify enrollment in Diagnostics."],
  offline: ["Offline", "warning", "Ask the owner to check the agent and its server connection. Reservations can remain while termination is unconfirmed."],
  capacity_review: ["Capacity review needed", "warning", "Review this machine’s offered and detected resources before assigning new jobs."],
  no_inventory: ["Awaiting inventory", "warning", "Ask the owner to open Resources and Diagnostics on the machine to check hardware and runtime readiness."],
  stale_offer: ["Capacity report stale", "warning", "The machine checked in recently. Ask the owner to check why its capacity report stopped updating."],
  paused: ["Paused by owner", "neutral", "Sharing restrictions are set on the machine. The owner can resume sharing from the installed app."],
  local_stop: ["Stopped by owner", "neutral", "The owner stopped local work. Check the installed app for termination confirmation before resuming."],
  low_disk: ["Low disk space", "warning", "The machine is below its local free-disk minimum and is declining new jobs. The owner can check free space in Machine Console → Resources."],
  worker_limit: ["At worker limit", "neutral", "All permitted local worker slots are occupied. New jobs can be admitted when a slot opens."],
  local_recovery: ["Reconciling local attempts", "warning", "New launches wait until the worker can account for prior attempts. Check Attempt cleanup in the Machine Console."],
  runtime_unavailable: ["Runtime unavailable", "warning", "This machine checked in and withdrew its offer. The owner can open Diagnostics in Machine Console to see which runtime check failed."],
  no_shared_offer: ["No shared offer", "neutral", "Ask the owner to review sharing, pool selection, and accepted payment assets if this machine should contribute."],
  offering: ["Offering to pools", "good", "The capacity report is current. A job still needs matching resources, workload permissions, and runtime support."],
};
function fleetState(row) {
  return Object.hasOwn(fleetStates, row.fleet_state)
    ? fleetStates[row.fleet_state]
    : ["Offer unknown", "neutral", "Refresh data to check the latest availability."];
}
function fleetConnection(row) {
  if (!row.last_seen) return ["No check-in yet", "neutral"];
  if (row.revoked) return ["Last recorded check-in", "neutral"];
  return row.online ? ["Recent check-in", "good"] : ["Offline", "warning"];
}
function fleetBadge([label, tone]) {
  const badge = statusBadge(label);
  badge.dataset.tone = tone;
  return badge;
}
const reservationCount = count => count === 1 ? "1 reservation" : `${formatNumber(count)} reservations`;

function statusBadge(label) {
  const badge = document.createElement("span");
  badge.className = "badge";
  badge.dataset.tone = ["Online", "Active", "Receipt recorded", "Result verified"].includes(label) ? "good"
    : ["Suspended", "Revoked", "Validation rejected", "Failed"].includes(label) ? "bad"
      : ["Reserved", "Draining", "Awaiting receipt", "Awaiting download", "Waiting for stop confirmation", "Needs reconciliation"].includes(label) ? "warning" : "neutral";
  badge.textContent = label;
  return badge;
}

const formatNumber = value => value.toLocaleString(undefined, {maximumFractionDigits:3});
function metric(label, value, detail) {
  const card = document.createElement("div");
  card.className = "metric";
  const name = document.createElement("span");
  name.textContent = label;
  const count = document.createElement("strong");
  count.textContent = value;
  card.append(name, count);
  if (detail) {
    const meta = document.createElement("small");
    meta.textContent = detail;
    card.append(meta);
  }
  return card;
}
function renderCustomerSummary(customers) {
  const box = byId("customer-summary");
  box.replaceChildren();
  if (customers) box.append(
    metric("Customer accounts", formatNumber(customers.total)),
    metric("Active", formatNumber(customers.active)),
    metric("Suspended", formatNumber(customers.suspended)),
  );
  box.hidden = adminPage !== "customers" || !customers;
}

const capacityResources = [
  ["Machines","providers",formatNumber], ["CPU cores","cpu_millis",cores],
  ["Selected GPUs","gpus",formatNumber], ["Memory (MiB)","ram_mib",formatNumber],
  ["Scratch disk (MiB)","scratch_mib",formatNumber],
];

function capacitySample(data) {
  const updated = formatDate(data.sampled_at);
  return (updated ? "Updated " + updated + " · " : "") + `Online check-in window ${data.online_window_seconds}s`;
}

function renderCapacityMetrics(id,{registered, online}) {
  byId(id).replaceChildren(...capacityResources.map(([label, key, format]) => metric(
    label, format(online[key]), "Online · " + format(registered[key]) + " registered")));
}

function renderCapacity(data) {
  const {allocated, unreserved} = data.summary;
  renderCapacityMetrics("capacity-totals",data.summary);
  table("capacity-reservations", ["Resource", "Reserved", "Offered on unreserved machines"],
    capacityResources.map(([label,key,format]) => [label,format(allocated[key]),format(unreserved[key])]), "");
  byId("capacity-sample").textContent = capacitySample(data);
  let selectedMachine;
  table("records", ["Machine", "Connection", "Pool sharing", "Reported resources"], data.records.map(n => {
    const inventory = n.advertised
      ? summaryCell(`${cores(n.cpu_millis)} CPU cores · ${formatNumber(n.gpus)} selected GPUs`,
        `${formatNumber(n.ram_mib)} MiB RAM · ${formatNumber(n.scratch_mib)} MiB scratch`)
      : summaryCell("Inventory not reported");
    const {owner_account:ownerAccount,...machineRecord} = n;
    const record = {...machineRecord,account:ownerAccount,sampled_at:data.sampled_at};
    const machine = recordButton("providers",record);
    if (n.label) machine.textContent = n.label;
    machine.setAttribute("aria-label", n.label ? `Inspect machine ${n.label} · ${n.provider}` :
      "Inspect machine " + n.provider);
    if (n.provider === inspectedMachine) selectedMachine = [record, machine];
    return [
      summaryCell(machine,n.label ? `${n.owner} · ${n.provider.slice(0,8)}` : n.owner),
      summaryCell(fleetBadge(fleetConnection(n)), formatDate(n.last_seen)),
      summaryCell(fleetBadge(fleetState(n)), n.reserved_attempts > 0 ? reservationCount(n.reserved_attempts) : null),
      inventory,
    ];
  }), recordFilters.state || recordFilters.q ? "No machines match this search or filter." :
    recordFilters.account ? "No machines are registered to this customer." : "No machines registered.");
  if (selectedMachine) {
    inspectRecord("providers", ...selectedMachine, false);
  } else if (inspectedMachine) {
    closeRecordDetail();
    byId("feedback").textContent = "The previously selected machine no longer appears on this page.";
  }
  byId("capacity-summary").hidden = false;
}

function renderCustomerCapacity(data, account, name) {
  const sample = byId("audit-capacity-sample");
  sample.textContent = capacitySample(data);
  if (data.summary.registered.providers > 0) {
    renderCapacityMetrics("audit-capacity",data.summary);
  } else {
    byId("audit-capacity").textContent = "No active machine registrations.";
  }
  byId("audit-capacity-actions").replaceChildren(auditButton("View machines", () =>
    showAdminPage("capacity","providers",{account,context:"Machines owned by " + name})));
}

function recordButton(kind, row) {
  const id = row[recordFields[kind][0]];
  const label = id.length > 12 ? id.slice(0, 8) + "…" : id;
  const button = auditButton(label, async () => inspectRecord(kind, row, button), "Inspect " + kind + " " + id);
  button.classList.add("text-button");
  return button;
}

const statusFields = new Set(["status", "state"]);

const databaseActions = new Map([
  ["console.database_row_revoked","Revoked access"],
  ["console.database_row_deleted","Deleted row"],["console.database_row_added","Added row"],
  ["console.database_change_rejected","Change rejected"],["console.database_table_viewed","Viewed table"],
  ["console.database_opened","Opened database"],
]);
function operatorAction(event, details) {
  switch (event) {
    case "account.created": return "Created account";
    case "console.membership_changed": return details.granted ? "Granted pool access" : "Withdrew pool access";
    case "console.account_access_changed": return details.disabled ? "Suspended account" : "Enabled account";
    case "console.credits_granted": return "Granted compute credits";
    case "console.credentials_configured": return "Set password and role";
    case "console.last_admin_suspended": return "Suspended last administrator";
    case "node.revoked": return "Revoked machine";
    case "node.already_revoked": return "Machine already revoked";
    case "supervisor.trusted": return "Trusted supervisor key";
    case "token.issued": return "Issued token";
    case "oidc.mapped": return "Linked OIDC identity";
    case "oidc.unmapped": return "Removed OIDC link";
    default: return readableCode(event.replaceAll(".", " "));
  }
}
function historyRow(row) {
  const {event, entity, created, details} = row;
  const short = id => id ? id.slice(0,8) + "…" : null;
  const cli = details?.source === "operator_cli";
  const actor = cli
    ? (details.database_login ? "CLI · " + details.database_login : "Server CLI")
    : (details?.operator ? "By " + short(details.operator) : null);
  const action = cli ? operatorAction(event, details)
    : databaseActions.get(event) ?? readableCode(event.replaceAll(".", " "));
  const detail = cli
    ? [details.changed === false ? "No change" : null, details.pool, details.scope].filter(Boolean).join(" · ") || null
    : details?.reason ?? details?.action ?? (details?.page ? "Page " + details.page : null);
  return [
    recordButton("audit", row),
    summaryCell(action, details?.table),
    summaryCell(short(entity) ?? "Unknown", actor),
    formatDate(created),
    detail ?? "View event",
  ];
}
function renderRecords(kind, rows) {
  if (kind === "audit") {
    table("records", ["Event", "Action", "Record ID", "Time", "Details"], rows.map(historyRow), "No matching events.");
    return;
  }
  const fields = recordFields[kind];
  const records = kind === "transfers" ? rows.map(row => ({...row, status:transferStatus(row)})) : rows;
  table("records", fields.map(recordLabel), records.map(row => fields.map((field, index) =>
    index === 0 ? recordButton(kind, row) : statusFields.has(field) && row[field] != null
      ? statusBadge(recordValue(field, row[field])) : recordValue(field, row[field])
  )), recordFilters.reservation_provider
    ? "No matching attempts hold reservations on this machine." : "No matching records.");
}

function closeRecordDetail(restoreFocus = false) {
  ++investigationGeneration;
  byId("record-detail").hidden = true;
  byId("job-investigation").hidden = true;
  byId("machine-investigation").hidden = true;
  byId("machine-actions").replaceChildren();
  byId("machine-facts").replaceChildren();
  for (const id of ["investigation-summary","investigation-status","investigation-attempt","investigation-facts","investigation-pages"]) byId(id).replaceChildren();
  byId("record-detail-data").replaceChildren();
  byId("record-detail-links").replaceChildren();
  if (restoreFocus && detailTrigger?.isConnected) detailTrigger.focus();
  detailTrigger = null;
  inspectedMachine = null;
}
byId("close-record-detail").onclick = () => closeRecordDetail(true);

function recordLink(label, page, kind, filter, id) {
  return auditButton(label, async () => {
    showAdminPage(page, kind, {[filter]:id, context:label + " · " + id});
    byId("record-title").focus();
  });
}

function inspectRecord(kind, row, trigger, focus = true) {
  const wasRawOpen = byId("record-raw-details").open;
  closeRecordDetail();
  detailTrigger = trigger;
  const key = recordFields[kind][0];
  const id = row[key];
  if (kind === "providers") inspectedMachine = id;
  const links = byId("record-detail-links");
  const link = (label, page, type, filter, value) => {
    if (value) links.append(recordLink(label, page, type, filter, value));
  };
  if (kind === "jobs") link("Job tasks", "jobs", "tasks", "related", id);
  if (kind === "schedules") link("Schedule runs", "jobs", "occurrences", "related", id);
  if (kind === "tasks") link("Task attempts", "jobs", "attempts", "related", id);
  if (kind === "attempts") {
    link("View attempt transfers", "transfers", "transfers", "related", id);
    link("View spending hold", "billing", "holds", "id", id);
    link("Inspect assigned machine", "capacity", "providers", "id", row.provider);
  }
  if (kind === "providers" && !row.revoked) links.append(auditButton("Revoke provider", async () => {
    if (!confirm("Revoke this provider’s access? It will lose access to the coordinator. An owned workload may continue until its local lease expires.")) return;
    const current = recordsGeneration;
    const response = await request(`/console/admin/providers/${id}/revoke`, "POST", null, {});
    if (!response.ok) throw Error("Provider revocation was not confirmed.");
    if (recordsGeneration !== current) return;
    closeRecordDetail();
    await loadRecords();
    byId("feedback").textContent = "Provider access revoked. Check local stop confirmation separately.";
  }));
  link("Customer account", "customers", "accounts", "id", row.account);
  link("Purchase order", "billing", "purchases", "id", row.order !== id && row.order);
  link("Schedule", "jobs", "schedules", "id", row.schedule !== id && row.schedule);
  link("Scheduled run", "jobs", "occurrences", "id", row.occurrence !== id && row.occurrence);
  link("Job", "jobs", "jobs", "id", row.job !== id && row.job);
  link("Task", "jobs", "tasks", "id", row.task !== id && row.task);
  link("Attempt", "jobs", "attempts", "id", kind !== "attempts" && (row.accepted_attempt ?? row.attempt));
  if (kind !== "audit") link("Related audit events", "audit", "audit", "related", id);
  else link("All events for this entity", "audit", "audit", "related", row.entity);
  byId("record-detail-title").textContent = kind === "providers" ? `${row.label || row.owner} · ${id.slice(0, 8)}` :
    recordLabel(key).replace(/ ID$/, "") + " details";
  const data = byId("record-detail-data");
  for (const [field, value] of Object.entries(row)) {
    const name = document.createElement("dt");
    name.textContent = recordLabel(field);
    const entry = document.createElement("dd");
    entry.textContent = recordValue(field, value) ?? "Unavailable";
    data.append(name, entry);
  }
  byId("record-detail").hidden = false;
  byId("record-raw-details").open = focus ? !["jobs", "providers"].includes(kind) : wasRawOpen;
  if (kind === "providers") renderMachineInvestigation(row);
  if (kind === "jobs") {
    showJobInvestigation(id);
    byId("record-detail-title").focus({preventScroll:true});
    byId("record-detail").scrollIntoView({block:"start"});
  } else if (focus) {
    byId("record-detail-title").focus({preventScroll:kind === "providers"});
    if (kind === "providers") byId("record-detail").scrollIntoView({block:"start"});
  }
}

function investigationCard(title, rows, link) {
  const card = document.createElement("section");
  const heading = document.createElement("h4");
  heading.textContent = title;
  const details = document.createElement("dl");
  for (const [label, value] of rows) {
    if (value == null) continue;
    const term = document.createElement("dt");
    term.textContent = label;
    const detail = document.createElement("dd");
    if (value instanceof Node) detail.append(value);
    else detail.textContent = value;
    details.append(term, detail);
  }
  card.append(heading, details);
  if (link) card.append(link);
  return card;
}

function renderMachineInvestigation(row) {
  const sharing = fleetState(row);
  byId("machine-next-step").textContent = sharing[2];
  const reserved = row.reserved_attempts;
  if (reserved > 0) {
    byId("machine-actions").append(recordLink(
      "View reserved attempts", "jobs", "attempts", "reservation_provider", row.provider));
  }
  const review = row.capacity_review;
  const approval = review ? capacityApprovalCard(row, review) : null;
  byId("machine-facts").replaceChildren(
    investigationCard("Connection", [
      ["Registered to", row.owner],
      ["Check-in status", fleetBadge(fleetConnection(row))],
      ["Last check-in", formatDate(row.last_seen) ?? "Never"],
      ["Snapshot taken", formatDate(row.sampled_at)],
    ]),
    investigationCard("Pool sharing", [
      ["Sharing status", fleetBadge(sharing)],
      ["Admission update", formatDate(row.admission_block_at)],
      ["Last capacity report", formatDate(row.offer_seen_at) ?? "Never"],
      ["Offered pools", row.offer_pools?.join(", ") || "None"],
    ]),
    ...(approval ? [approval] : []),
    investigationCard("Reservations", [
      ["Outstanding", reserved == null ? "Unknown" : reservationCount(reserved)],
      ...capacityResources.slice(1).map(([label, key, format]) =>
        [label, reserved > 0 ? format(row["allocated_" + key]) : null]),
    ]),
  );
  byId("machine-investigation").hidden = false;
}

function capacityApprovalCard(row, review) {
  const state = {
    pending_report:"Awaiting local check", stale:"Report expired", mismatch:"Offer exceeds detected capacity",
    needs_review:"Operator review needed", duplicate_host:"Host already approved", identity_changed:"Machine identity changed",
    approved:"Approved for owner jobs",
  }[review.review_state] ?? "Unknown";
  const units = r => r ? `${formatNumber(r.cpu_millis / 1000)} CPU · ${formatNumber(r.ram_mib)} MiB RAM · ${formatNumber(r.scratch_mib)} MiB disk` : "Unavailable";
  const rows = [
    ["Review status", state], ["Checked", formatDate(review.reported_at) ?? "Never"],
    ["Offered", units(review.offered)], ["Detected", units(review.detected)],
    ["Approved ceiling", units(review.approved)],
  ];
  for (const id of review.selected_gpus ?? []) {
    const gpu = review.detected_gpus?.find(device => device.uuid === id);
    const kind = {whole:"Whole device",partitioned:"Partitioned",virtual:"Virtual GPU",unknown:"Device type unknown"}[gpu?.kind];
    rows.push([kind ?? "Selected GPU",
      gpu ? `${gpu.model} · ${formatNumber(gpu.vram_bytes / 1073741824)} GiB · ${id}` : `${id} · Device unavailable`]);
  }
  const gpuStatus = {duplicate_device:"Another machine already has this GPU approved",
    unavailable:"One or more selected devices are missing or cannot be approved as whole GPUs",
    needs_review:"GPU inventory changed. Operator review needed",matched:"Selected GPUs match the approved inventory"};
  if (gpuStatus[review.gpu_review_state]) rows.push(["GPU inventory check", gpuStatus[review.gpu_review_state]]);
  const card = investigationCard("Capacity verification", rows);
  if (!row.revoked && review.report_id && (["needs_review", "duplicate_host"].includes(review.review_state)
      || (review.review_state === "approved" && review.gpu_review_state === "needs_review"))) {
    const button = document.createElement("button");
    const message = document.createElement("p");
    button.type = "button";
    button.textContent = "Approve reported capacity";
    message.setAttribute("role", "status");
    button.addEventListener("click", async () => {
      button.disabled = true;
      message.textContent = "Saving approval…";
      try {
        await request(`/console/admin/providers/${row.provider}/approve-capacity`, "POST",
          undefined, {report_id:review.report_id});
        button.hidden = true;
        message.textContent = "Capacity approved for owner jobs. New assignments require a fresh worker check-in.";
      } catch (error) {
        button.disabled = false;
        message.textContent = error.message;
      }
    });
    card.append(button, message);
  }
  return card;
}
function renderAttemptInvestigation(attempt) {
  const settlement = attempt.hold;
  const activity = attemptActivity.render({started:attempt.started,...attempt.activity});
  const activityCard = document.createElement("section");
  activityCard.className = "investigation-activity";
  if (activity) {
    const heading = document.createElement("h4");
    heading.textContent = "Attempt timeline";
    activityCard.append(heading,activity);
  }
  const amount = value => formatConsoleAmount(value, attempt.asset);
  const asset = ({contribution:"Contribution credits", "purchased-usd":"Purchased compute (USD)", owner:"Owner-funded"})[attempt.asset] ?? attempt.asset;
  const settlementState = settlement ? ({held:"Reserved", settled:"Settled", released:"Reservation released"})[settlement.state] ?? readableCode(settlement.state)
    : attempt.asset === "owner" ? "No charge" : "No spending hold recorded";
  const cpu = recordValue("cpu_us", attempt.cpu_us);
  byId("investigation-facts").replaceChildren(
    ...(activity ? [activityCard] : []),
    investigationCard("Execution", [
      ["Attempt status", statusBadge(recordValue("state", attempt.state))],
      ["Current task status", attempt.task_state !== attempt.state ? recordValue("state", attempt.task_state) : null],
      ...(!attempt.started ? [["Started","No start recorded"]] : []),
      ["Reconnect deadline", attemptActivity.timestamp(attempt.reconnect_until)],
      ["Pickup deadline", attemptActivity.timestamp(attempt.pickup_until)],
      ["Measured CPU time", cpu === null ? "Not recorded" : cpu + " s"],
    ], recordLink("View transfers", "transfers", "transfers", "related", attempt.attempt)),
    investigationCard("Provider machine", [
      ["Owner", attempt.provider_owner], ["Machine ID", attempt.provider],
      ["Latest coordinator contact", formatDate(attempt.provider_last_seen) ?? "Not recorded"],
      ["Access", attempt.provider_revoked ? "Revoked" : null],
    ], recordLink("Open machine record", "capacity", "providers", "id", attempt.provider)),
    investigationCard("Settlement", [
      ["Status", settlementState], ["Asset", asset], ["Meter", attempt.meter],
      ["Reservation", settlement && amount(settlement.maximum)],
      ["Charge", settlement?.state === "settled" || settlement?.state === "released" ? amount(settlement.charged) : null],
    ], settlement && recordLink("Open spending hold", "billing", "holds", "id", attempt.attempt)),
  );
}

async function showJobInvestigation(job, cursors = [null], preferred = null) {
  const current = ++investigationGeneration;
  const panel = byId("job-investigation");
  const status = byId("investigation-status");
  const content = byId("investigation-content");
  const picker = byId("investigation-attempt");
  const pages = byId("investigation-pages");
  const refresh = byId("investigation-refresh");
  panel.hidden = false;
  content.hidden = true;
  status.textContent = "Loading attempt history…";
  refresh.onclick = () => showJobInvestigation(job, cursors, picker.value);
  try {
    const after = cursors.at(-1);
    const path = `/console/admin/jobs/${job}/investigation` + (after ? "?" + new URLSearchParams({after}) : "");
    const response = await request(path);
    if (current !== investigationGeneration) return;
    if (response.status === 401 || response.status === 403) { signedOut("Sign in as an administrator to investigate jobs."); return; }
    if (!response.ok) throw Error("Could not load attempt history. Use Refresh investigation to try again.");
    const data = await response.json();
    if (current !== investigationGeneration) return;
    byId("investigation-summary").textContent = `${workloadName(data.job.template)} · ${data.job.customer} · ${data.job.job}`;
    status.textContent = data.attempts.length ? "" : "No execution attempts recorded.";
    if (data.job.pending_reason) {
      status.textContent += (status.textContent ? " " : "") + "Last dispatch finding: " + readableCode(data.job.pending_reason);
      if (data.job.pending_reason_since) status.textContent += " Observed " + formatDate(data.job.pending_reason_since) + ".";
    }
    if (!data.attempts.length) return;
    const attempts = new Map(data.attempts.map(attempt => [attempt.attempt, attempt]));
    const needsAttention = new Set(["failed", "termination_unconfirmed", "completed_uncollected"]);
    picker.replaceChildren(...data.attempts.map(attempt =>
      new Option(`Task ${attempt.shard + 1} · Attempt ${attempt.fence} · ${recordValue("state", attempt.state)}`, attempt.attempt)));
    const priority = data.attempts.find(attempt => needsAttention.has(attempt.state) || needsAttention.has(attempt.task_state));
    if (attempts.has(preferred)) picker.value = preferred;
    else if (priority) picker.value = priority.attempt;
    picker.onchange = () => renderAttemptInvestigation(attempts.get(picker.value));
    picker.onchange();
    const showPage = next => {
      byId("investigation-title").focus();
      return showJobInvestigation(job, next);
    };
    pages.replaceChildren();
    if (cursors.length > 1) pages.append(auditButton("Previous attempts", () => showPage(cursors.slice(0, -1))));
    if (data.next) pages.append(auditButton("More attempts", () => showPage(cursors.concat(data.next))));
    content.hidden = false;
  } catch (error) {
    if (current === investigationGeneration) status.textContent = error.message || "Attempt history unavailable.";
  }
}

function renderCustomers(rows) {
  table("records", ["Customer", "Role", "Access", "Last console sign-in", "Actions"],
    rows.map(row => [auditButton(row.username, () => showCustomerActivity(row.account), "Account activity for " + row.username),
      ({consumer:"Customer", admin:"Administrator", account:"Account"})[row.role] ?? row.role,
      statusBadge(row.disabled ? "Suspended" : "Active"), formatDate(row.last_console_sign_in) ?? "Not recorded",
      row.role === "admin" ? "Server managed" : accessButton(row)]), "No customer accounts on this page.");
}
function auditButton(label, execute, ariaLabel) {
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = label;
  button.className = "secondary";
  if (ariaLabel) button.setAttribute("aria-label", ariaLabel);
  button.onclick = () => Promise.resolve().then(execute).catch(showError);
  return button;
}
function closeCustomerUsage() {
  const detail = byId("audit-usage-detail");
  detail.hidden = true;
  detail.replaceChildren();
}

function closeCustomerActivity() {
  closeCustomerUsage();
  ++auditGeneration;
  byId("customer-audit").hidden = true;
  for (const id of ["audit-capacity","audit-capacity-actions","audit-capacity-sample","audit-usage","audit-usage-pages","customer-audit-id", "customer-links", "customer-access-panel", "customer-job-attention"]) {
    byId(id).replaceChildren();
  }
}
function renderCustomerJobAttention(jobs) {
  const box = byId("customer-job-attention");
  if (!jobs?.length) {
    box.textContent = "No recent jobs need attention.";
    return;
  }
  const list = document.createElement("ul");
  for (const job of jobs) {
    const row = document.createElement("li");
    const summary = document.createElement("div");
    const name = document.createElement("strong");
    name.textContent = workloadName(job.template);
    const reason = document.createElement("p");
    reason.className = "subtle";
    reason.textContent = job.pending_reason && job.state === "queued" ? readableCode(job.pending_reason) : formatDate(job.created);
    summary.append(name, statusBadge(recordValue("state", job.state)), reason);
    const open = auditButton("Investigate job", () => inspectRecord("jobs", job, open), "Investigate job " + job.job);
    row.append(summary, open);
    list.append(row);
  }
  box.replaceChildren(list);
}

function summaryCell(primary, secondary) {
  const cell = document.createElement("div");
  cell.className = "usage-entry";
  const title = document.createElement("strong");
  if (primary instanceof Node) title.append(primary);
  else title.textContent = primary;
  cell.append(title);
  if (secondary) {
    const note = document.createElement("small");
    note.className = "subtle";
    note.textContent = secondary;
    cell.append(note);
  }
  return cell;
}

function renderCustomerUsage(rows) {
  closeCustomerUsage();
  table("audit-usage", ["Workload", "Execution", "Settlement", ""], rows.map(row => {
    const workload = workloadName(row.workload) ?? "Workload unavailable";
    const role = row.role === "provider" ? "As provider" : "As customer";
    const billing = consoleUsageBilling(row);
    const cpu = row.cpu_us == null ? "CPU time not recorded" : consoleUsageCpuTime(row.cpu_us) + " CPU time";
    const inspect = auditButton("View details", () => {
      const detail = byId("audit-usage-detail");
      const asset = row.tariff?.asset;
      const rate = row.tariff?.cpu_rate;
      const card = investigationCard(workload + " billing details", [
        ["Settlement status",billing.label],
        ...billing.fields,
        ["Account role",role],
        ["Dispatched",formatDate(row.issued) ?? "Not recorded"],
        ["Attempt status",recordValue("state", row.state)],
        ...attemptActivity.gpuFailureFields(row.gpu_memory_failure,formatConsoleAmount),
        ["Measured CPU time",consoleUsageCpuTime(row.cpu_us)],
        attemptActivity.cpuQuota(row),
        ["Meter",row.tariff?.meter ?? "Not recorded"],
        ...(rate != null && asset && asset !== "owner"
          ? [["Booked CPU rate",formatConsoleAmount(rate,asset) + " / CPU-second"]] : []),
        ["Attempt",row.attempt],
      ]);
      const heading = card.querySelector("h4");
      heading.id = "audit-usage-detail-title";
      heading.tabIndex = -1;
      const actions = document.createElement("div");
      actions.className = "actions";
      actions.append(recordLink("View attempt", "jobs", "attempts", "id", row.attempt));
      if (row.hold_state) actions.append(recordLink("Open spending hold", "billing", "holds", "id", row.attempt));
      actions.append(auditButton("Close details", () => {
        closeCustomerUsage();
        inspect.focus();
      }));
      card.append(actions);
      detail.replaceChildren(card);
      detail.hidden = false;
      heading.focus({preventScroll:true});
      detail.scrollIntoView({block:"start"});
    }, `View details for ${workload}, ${role.toLowerCase()}, attempt ${row.attempt}`);
    return [
      summaryCell(workload, [formatDate(row.issued),role].filter(Boolean).join(" · ")),
      summaryCell(recordValue("state",row.state) ?? "Status unavailable",cpu),
      summaryCell(billing.label,billing.preview),
      inspect,
    ];
  }), "No usage or spending reservations have been recorded for this account.");
  if (rows.length) byId("audit-usage").setAttribute("aria-label","Customer usage and settlements");
}

const containments = new Set();
function containmentPending(account) {
  if (!containments.has(account)) return false;
  byId("feedback").textContent = "Wait for suspension and revocation to finish before changing this account.";
  return true;
}

async function showCustomerActivity(account, cursors = [null]) {
  if (containmentPending(account)) return;
  const current = ++auditGeneration;
  const after = cursors.at(-1);
  const path = "/console/admin/accounts/" + account + "/activity" +
    (after ? "?" + new URLSearchParams({after}) : "");
  const response = await request(path);
  if (current !== auditGeneration) return;
  if (response.status === 401 || response.status === 403) { signedOut(); return; }
  if (!response.ok) throw Error("Could not load customer activity.");
  const result = await response.json();
  if (current !== auditGeneration) return;
  renderCustomerJobAttention(result.jobs_needing_attention);
  byId("customer-audit-title").textContent = result.username + " activity";
  byId("customer-audit-id").textContent = result.account;
  byId("customer-links").replaceChildren(
    recordLink("Customer jobs", "jobs", "jobs", "related", account),
    recordLink("Customer schedules", "jobs", "schedules", "related", account),
    recordLink("Customer audit events", "audit", "audit", "related", account),
    recordLink("Customer spending holds", "billing", "holds", "related", account),
  );
  if (result.access) renderCustomerAccess(account, result.username, result.access, cursors);
  renderCustomerCapacity(result.fleet,account,result.username);
  renderCustomerUsage(result.usage);
  const pages = byId("audit-usage-pages");
  pages.replaceChildren();
  if (cursors.length > 1) pages.append(auditButton("Newer usage", () => showCustomerActivity(account, cursors.slice(0, -1))));
  if (result.usage.length === 100) pages.append(auditButton("Older usage", () => showCustomerActivity(account, cursors.concat(result.usage.at(-1).attempt))));
  const panel = byId("customer-audit");
  panel.hidden = false;
  byId("customer-audit-title").focus({preventScroll:true});
  panel.scrollIntoView({block:"start"});
}
byId("close-customer-audit").onclick = closeCustomerActivity;
function accessImpact(row) {
  const change = row.disabled
    ? "Restore access for " + row.username + "?\n\n" +
      "New dispatches can resume for eligible jobs, schedules and machines. The customer must sign in again."
    : "Suspend " + row.username + "?\n\n" +
      "This signs the customer out, blocks sign-in and new dispatches, and requests termination of running work. " +
      "Check attempts to confirm each stop. Scheduled runs checked during suspension are denied.";
  return change + "\n\nJobs and billing history stay on record. " +
    "Existing API tokens and provider certificates can work again after restoration if still valid. " +
    (row.disabled ? "If compromised, cancel and revoke them before restoring access."
      : "Revoke compromised credentials separately before restoring access.");
}

function accessButton(row) {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "secondary";
  button.textContent = row.disabled ? "Restore access" : "Suspend";
  button.setAttribute("aria-label", button.textContent + " for " + row.username);
  button.onclick = async () => {
    if (containmentPending(row.account) || !window.confirm(accessImpact(row))) return;
    const current = recordsGeneration;
    button.disabled = true;
    try {
      const response = await request("/console/admin/accounts/" + row.account + "/access", "POST", null, {disabled:!row.disabled});
      if (current !== recordsGeneration) return;
      if (response.status === 401) { signedOut(); return; }
      if (!response.ok) throw Error("Could not change customer access. Refresh the account list and try again.");
      byId("feedback").textContent = row.username + (row.disabled
        ? " can sign in again. Eligible work can resume."
        : " is suspended. Check attempt records for termination status.");
      await loadRecords();
    } catch (error) { showError(error); }
    finally { button.disabled = false; }
  };
  return button;
}
const catalogPath = "/console/admin/catalog";
function closeCatalogDetail(clearFile = false) {
  ++catalogGeneration;
  catalogDraft = null;
  byId("catalog-detail").hidden = true;
  byId("catalog-evidence").replaceChildren();
  byId("catalog-publish").hidden = true;
  if (clearFile) byId("catalog-file").value = "";
}
function renderReview(title, review, status, publisherKey) {
  byId("catalog-detail-title").textContent = title;
  byId("catalog-detail-status").textContent = status;
  const fields = review ? [
    ["Publisher", review.publisher], ["License", review.license], ["Pinned image", review.image],
    ["Provenance SHA-256", review.provenance_sha256], ["SBOM SHA-256", review.sbom_sha256],
    ["Maximum CPU cores", cores(review.max.cpu_millis)], ["Maximum GPUs", review.max.gpus],
    ["Maximum RAM", review.max.ram_mib + " MiB"], ["Maximum scratch", review.max.scratch_mib + " MiB"],
    ["Maximum runtime", review.timeout_s + " s"], ["Maximum output", review.output_bytes.toLocaleString() + " bytes"]
  ] : [];
  if (publisherKey) fields.unshift(["Signing key SHA-256", publisherKey]);
  const evidence = byId("catalog-evidence");
  evidence.replaceChildren();
  for (const [label, value] of fields) {
    const term = document.createElement("dt");
    const description = document.createElement("dd");
    term.textContent = label;
    description.textContent = value;
    evidence.append(term, description);
  }
  const detail = byId("catalog-detail");
  detail.hidden = false;
  detail.scrollIntoView({block:"nearest"});
}
async function catalogRequest(path, method, file) {
  const response = await request(path, method, null, file);
  if (response.status === 401 || response.status === 403) {
    signedOut("Sign in again with an administrator account.");
    return null;
  }
  if (!response.ok) {
    const errors = {
      400: "Choose a signed review JSON file.",
      409: "This workload version already exists. Use a new version.",
      413: "The signed review is larger than 16 KiB.",
      422: "The publisher signature or workload review failed verification."
    };
    throw Error(errors[response.status] ?? "The catalog request could not be completed.");
  }
  return response.json();
}
byId("close-catalog-detail").onclick = () => closeCatalogDetail();
byId("catalog-file").onchange = () => closeCatalogDetail();
byId("catalog-preview").onclick = async () => {
  const file = byId("catalog-file").files[0];
  closeCatalogDetail();
  const current = catalogGeneration;
  const button = byId("catalog-preview");
  byId("feedback").textContent = "";
  button.disabled = true;
  try {
    if (!file || !file.size || file.size > 16 * 1024) throw Error("Choose a signed review JSON file up to 16 KiB.");
    const verified = await catalogRequest(catalogPath + "/preview", "POST", file);
    if (!verified || current !== catalogGeneration) return;
    const {review, exists, publisher_key:publisherKey} = verified;
    renderReview(review.kind + " / " + review.version, review,
      exists ? "Publisher signature verified. This version already exists." : "Publisher signature verified. Review these details before publishing.",
      publisherKey);
    if (!exists) {
      catalogDraft = {file, label:review.kind + " / " + review.version};
      byId("catalog-publish").hidden = false;
    }
  } catch (error) { if (current === catalogGeneration) showError(error); }
  finally { button.disabled = false; }
};
byId("catalog-publish").onclick = async () => {
  if (!catalogDraft) return;
  const {file, label} = catalogDraft;
  const current = catalogGeneration;
  const button = byId("catalog-publish");
  button.disabled = true;
  try {
    const result = await catalogRequest(catalogPath, "POST", file);
    if (!result || current !== catalogGeneration) return;
    closeCatalogDetail(true);
    byId("feedback").textContent = label + " published.";
    await loadRecords();
  } catch (error) { if (adminPage === "catalog") showError(error); }
  finally { button.disabled = false; }
};
function renderCatalog(rows) {
  table("records", ["Workload", "Version", "Status", "Publisher", "Hardware", "Actions"], rows.map(row => {
    const status = row.revoked ? "Revoked" : row.trusted ? "Published" : "Publisher verification failed";
    const title = row.name + " / " + row.version;
    const actions = document.createElement("div");
    actions.className = "catalog-row-actions";
    actions.append(auditButton("Review", async () => {
      closeCatalogDetail();
      renderReview(title, row.review, status);
    }, "Review " + title));
    if (!row.revoked) actions.append(auditButton("Revoke", async () => {
      if (!window.confirm("Revoke " + title + "? The coordinator will block new dispatches for this version.")) return;
      const path = catalogPath + "/" + encodeURIComponent(row.name) + "/" + row.version + "/revoke";
      const result = await catalogRequest(path, "POST");
      if (!result || adminPage !== "catalog") return;
      closeCatalogDetail();
      byId("feedback").textContent = title + (result.count ? " revoked." : " is already unavailable.");
      await loadRecords();
    }, "Revoke " + title));
    return [row.name, row.version, status, row.review?.publisher, row.review?.max.gpus ? "GPU · runtime unqualified" : row.review ? "CPU" : null, actions];
  }), "No workload versions.");
}
let invitationWorkspace;
function closeInvitations() {
  invitationWorkspace?.close();
  invitationWorkspace = undefined;
}
async function openInvitations(current) {
  if (invitationWorkspace) {
    invitationWorkspace.refresh();
    return;
  }
  const {mountInvitations} = await import("/server-signin.js");
  if (current !== recordsGeneration || adminPage !== "invitations") return;
  invitationWorkspace = mountInvitations(byId("admin-invitations"), async (path, method, body) => {
    const response = await request(path, method, null, body);
    if (response.status === 403) signedOut("Administrator access is required for invitations.");
    return response;
  });
}
function providerEnrollment(account, access, mutation) {
  const panel = document.createElement("section");
  const title = document.createElement("h3");
  title.textContent = "Enroll a provider";
  const help = document.createElement("p");
  help.textContent = "Generate a single-use token for this customer’s Linux machine. Share it privately with the machine owner. It expires in 10 minutes.";
  const pending = document.createElement("p");
  const actions = document.createElement("div");
  actions.className = "actions";
  const credential = document.createElement("div");
  credential.hidden = true;
  const label = document.createElement("label");
  label.textContent = "Provider enrollment token";
  const token = document.createElement("input");
  token.readOnly = true;
  token.autocomplete = "off";
  token.spellcheck = false;
  label.append(token);
  const message = document.createElement("p");
  message.setAttribute("role", "status");
  const clear = () => { token.value = ""; credential.hidden = true; message.textContent = ""; };
  const revoke = auditButton("Revoke pending tokens", () => mutation(
    {action:"revoke_enroll_tokens"},
    "Revoke all pending provider enrollment tokens for this customer? Manage registered machines in Fleet.",
  ));
  const showCount = count => {
    access.pending_enrollments = count;
    pending.textContent = count === 1 ? "1 unused enrollment token" : count + " unused enrollment tokens";
    revoke.disabled = count === 0;
  };
  showCount(access.pending_enrollments);
  const issue = auditButton("Generate enrollment token", async () => {
    clear();
    issue.disabled = true;
    try {
      const response = await request(`/console/admin/accounts/${account}/provider-enrollment`, "POST");
      if (response.status === 429) throw Error("Five enrollment tokens are pending. Use one or wait for expiry.");
      if (!response.ok) throw Error("Enrollment token could not be issued. Check the customer’s access and try again.");
      const issued = await response.json();
      if (!panel.isConnected) return;
      showCount(issued.pending);
      token.value = issued.token;
      credential.hidden = false;
      message.textContent = "Expires " + formatDate(issued.expires) + ". This token is only shown here.";
      token.focus();
      token.select();
    } finally {
      issue.disabled = false;
    }
  });
  credential.append(label, auditButton("Hide token", () => { clear(); issue.focus(); }));
  if (!access.disabled) actions.append(issue);
  else help.textContent = "Reactivate this customer to issue additional enrollment tokens.";
  actions.append(revoke);
  panel.append(title, help, pending, actions, credential, message);
  return panel;
}

function containmentPrompt(account, username, access) {
  const count = (value, item) => value + " " + item + (value === 1 ? "" : "s");
  return [
    "Suspend and revoke access for " + username + "?",
    "Account " + account,
    "",
    "This blocks sign-in and dispatch, denies scheduled runs and requests termination of running work. Jobs and billing history are retained.",
    "",
    "Revoke all matching credentials, including any added since these active counts were recorded.",
    count(access.sessions,"browser session"),
    count(access.consumer_tokens,"customer API token") + " (job and read-only)",
    count(access.pending_enrollments,"pending provider enrollment code"),
    "",
    "Provider certificates, passwords, upstream OIDC access, operator credentials and outstanding short-lived peer permits are unaffected.",
    "Review them before restoring access. Revoked credentials cannot be restored. Clients need fresh tokens.",
  ].join("\n");
}

function containCustomerButton(account, username, access, cursors) {
  const session = consoleSession;
  const inspection = auditGeneration;
  const button = auditButton("Suspend and revoke access", async () => {
    if (session !== consoleSession || auditGeneration !== inspection ||
        !button.isConnected || button.disabled || containments.has(account)) return;
    if (!window.confirm(containmentPrompt(account,username,access))) return;
    containments.add(account);
    button.disabled = true;
    const panel = byId("customer-access-panel");
    const status = document.createElement("p");
    status.setAttribute("role","status");
    status.tabIndex = -1;
    status.textContent = "Waiting for the server to confirm suspension and revocation…";
    panel.replaceChildren(status);
    status.focus();
    let confirmed = false;
    try {
      const response = await request("/console/admin/accounts/" + account + "/manage","POST",null,
        {action:"contain_account"});
      confirmed = response.ok && (await response.json()).updated === true;
    } catch {
      // A lost response can follow a successful commit. Never replay the mutation.
    } finally {
      containments.delete(account);
    }
    if (consoleSession !== session || adminPage !== "customers") return;
    const result = confirmed
      ? username + " suspended. Sessions, customer tokens and pending enrollment codes revoked. Check attempt status and review remaining credentials before restoring access."
      : "Suspension and revocation could not be confirmed. Check the customer and audit log before retrying.";
    // Discard pre-mutation controls even if the refresh fails. Respect a closed
    // panel, a different customer, and the current directory filters.
    const reopen = inspection === auditGeneration && !byId("customer-audit").hidden;
    if (reopen) closeCustomerActivity();
    ++recordsGeneration;
    byId("customer-summary").replaceChildren();
    byId("records").replaceChildren();
    byId("record-count").textContent = "";
    byId("next-records").hidden = byId("previous-records").hidden = true;
    const reads = [refresh()];
    if (reopen) reads.push(showCustomerActivity(account,cursors));
    const reading = auditGeneration;
    const results = await Promise.allSettled(reads);
    if (consoleSession !== session || adminPage !== "customers") return;
    const failed = results.some(read => read.status === "rejected");
    const samePanel = reopen && auditGeneration === reading && !byId("customer-audit").hidden;
    const feedback = samePanel ? status : byId("feedback");
    feedback.textContent = result + (failed ? " Some records could not reload. Refresh the directory." : "");
    if (samePanel) {
      const details = panel.querySelector("details");
      if (details) details.open = true;
      panel.prepend(status);
    }
    if (reopen && auditGeneration === reading) {
      feedback.tabIndex = -1;
      feedback.focus();
    }
  });
  button.id = "contain-customer";
  return button;
}

function creditGrantForm(account, username) {
  const section = document.createElement("section");
  const heading = document.createElement("h3");
  heading.textContent = "Grant compute credits";
  const form = document.createElement("form");
  const amountLabel = document.createElement("label");
  amountLabel.textContent = "Whole credits (1 to 1,000)";
  const amount = document.createElement("input");
  Object.assign(amount, {type:"number", min:"1", max:"1000", step:"1", required:true});
  amountLabel.append(amount);
  const reasonLabel = document.createElement("label");
  reasonLabel.textContent = "Reason for the audit log";
  const reason = document.createElement("input");
  Object.assign(reason, {type:"text", maxLength:200, required:true});
  reasonLabel.append(reason);
  const button = document.createElement("button");
  button.type = "submit";
  button.textContent = "Grant credits";
  const status = document.createElement("p");
  status.setAttribute("role", "status");
  let pending;
  form.onsubmit = async event => {
    event.preventDefault();
    if (button.disabled || !form.reportValidity()) return;
    const note = reason.value.trim();
    if (!note) { status.textContent = "Enter a reason for this grant."; reason.focus(); return; }
    if (!pending) {
      if (!window.confirm(`Grant ${amount.valueAsNumber} compute credits to ${username}?`)) return;
      pending = {operation:crypto.randomUUID(), credits:amount.valueAsNumber, reason:note};
    }
    for (const field of [amount, reason, button]) field.disabled = true;
    status.textContent = "Waiting for the Hub to confirm the grant…";
    try {
      const response = await request(`/console/admin/accounts/${account}/credit-grants`, "POST", null, pending);
      if (!response.ok) {
        if (response.status === 401 || response.status === 403) { signedOut("Administrator sign-in required."); return; }
        if (response.status === 409 || response.status === 422) {
          pending = undefined;
          status.textContent = "Grant declined. Check the customer status, amount, and reason.";
          return;
        }
        throw Error("Credit grant unconfirmed");
      }
      const receipt = await response.json();
      if (receipt.grant !== pending.operation || receipt.credits !== pending.credits) throw Error("Grant receipt did not match");
      status.textContent = `${receipt.credits} compute credits granted. Recorded in the customer audit log.`;
      pending = undefined;
      form.reset();
    } catch {
      status.textContent = "Grant unconfirmed. Retry this same request to check without issuing a duplicate.";
    } finally {
      button.disabled = false;
      button.textContent = pending ? "Retry same grant" : "Grant credits";
      amount.disabled = reason.disabled = Boolean(pending);
    }
  };
  form.append(amountLabel, reasonLabel, button, status);
  section.append(heading, form);
  return section;
}

function renderCustomerAccess(account, username, access, cursors) {
  const outer = document.createElement("details");
  const summary = document.createElement("summary");
  summary.textContent = "Access, sessions and spending limits";
  const description = document.createElement("p");
  description.textContent = `${access.sessions} unexpired browser sessions · ${access.consumer_tokens} unexpired consumer API tokens. ` +
    (access.identity_managed ? "Identity recovery is handled by the configured identity provider." : "This console does not reset passwords.");
  outer.append(summary,description);
  if (!access.administrator) {
    const mutation = async (change,note) => {
      if (note && !confirm(note)) return;
      const current = auditGeneration;
      const result = await request(`/console/admin/accounts/${account}/manage`,"POST",null,change);
      if (!result.ok) throw Error("The access change was not confirmed. Refresh before retrying.");
      if (current !== auditGeneration) return;
      await showCustomerActivity(account,cursors);
      byId("feedback").textContent = "Access updated and recorded in the audit log.";
    };
    const rename = document.createElement("input");
    rename.value = username;
    rename.maxLength = 96;
    rename.setAttribute("aria-label", "Customer username");
    const profile = document.createElement("div");
    profile.className = "actions";
    profile.append(rename, auditButton("Save username", () => mutation({action:"rename",username:rename.value},
      "Change this customer’s sign-in username? Their jobs, permissions and history stay with the account.")));
    outer.append(profile);
    const actions = document.createElement("div");
    actions.className = "actions";
    actions.append(auditButton("Revoke browser sessions", () => mutation({action:"revoke_sessions"},
      "Sign this account out of its browser sessions? Existing API tokens remain valid.")));
    actions.append(auditButton("Revoke consumer API tokens", () => mutation({action:"revoke_consumer_tokens"},
      "Revoke consumer tokens used by installed clients and integrations? Existing job records are preserved.")));
    outer.append(actions);
    outer.append(providerEnrollment(account, access, mutation));
    if (!access.disabled) outer.append(creditGrantForm(account, username));
    const heading = document.createElement("h3");
    heading.textContent = "Pool memberships";
    outer.append(heading);
    const pools = document.createElement("div");
    pools.className = "actions";
    for (const pool of access.pools) pools.append(auditButton("Remove " + pool, () => mutation({action:"pool",pool,grant:false},
      "Remove pool access? The coordinator will block new dispatches for that membership and request termination for affected exchange attempts.")));
    if (!access.pools.length) pools.textContent = "No pool memberships.";
    outer.append(pools);
    const poolName = document.createElement("input");
    poolName.placeholder = "Pool name";
    poolName.maxLength = 96;
    poolName.setAttribute("aria-label","Pool name to grant");
    outer.append(poolName,auditButton("Grant pool access",() => mutation({action:"pool",pool:poolName.value.trim(),grant:true},
      "Grant this customer access to the selected pool? Provider restrictions still apply.")));
    if (access.admission_limits) {
      const heading = document.createElement("h3");
      heading.textContent = "Admission limits";
      const controls = document.createElement("div");
      controls.className = "actions";
      const field = (label,value,max) => {
        const wrap = document.createElement("label");
        wrap.textContent = label + " ";
        const input = document.createElement("input");
        input.type = "number";
        input.min = 1;
        input.max = max;
        input.value = value;
        wrap.append(input);
        controls.append(wrap);
        return input;
      };
      const tasks = field("Outstanding tasks",access.admission_limits.outstanding_tasks,1000000);
      const schedules = field("Saved schedules",access.admission_limits.schedules,10000);
      controls.append(auditButton("Save admission limits",() => {
        if (!tasks.checkValidity() || !schedules.checkValidity() || !tasks.value || !schedules.value) {
          throw Error("Enter whole numbers within the displayed limits.");
        }
        return mutation({action:"admission_limits",outstanding_tasks:tasks.valueAsNumber,schedules:schedules.valueAsNumber},
          "Apply these limits to future submissions? Existing work and history are preserved.");
      }));
      outer.append(heading,controls);
    }
    for (const limit of access.spend_limits) {
      const form = document.createElement("div");
      form.className = "actions";
      const daily = document.createElement("input");
      const monthly = document.createElement("input");
      daily.inputMode = monthly.inputMode = "numeric";
      daily.value = limit.daily;
      monthly.value = limit.monthly;
      daily.setAttribute("aria-label",limit.asset + " daily cap in base units");
      monthly.setAttribute("aria-label",limit.asset + " monthly cap in base units");
      const label = document.createElement("span");
      label.textContent = limit.asset + " · Daily and monthly caps (base units)";
      form.append(label,daily,monthly,auditButton("Save spending limits",async () => {
        const amounts = [daily.value.trim(),monthly.value.trim()];
        const [d,m] = amounts.map(Number);
        if (amounts.some(amount=> !/^\d+$/.test(amount)) || !Number.isSafeInteger(d) || !Number.isSafeInteger(m) || d<0 || m<d) {
          throw Error("Enter nonnegative whole base units. The monthly cap must cover the daily cap.");
        }
        await mutation({action:"spend_limits",asset:limit.asset,daily:d,monthly:m},"Update spending limits for future reservations?");
      }));
      outer.append(form);
    }
    if (consoleSession?.scope === "admin" && access.administrator === false) {
      const incident = document.createElement("section");
      incident.className = "account-incident";
      const title = document.createElement("h3");
      title.textContent = "Suspected account compromise";
      const help = document.createElement("p");
      help.textContent = "Revoke browser sessions, customer API tokens and unused enrollment codes. The account stays suspended until you restore access. Review provider certificates separately.";
      incident.append(title, help, containCustomerButton(account,username,access,cursors));
      outer.append(incident);
    }
  }
  byId("customer-access-panel").replaceChildren(outer);
}

async function loadRecords(after = recordPages.at(-1), {preserveFleet = false} = {}) {
  const current = ++recordsGeneration;
  const capacity = adminPage === "capacity";
  const catalog = adminPage === "catalog";
  if (adminPage === "invitations") return openInvitations(current);
  const kind = byId("record-kind").value;
  const params = new URLSearchParams();
  if (!capacity && !catalog) {
    params.set("kind", kind);
    for (const [key, value] of Object.entries(recordFilters)) {
      if (value && key !== "context") params.set(key, value);
    }
  }
  if (capacity) {
    if (recordFilters.id) params.set("id",recordFilters.id);
    if (recordFilters.account) params.set("account",recordFilters.account);
    if (recordFilters.state) params.set("state",recordFilters.state);
    if (recordFilters.q) params.set("q",recordFilters.q);
  }
  if (catalog && after) {
    params.set("after", after.after);
    params.set("version", after.version);
  } else if (after) params.set("after", after);
  byId("next-records").hidden = byId("previous-records").hidden = true;
  const retainedFleet = capacity && preserveFleet && byId("records").querySelector("table");
  byId("record-count").textContent = retainedFleet ? "Refreshing fleet…" : "";
  if (!retainedFleet) {
    nextRecord = null;
    byId("records").textContent = capacity ? "Loading machines…" : "Loading records…";
  }
  byId("feedback").textContent = "";
  const path = capacity ? "/console/capacity" : catalog ? catalogPath : "/console/admin";
  const response = await request(`${path}?${params}`).catch(error => {
    if (!capacity || error.name === "AbortError") throw error;
    return null;
  });
  if (current !== recordsGeneration) return;
  if (response?.status === 401 || response?.status === 403) { signedOut(); return; }
  if (!response?.ok) {
    if (retainedFleet) {
      byId("record-count").textContent = "Refresh failed. Showing the last confirmed fleet snapshot.";
      byId("next-records").hidden = !nextRecord;
      byId("previous-records").hidden = recordPages.length === 1;
      return;
    }
    byId("records").textContent = "Records unavailable. Refresh to retry.";
    throw Error(capacity ? "Could not load provider capacity." : "Could not load records.");
  }
  const page = await response.json();
  if (current !== recordsGeneration) return;
  if (capacity) renderCapacity(page);
  else if (catalog) renderCatalog(page.records);
  else if (kind === "accounts") renderCustomers(page.records);
  else renderRecords(kind, page.records);
  nextRecord = page.next;
  const count = page.records.length;
  byId("record-count").textContent = count ? `Page ${recordPages.length} · ${count} ${count === 1 ? "record" : "records"}` : "";
  byId("next-records").hidden = !nextRecord;
  byId("previous-records").hidden = recordPages.length === 1;
}
function turnPage(pages) {
  closeRecordDetail();
  closeCustomerActivity();
  recordPages = pages;
  byId("record-title").focus();
  loadRecords().catch(showError);
}
byId("next-records").onclick = () => turnPage(recordPages.concat(nextRecord));
byId("previous-records").onclick = () => turnPage(recordPages.slice(0, -1));
// Each read owns its rows. Closing the dialog invalidates detached buttons
// and pending responses, including those from an earlier sign-in.
const setBrowserSessions = (() => {
  const open = byId("browser-sessions-open");
  const dialog = byId("browser-sessions");
  const list = byId("browser-sessions-list");
  const feedback = byId("browser-sessions-feedback");
  const refresh = byId("browser-sessions-refresh");
  const methods = new Map([["password","Password"],["client_token","Client token"]]);
  let visit = 0;

  function clear() {
    visit++;
    list.replaceChildren();
    feedback.textContent = "";
    refresh.disabled = false;
    list.setAttribute("aria-busy","false");
  }

  function sessionRow({id, method, current, issued_at, expires}, owner) {
    const label = methods.get(method);
    if (!label || typeof current !== "boolean" || !/^[a-f0-9]{8}(-[a-f0-9]{4}){3}-[a-f0-9]{12}$/.test(id)) throw Error();
    const row = document.createElement("li");
    row.setAttribute("data-session-id",id);
    const info = document.createElement("div");
    const name = document.createElement("strong");
    name.textContent = current ? "This session · " + label : label;
    const times = document.createElement("span");
    times.textContent = (issued_at ? "Issued " + formatDate(issued_at) : "Issue time unknown") + " · Expires " + formatDate(expires);
    const code = document.createElement("code");
    code.textContent = id;
    info.append(name,times,code);
    row.append(info);
    if (!current) {
      const revoke = document.createElement("button");
      revoke.type = "button";
      revoke.className = "secondary";
      revoke.textContent = "Revoke";
      revoke.setAttribute("aria-label","Revoke " + label + " session " + id);
      revoke.onclick = () => {
        if (owner !== visit || !dialog.open || refresh.disabled) return;
        if (window.confirm("Revoke this " + label.toLowerCase() + " session?\n" + id +
          "\n\nAll tabs and copies using it will need to sign in again. This session and all client tokens stay active.")) return load(id);
      };
      row.append(revoke);
    }
    return row;
  }

  async function load(id) {
    if (!dialog.open || open.hidden || refresh.disabled) return;
    const owner = ++visit;
    refresh.disabled = true;
    list.setAttribute("aria-busy","true");
    list.replaceChildren();
    feedback.textContent = id ? "Revoking session…" : "Loading sessions…";
    let result = "";
    if (id) {
      const response = await request("/console/browser-sessions/" + id + "/revoke","POST").catch(() => null);
      if (owner !== visit || !dialog.open) return;
      result = response?.status === 204 ? "Session revoked. " : "Revocation unconfirmed. Check the session list. ";
    }
    try {
      const response = await request("/console/browser-sessions");
      if (!response.ok) throw Error();
      const {sessions} = await response.json();
      if (owner !== visit || !dialog.open) return;
      if (!Array.isArray(sessions) || !sessions[0]?.current || sessions.slice(1).some(s => s.current)) throw Error();
      list.replaceChildren(...sessions.map(session => sessionRow(session,owner)));
      feedback.textContent = result + sessions.length + (sessions.length === 1 ? " active session" : " active sessions");
    } catch {
      if (owner === visit) feedback.textContent = result + "Unable to load sessions. Refresh to retry.";
    } finally {
      if (owner === visit && dialog.open) {
        refresh.disabled = false;
        list.setAttribute("aria-busy","false");
        if (id) feedback.focus();
      }
    }
  }
  open.onclick = () => {
    if (open.hidden || dialog.open) return;
    dialog.showModal();
    return load();
  };
  refresh.onclick = () => load();
  byId("browser-sessions-close").onclick = () => dialog.close();
  dialog.onclose = () => {
    if (dialog.open) return;
    clear();
    if (!open.hidden) open.focus();
  };
  return session => {
    open.hidden = !(session?.scope === "admin" || (session?.scope === "consumer" && session.can_issue_client_token === true));
    if (open.hidden) {
      if (dialog.open) dialog.close();
      clear();
    }
  };
})();

// A settings visit owns its requests. A late response must never repopulate a
// hidden panel or reveal credentials to the next user of this browser.
const setClientTokenPanel = (() => {
  const access = byId("client-token-access");
  const issue = byId("issue-client-token");
  const refresh = byId("refresh-client-tokens");
  const hide = byId("hide-client-token");
  const list = byId("client-tokens");
  const summary = byId("client-tokens-summary");
  const feedback = byId("client-token-feedback");
  const scopes = new Map([["consumer_read","Read-only"],["consumer","Job access"]]);
  const sources = new Map([["password","Password sign-in"],["oidc","OIDC"],["operator","Operator"]]);
  let visit;
  let shownId;
  function clearSecret() {
    shownId = null;
    byId("client-credential").hidden = true;
    byId("client-token").value = "";
    byId("client-token-expiry").textContent = "";
  }
  function busy(value) {
    issue.disabled = access.disabled = refresh.disabled = value;
    for (const button of list.querySelectorAll("button")) button.disabled = value;
    list.setAttribute("aria-busy", String(value));
  }
  function tokenTime(value) {
    if (!value || !Number.isFinite(Date.parse(value))) return "Not recorded";
    const time = document.createElement("time");
    time.dateTime = value;
    time.textContent = new Date(value).toLocaleString();
    return time;
  }
  function tokenRow({id, scope, source, issued_at, expires}) {
    const row = document.createElement("li");
    const info = document.createElement("div");
    const label = document.createElement("strong");
    label.textContent = scopes.get(scope) + " · " + (sources.get(source) ?? "Unknown source");
    const identifier = document.createElement("code");
    identifier.textContent = id;
    const dates = document.createElement("span");
    dates.className = "subtle";
    dates.append("Issued ",tokenTime(issued_at)," · Expires ",tokenTime(expires));
    info.append(label,identifier,dates);
    const revoke = document.createElement("button");
    revoke.className = "secondary";
    revoke.type = "button";
    revoke.textContent = "Revoke";
    revoke.setAttribute("aria-label","Revoke " + scopes.get(scope) + " token " + id);
    const owner = visit;
    revoke.onclick = () => {
      if (owner !== visit || revoke.disabled) return;
      if (!window.confirm("Revoke " + label.textContent + " token?\n" + id +
        "\n\nClients using this token will need a new token. Other tokens and existing jobs stay active. This cannot be undone.")) return;
      return update("revoke",id);
    };
    row.append(info,revoke);
    return row;
  }
  async function inventory(owner) {
    summary.textContent = "Checking active tokens…";
    try {
      const response = await request("/console/client-tokens");
      if (!response.ok) throw Error();
      const {tokens,limit} = await response.json();
      if (visit !== owner) return;
      if (!Number.isSafeInteger(limit) || limit < 1 || !Array.isArray(tokens) ||
          !tokens.every(t => uuidPattern.test(t.id) && scopes.has(t.scope))) throw Error();
      if (shownId && !tokens.some(t => t.id === shownId)) clearSecret();
      list.replaceChildren(...tokens.map(tokenRow));
      summary.textContent = tokens.length + " of " + limit + " token slots used." +
        (tokens.length >= limit ? " Revoke a token or wait for one to expire before generating another." : "");
    } catch {
      if (visit !== owner) return;
      list.replaceChildren();
      summary.textContent = "Active tokens unavailable. Refresh tokens to retry or sign in again with your password.";
    }
  }
  async function update(action, id) {
    const owner = visit;
    if (!owner || owner.pending) return;
    owner.pending = true;
    busy(true);
    feedback.textContent = "";
    try {
      if (action === "issue") {
        clearSecret();
        const query = new URLSearchParams({access:access.value});
        const response = await request("/console/client-token?" + query, "POST");
        if (visit !== owner) return;
        if (response.status === 429) {
          feedback.textContent = "Token limit reached. Revoke an unused token or wait for one to expire.";
        } else {
          if (!response.ok) throw Error();
          const credential = await response.json();
          if (visit !== owner) return;
          if (!uuidPattern.test(credential.id) || !scopes.has(credential.scope) ||
              typeof credential.token !== "string" || !credential.token) throw Error();
          shownId = credential.id;
          byId("client-token").value = credential.token;
          byId("client-token-expiry").textContent = scopes.get(credential.scope) + " · ID " + shownId +
            " · Expires " + new Date(credential.expires).toLocaleString() +
            ". Save it privately now. Hiding it or leaving Settings clears this copy.";
          byId("client-credential").hidden = false;
        }
      } else if (action === "revoke") {
        const response = await request("/console/client-tokens/" + id + "/revoke","POST");
        if (visit !== owner) return;
        if (response.status !== 204) throw Error();
        if (id === shownId) clearSecret();
        feedback.textContent = "Token " + id + " is no longer active.";
      }
      await inventory(owner);
    } catch {
      if (visit !== owner) return;
      feedback.textContent = (action === "issue" ? "Token creation" : "Revocation") +
        " could not be confirmed. Check the active token list before trying again.";
      await inventory(owner);
    } finally {
      if (visit === owner) {
        owner.pending = false;
        busy(false);
        if (action === "revoke" && document.activeElement === document.body) refresh.focus();
      }
    }
  }
  access.onchange = clearSecret;
  hide.onclick = () => { clearSecret(); issue.focus(); };
  issue.onclick = () => update("issue");
  refresh.onclick = () => update("refresh");
  return visible => {
    if (visible && consoleSession?.scope === "consumer" && !byId("desktop").hidden) {
      visit ??= {};
      return update("refresh");
    }
    if (!visit) return;
    visit = null;
    clearSecret();
    access.value = "read_only";
    list.replaceChildren();
    feedback.textContent = summary.textContent = "";
    busy(false);
  };
})();

if (!adminEntry) request("/console/settings", "GET", null, null, true).then(async response => {
  if (response.ok) authState = {...authState, signup:(await response.json()).signup === true};
  if (!byId("signin").hidden && renderSignIn) renderSignIn(authState);
}).catch(() => {});
