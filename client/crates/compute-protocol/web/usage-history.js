(() => {
  "use strict";

  const uuid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i;
  const keys = ["job", "role", "asset", "from", "through"];
  const utc = new Intl.DateTimeFormat(undefined,{dateStyle:"medium",timeStyle:"short",timeZone:"UTC"});

  function assignmentTime(value) {
    return Number.isFinite(Date.parse(value)) ? utc.format(new Date(value)) + " UTC" : "Assignment time unavailable";
  }

  function node(tag, text, className) {
    const element = document.createElement(tag);
    if (text) element.textContent = text;
    if (className) element.className = className;
    return element;
  }

  function jobIdentity(row, workload) {
    const identity = node("div", null, "usage-entry usage-job-identity");
    const title = node("strong");
    title.append(node("bdi", row.job_label || workload));
    identity.append(title);
    if (row.job_label) identity.append(node("small", workload, "subtle"));
    if (uuid.test(row.job ?? "")) identity.append(node("small", "Job " + row.job.slice(0, 8), "subtle"));
    if (uuid.test(row.machine_id ?? "")) {
      const machine = node("small", "Machine ", "subtle");
      machine.append(node("bdi", displayMachine(row.machine_id, row.machine_label)));
      identity.append(machine);
    }
    identity.append(node("small", assignmentTime(row.issued), "subtle"));
    return identity;
  }

  function writeFilters(url, criteria) {
    for (const key of [...keys,"q","machine"]) url.searchParams.delete(key);
    for (const [key, value] of criteria) url.searchParams.set(key, value);
  }

  function displayMachine(id, label) {
    return label || id.slice(0, 8);
  }

  function machineValue(row) {
    if (!uuid.test(row.machine_id ?? "")) return [];
    return [["Machine", node("bdi", displayMachine(row.machine_id, row.machine_label))], ["Machine ID",row.machine_id]];
  }

  function button(text, type = "button", className = "secondary") {
    const element = node("button", text, className);
    element.type = type;
    return element;
  }

  function input(type, options = {}) {
    return Object.assign(node("input"), { type, ...options });
  }

  function select(options) {
    const element = node("select");
    for (const [value, label] of options) element.add(new Option(label, value));
    return element;
  }

  function mount(container, { list, exportCsv, render, initial, onApply, cpuTime, amount }) {
    const machinePanel = node("section", null, "machine-usage-scope");
    const machineHeading = node("h4");
    const clearMachine = button("Clear machine filter");
    const machineHeader = node("div", null, "machine-usage-header");
    const machineTotals = node("div");
    machineHeading.id = container.id + "-machine-title";
    machinePanel.setAttribute("aria-labelledby", machineHeading.id);
    machineHeader.append(machineHeading, clearMachine);
    machinePanel.append(machineHeader, machineTotals);
    let machineId = initial?.get("machine")?.toLowerCase() || "";
    const form = node("form", null, "usage-filters");
    form.setAttribute("aria-label", "Filter usage");
    const fields = {
      job: input("search", { autocomplete:"off", spellcheck:false, maxLength:128, placeholder:"Search by name or ID" }),
      role: select([["","All roles"], ["consumer","Job owner"], ["provider","Provider"]]),
      asset: select([["","All funding types"], ["owner","Owner-only"], ["contribution","Contribution credits"], ["purchased-usd","Purchased compute (USD)"]]),
      from: input("date", { min:"0001-01-01", max:"9999-12-31" }),
      through: input("date", { min:"0001-01-01", max:"9999-12-31" }),
    };
    const status = node("p", null, "subtle usage-search-status");
    const dateHint = node("p", "Dates refer to assignment time in UTC. Both dates are included.", "subtle usage-date-hint");
    status.id = container.id + "-status";
    dateHint.id = container.id + "-dates";
    status.setAttribute("role", "status");
    status.tabIndex = -1;
    const paging = node("nav", null, "pages usage-search-pages");
    paging.setAttribute("aria-label", "Usage history pages");
    const labels = ["Job name or ID", "Account role", "Funding type", "From (UTC)", "Through (UTC)"];
    for (const [index, key] of keys.entries()) {
      const field = fields[key];
      const label = node("label", labels[index], "usage-filter-" + key);
      field.name = key;
      field.value = initial?.get(key) ?? (key === "job" ? initial?.get("q") : null) ?? "";
      if (field.type === "date") field.setAttribute("aria-describedby", dateHint.id);
      label.append(field);
      form.append(label);
    }

    const actions = node("div", null, "actions usage-filter-actions");
    const submit = button("Search usage", "submit", "primary");
    const reset = button("Clear filters");
    const refresh = button("Refresh usage");
    const download = button("Export all matches (CSV)");
    const exportStatus = node("p", null, "subtle usage-export-status");
    exportStatus.id = container.id + "-export-status";
    exportStatus.setAttribute("role", "status");
    download.setAttribute("aria-describedby", exportStatus.id);
    const resultsToolbar = node("div", null, "usage-results-toolbar");
    resultsToolbar.append(status, download);
    actions.append(submit, reset, refresh);
    form.append(dateHint, actions);
    container.replaceChildren(machinePanel, form, resultsToolbar, exportStatus, paging);
    let applied = new URLSearchParams();
    let pages = [null];
    let shown = false;
    let controller;
    let checking = false;
    let hasMatches = false;
    let exportRequest;

    function read() {
      const criteria = new URLSearchParams(keys.flatMap(key => {
        const value = fields[key].value.trim();
        if (!value) return [];
        if (key !== "job") return [[key, value]];
        return uuid.test(value) ? [["job", value.toLowerCase()]] : [["q", value]];
      }));
      if (machineId) criteria.set("machine", machineId);
      return criteria;
    }

    function renderMachine(result, selected = applied.get("machine")) {
      machinePanel.hidden = !selected;
      machineHeading.replaceChildren("Machine usage");
      machineTotals.replaceChildren();
      if (!selected) return;
      const machine = result?.machine;
      if (machine?.id !== selected) return;
      machineHeading.append(" · ", node("bdi", displayMachine(machine.id, machine.label)));
      const id = node("p", null, "subtle machine-usage-id");
      id.append(node("code", machine.id));
      const totals = result.totals;
      if (!totals) { machineTotals.append(id); return; }
      const summary = node("dl", null, "machine-usage-metrics");
      const metrics = [
        ["Matching usage entries", totals.entries.toLocaleString()],
        ["Measured CPU time", totals.cpu_us == null ? "Unavailable" : cpuTime(totals.cpu_us)],
      ];
      for (const settlement of totals.settled_earnings) {
        const credit = settlement.asset === "contribution";
        metrics.push([credit ? "Settled contribution credits" : "Settled provider payable (USD)", amount(settlement.base_units, settlement.asset)]);
      }
      for (const [label,value] of metrics) {
        const cell = node("div");
        cell.append(node("dt",label),node("dd",value));
        summary.append(cell);
      }
      machineTotals.append(id,summary);
      if (totals.cpu_reported < totals.entries) {
        machineTotals.append(node("p", `CPU time reported for ${totals.cpu_reported} of ${totals.entries} entries.`, "subtle"));
      }
      if (totals.settled_earnings.length === 0) {
        machineTotals.append(node("p", "No settled earnings in these matches.", "subtle"));
      }
    }

    function validate() {
      const {from, through} = fields;
      through.setCustomValidity(from.value && through.value && from.value > through.value
        ? "Choose a through date on or after the from date." : "");
    }

    function updateActions() {
      const draft = read();
      reset.disabled = !draft.size && !applied.size;
      download.disabled = checking || !hasMatches || Boolean(exportRequest) || String(draft) !== String(applied);
    }

    function cancelExport() {
      exportRequest?.abort();
      exportRequest = null;
      exportStatus.textContent = "";
    }

    async function load(criteria = applied, nextPages = pages, focusPage = false) {
      controller?.abort();
      cancelExport();
      const request = new AbortController();
      controller = request;
      const changed = String(criteria) !== String(applied);
      applied = criteria;
      pages = nextPages;
      const page = pages.length;
      const params = new URLSearchParams(criteria);
      if (pages.at(-1)) params.set("after", pages.at(-1));
      if (changed) {
        shown = false;
        hasMatches = false;
        paging.replaceChildren();
        renderMachine(null);
        render(null, Boolean(criteria.size));
      }
      checking = true;
      updateActions();
      status.textContent = "Checking usage…";
      const timeout = setTimeout(() => request.abort(), 12000);
      try {
        const result = await list(params, request.signal);
        if (controller !== request) return;
        if (request.signal.aborted || !Array.isArray(result?.usage)) throw Error("Incomplete usage response.");
        shown = true;
        const rows = result.usage;
        hasMatches = rows.length > 0;
        renderMachine(result);
        render(rows, Boolean(criteria.size));
        const controls = [];
        if (page > 1) {
          const previous = button("Previous page");
          previous.onclick = () => load(criteria, nextPages.slice(0, -1), true);
          controls.push(previous);
        }
        if (uuid.test(result.next_after ?? "")) {
          const next = button("Next page");
          next.onclick = () => load(criteria, [...nextPages, result.next_after], true);
          controls.push(next);
        }
        const restoreFocus = focusPage && paging.contains(document.activeElement);
        paging.replaceChildren(...controls);
        status.textContent = `Checked ${new Date().toLocaleTimeString()} · Page ${page} · ${rows.length} ${rows.length === 1 ? "entry" : "entries"}`;
        if (restoreFocus) status.focus();
      } catch (error) {
        if (controller !== request) return;
        if ([401,403,404,410].includes(error.status)) {
          shown = false;
          hasMatches = false;
          paging.replaceChildren();
          renderMachine(null);
          render(null, Boolean(criteria.size));
        }
        if ([401,403].includes(error.status)) {
          status.textContent = "Usage access is unavailable. Check your sign-in before retrying.";
        } else if (error.status === 404 && page > 1) {
          status.textContent = "This page is no longer available. Return to the first page.";
          const restart = button("First page");
          restart.onclick = () => load(criteria, [null], true);
          paging.append(restart);
        } else if (error.status === 404 && criteria.has("machine")) {
          status.textContent = "This machine is unavailable to your account. Clear the machine filter to see account usage.";
        } else {
          status.textContent = shown
            ? "Could not refresh usage. Showing the last loaded page. Try Refresh usage again."
            : "Could not load usage. Try Refresh usage again.";
        }
      } finally {
        clearTimeout(timeout);
        if (controller === request) {
          checking = false;
          updateActions();
        }
      }
    }

    async function prepareCsv() {
      if (download.disabled) return;
      const request = new AbortController();
      exportRequest = request;
      updateActions();
      exportStatus.textContent = "Preparing the matching usage entries…";
      const timeout = setTimeout(() => request.abort(), 25000);
      try {
        const csv = await exportCsv(new URLSearchParams(applied), request.signal);
        if (exportRequest !== request || !container.isConnected || container.closest("[hidden]")) return;
        if (request.signal.aborted || csv.type.split(";")[0] !== "text/csv" || !csv.size) {
          throw Error("The pool did not return a usage CSV.");
        }
        const url = URL.createObjectURL(csv);
        const link = node("a");
        link.href = url;
        link.download = "compute-pool-usage.csv";
        link.click();
        setTimeout(() => URL.revokeObjectURL(url), 1000);
        exportStatus.textContent = "CSV ready. Check your browser downloads.";
      } catch (error) {
        if (exportRequest !== request) return;
        if ([401,403].includes(error.status)) {
          shown = false;
          hasMatches = false;
          paging.replaceChildren();
          renderMachine(null);
          render(null, Boolean(applied.size));
          exportStatus.textContent = "Usage access is unavailable. Check your sign-in before retrying.";
        } else {
          exportStatus.textContent = error.status === 422 ? error.message : "Could not prepare the usage CSV. Try exporting again.";
        }
      } finally {
        clearTimeout(timeout);
        if (exportRequest === request) {
          exportRequest = null;
          updateActions();
        }
      }
    }

    function apply() {
      validate();
      if (!form.reportValidity()) {
        status.textContent = "Check the highlighted filter before searching.";
        return;
      }
      const criteria = read();
      onApply?.(criteria);
      return load(criteria, [null]);
    }

    form.addEventListener("input", () => {
      validate();
      cancelExport();
      updateActions();
      if (String(read()) !== String(applied)) exportStatus.textContent = "Search to apply your changes before exporting.";
    });
    form.addEventListener("submit", event => { event.preventDefault(); void apply(); });
    reset.onclick = () => {
      for (const field of Object.values(fields)) field.value = "";
      machineId = "";
      fields.job.focus();
      return apply();
    };
    clearMachine.onclick = () => {
      machineId = "";
      fields.job.focus();
      return apply();
    };
    refresh.onclick = () => load();
    download.onclick = prepareCsv;
    renderMachine(null, machineId);
    updateActions();
    return {
      open() { return shown || applied.size ? load() : apply(); },
      forJob(id) {
        for (const field of Object.values(fields)) field.value = "";
        machineId = "";
        fields.job.value = id;
        return apply();
      },
      forMachine(id) {
        for (const field of Object.values(fields)) field.value = "";
        machineId = id;
        return apply();
      },
    };
  }

  function creditCarryFields(row) {
    if (row.tariff?.asset !== "contribution" || !["cpu-v2","cpu-v3"].includes(row.tariff.meter) || row.hold_state !== "settled") return [];
    const fraction = value => {
      if (typeof value !== "string" || !/^[0-9]{1,6}$/.test(value)) return "Unavailable";
      const decimal = value.padStart(6,"0").replace(/0+$/, "");
      return (decimal ? "0." + decimal : "0") + " microcredits";
    };
    return [
      ["Fraction from earlier jobs", fraction(row.cpu_carry_in)],
      ["Fraction carried forward", fraction(row.cpu_carry_out)],
    ];
  }

  // The registration award is already included in the journal's grant total.
  // On older coordinators only the combined amount is known.
  function creditGrantFields(activity) {
    const total = activity.granted_base_units;
    const bonus = activity.registration_bonus_base_units;
    if (typeof total !== "string" || !/^\d+$/.test(total)) return [["Grants", null]];
    if (!["0","10000000"].includes(bonus) || BigInt(bonus) > BigInt(total)) return [["Grants", total]];
    const previous = BigInt(total) - BigInt(bonus);
    const fields = [["Registration bonus", bonus]];
    if (previous > 0n) fields.push(["Earlier grants", String(previous)]);
    return fields;
  }

  function renderCreditActivity(container, wallet, format) {
    const activity = wallet?.credit_activity;
    let panel = container.querySelector(".credit-activity");
    if (!activity) {
      panel?.remove();
      return;
    }
    if (!panel) {
      panel = node("details", null, "credit-activity");
      panel.append(
        node("summary", "How your credit balance adds up"),
        node("p", "Registration bonus and earlier grants plus earnings, minus settled spending. Reserved credits count toward the total until the job settles or the reservation is released.", "subtle"),
        node("dl", null, "machine-usage-metrics"),
      );
      container.append(panel);
    }

    const amounts = panel.querySelector("dl");
    amounts.replaceChildren();
    for (const [label, value] of [
      ...creditGrantFields(activity),
      ["Earned", activity.earned_base_units],
      ["Spent", activity.spent_base_units],
      ["Total balance", wallet.balance_base_units],
    ]) {
      const item = node("div");
      item.append(node("dt", label), node("dd", value == null ? "Unknown" : format(value, wallet.asset)));
      amounts.append(item);
    }
  }

  window.poolUsageHistory = { creditCarryFields, creditGrantFields, jobIdentity, machineValue, mount, renderCreditActivity, writeFilters };
})();
