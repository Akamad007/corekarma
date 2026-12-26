"use strict";

const attemptActivity = (() => {
  function cancellationControl({button, notice, refreshButton, isCurrent, write, refresh}) {
    let available = false;
    let reviewing = false;
    let pending;
    let epoch = 0;

    function announce(message, uncertain = false) {
      notice.textContent = message;
      notice.hidden = !message;
      notice.dataset.uncertain = String(uncertain);
    }
    function paintButton() {
      const enabled = available && !reviewing && !pending;
      button.setAttribute("aria-disabled", String(!enabled));
      button.hidden = (!available || pending?.recorded) && document.activeElement !== button;
    }
    function update(detail, canRequest) {
      available = canRequest;
      if (pending && (detail?.cancelled === true || detail?.cancelled === false && !pending.recorded)) {
        if (detail.cancelled) announce("");
        else if (pending.error) announce(pending.error);
        else if (!canRequest) announce("There is no remaining work to cancel.");
        else announce("The pool has no cancellation on record as of this check. Review the current state before requesting it again.");
        pending = undefined;
      }
      paintButton();
    }
    function clear() {
      ++epoch;
      available = reviewing = false;
      pending = undefined;
      announce("");
      paintButton();
    }
    button.addEventListener("blur",paintButton);
    button.onclick = async () => {
      if (!available || reviewing || pending ||
          !window.confirm("Request cancellation? Running tasks may take time to stop. Uncollected results may become unavailable.")) return;
      const operation = ++epoch;
      const focused = document.activeElement === button;
      reviewing = true;
      paintButton();
      announce("Checking whether the pool recorded cancellation…");
      const timeout = new AbortController();
      const deadline = setTimeout(() => timeout.abort(),8000);
      let receipt;
      let refusal;
      try {
        receipt = await write(timeout.signal);
      } catch (error) {
        if ([400,401,403,404,409,422,429].includes(error.status)) refusal = error.message;
      } finally {
        clearTimeout(deadline);
      }
      if (!isCurrent() || operation !== epoch) return;
      const recorded = receipt?.cancel_requested === true;
      const noWork = receipt?.outcome === "nothing_to_cancel";
      pending = {recorded,error:refusal};
      if (recorded || noWork) available = false;
      paintButton();
      await refresh();
      if (!isCurrent() || operation !== epoch) return;
      reviewing = false;
      if (pending) {
        if (recorded) announce("Cancellation recorded. Refresh tasks to check whether the provider has stopped.");
        else if (noWork) announce("There is no remaining work to cancel. Refresh tasks to see the latest status.");
        else announce((refusal || "Cancellation could not be confirmed.") + " Refresh tasks to check its status.", !refusal);
      }
      paintButton();
      if (focused && (!available || pending) && [button,document.body].includes(document.activeElement)) {
        refreshButton.focus();
      }
    };
    paintButton();
    return {update,clear};
  }

  const milestones = [
    {key:"assigned", label:"Assigned"},
    {key:"started", label:"Started", since:"assigned", span:"to start"},
    {key:"output_available", label:"Output available", since:"started", span:"from start"},
    {key:"transfer_observed", label:"Output transfer recorded"},
    {key:"result.received", label:"Output verified", since:"output_available", span:"after availability"},
    {key:"result.pickup_expired", label:"Pickup window closed"},
    {key:"result.lost", label:"Output reported lost"},
    {key:"result.copy_lost", label:"Provider copy reported lost"},
    {key:"attempt.pool_withdrawn", label:"Pool access withdrawn"},
    {key:"attempt.account_disabled", label:"Account access suspended"},
    {key:"attempt.fenced", label:"Assignment invalidated"},
    {key:"attempt.termination_confirmed", label:"Provider stop confirmed"},
  ];
  const dateTime = new Intl.DateTimeFormat(undefined,{
    month:"short",day:"numeric",year:"numeric",
    hour:"numeric",minute:"2-digit",second:"2-digit",timeZoneName:"short",
  });
  const number = new Intl.NumberFormat(undefined,{maximumFractionDigits:2});

  function instant(value) {
    return typeof value === "string" ? Date.parse(value) : NaN;
  }

  function timestamp(value) {
    const at = instant(value);
    if (!Number.isFinite(at)) return null;
    const when = document.createElement("time");
    when.dateTime = value;
    when.textContent = dateTime.format(at);
    return when;
  }

  function elapsed(ms) {
    if (ms === 0) return "<1 ms";
    if (ms < 1000) return number.format(ms) + " ms";
    if (ms < 60_000) return number.format(ms / 1000) + " s";
    const seconds = Math.floor(ms / 1000);
    return [[Math.floor(seconds / 86400),"d"],[Math.floor(seconds / 3600) % 24,"h"],
      [Math.floor(seconds / 60) % 60,"m"],[seconds % 60,"s"]]
      .filter(([value]) => value).slice(0,2).map(([value,unit]) => number.format(value) + " " + unit).join(" ");
  }

  const percent = new Intl.NumberFormat(undefined,{style:"percent",maximumFractionDigits:1});
  function cpuQuota({cpu_us, resources, started_at, result_available_at}) {
    const label = "CPU quota used (estimate)";
    const quota = resources?.cpu_millis;
    if (!Number.isSafeInteger(cpu_us) || cpu_us < 0 || !Number.isSafeInteger(quota) || quota <= 0)
      return [label,"Unavailable · CPU measurement or quota missing"];
    const durationMs = instant(result_available_at) - instant(started_at);
    if (!Number.isFinite(durationMs) || durationMs <= 0)
      return [label,"Unavailable · Start or output timing missing or invalid"];
    // Milliseconds times millicores is reserved CPU time in microseconds.
    const fraction = cpu_us / (durationMs * quota);
    if (fraction > 1) return [label,"Unavailable · CPU usage and observed timing disagree"];
    const display = fraction > 0 && fraction < .001 ? "<" + percent.format(.001) : percent.format(fraction);
    return [label,display + " · From start to output availability"];
  }
  function gpuMemoryMessage(issue) {
    const board = Number.isSafeInteger(issue.vram_gib) ? ` on a ${issue.vram_gib} GiB GPU` : "";
    const deadline = timestamp(issue.deadline)?.textContent;
    const wait = deadline ? ` until ${deadline}` : "";
    const explanation = {
      waiting_same_vram:`Waiting${wait} for a different GPU with the same memory.`,
      waiting_larger_vram:`Waiting${wait} for an approved GPU with more memory.`,
      retry_deadline:"No eligible GPU was assigned before the retry deadline.",
      spending_cap:"The remaining spending cap cannot cover another attempt.",
      no_approved_retry_board:"The submission does not authorize a larger GPU for the next retry.",
      retries_exhausted:"The task has no automatic retries left.",
    }[issue.outcome];
    const next = ["retry_deadline","spending_cap","no_approved_retry_board","retries_exhausted"].includes(issue.outcome)
      ? " Reduce memory demand or submit a new job with an eligible larger GPU." : "";
    const attempts = Number.isSafeInteger(issue.attempts_used) && Number.isSafeInteger(issue.attempt_limit)
      ? ` Attempts used: ${issue.attempts_used} of ${issue.attempt_limit}.` : "";
    return `GPU ran out of memory${board}.` + (explanation ? " " + explanation : "") + attempts + next;
  }
  function gpuUsageFields(row, formatTime) {
    const usage = row.gpu_usage;
    if (!usage) {
      return row.resources?.gpus && !row.gpu_memory_failure
        ? [["Estimated GPU-active time","Not recorded"]] : [];
    }
    const {allocated_us:allocated, covered_us:covered, active_pct_us:active} = usage;
    if (![allocated,covered,active].every(n => Number.isSafeInteger(n) && n >= 0)
        || covered > allocated || active > covered * 100) {
      return [["GPU telemetry","Invalid measurement"]];
    }
    const seconds = (active / 100_000_000).toFixed(8).replace(/\.?0+$/, "");
    return [
      ["GPU device",usage.uuid],
      ["Allocated GPU time",formatTime(allocated)],
      ["Estimated GPU-active time",covered
        ? seconds + " s" + (covered < allocated ? " over measured intervals" : "") : "Unknown"],
      ["Telemetry coverage",formatTime(covered) + " measured · " + formatTime(allocated - covered) + " unknown"],
    ];
  }

  function gpuFailureFields(issue, amount) {
    if (issue?.code !== "gpu_memory_exhausted") return [];
    const charge = issue.billing_status === "settled"
      ? amount(issue.charge_base_units,issue.asset) : "No charge";
    const coverage = issue.gpu_coverage_us > 0 ? [
      ["Estimated GPU-active time", number.format(issue.gpu_active_pct_us / 100_000_000) + " s"],
      ["GPU telemetry covered time", number.format(issue.gpu_coverage_us / 1_000_000) + " s"],
    ] : [["Estimated GPU-active time","Unavailable · No covered telemetry"]];
    return [["Workload outcome",gpuMemoryMessage(issue)],
      ["Usable GPU memory",number.format(issue.usable_vram_mib) + " MiB"],
      ...coverage,["Overflow attempt charge",charge]];
  }
  function gpuOverflowTerms(quote, pricingRows, amount) {
    const terms = quote?.gpu_overflow;
    if (!terms) return "";
    const pricing = terms.charge_verified_usage
      ? "Verified usage may be charged when an attempt runs out of GPU memory."
      : "GPU memory overflow attempts have no charge.";
    const boards = (pricingRows ?? []).map(row => `${row.reference_board.model} (${row.reference_board.vram_gib} GiB) at ${amount(row.gpu_rate,quote.asset)} per estimated GPU-active second`);
    const boardPrices = boards.length ? ` Approved alternate rates include ${boards.join(", ")}.` : "";
    return pricing + " The first retry waits for a different GPU with the same memory. A final retry requires an approved GPU with more memory. The spending cap covers all attempts." + boardPrices;
  }
  function render(known) {
    const stamps = milestones.map(stage => ({...stage, at:instant(known[stage.key])}))
      .filter(stage => Number.isFinite(stage.at)).sort((a,b) => a.at - b.at);
    if (!stamps.length) return null;
    const list = document.createElement("ol");
    list.className = "attempt-milestones";
    list.setAttribute("aria-label","Attempt timeline");
    for (const {key,label,at,since,span} of stamps) {
      const item = document.createElement("li");
      item.dataset.milestone = key;
      item.append(label,timestamp(known[key]));
      const start = instant(known[since]);
      if (since && Number.isFinite(start) && at >= start) {
        const detail = document.createElement("small");
        detail.textContent = elapsed(at - start) + " " + span;
        item.append(detail);
      }
      list.append(item);
    }
    return list;
  }

  function taskIssue(task, {canRunMissed = false, compact = false} = {}) {
    if (task.issue?.code === "gpu_memory_exhausted") return gpuMemoryMessage(task.issue);
    const rerun = canRunMissed ? " Choose Run failed or missed tasks to review a new run." : "";
    if (task.state === "expired") {
      const deadline = timestamp(task.start_deadline)?.textContent;
      const missed = deadline ? "Missed the start deadline of " + deadline + "." : "Missed the start deadline.";
      return missed + rerun;
    }
    if (task.state === "completed_uncollected") {
      if (compact) return "Pickup closed without a verified result.";
      return "Pickup closed without a verified result. The provider can delete the output." + rerun;
    }
    if (task.state === "failed") {
      if (task.issue?.code === "attempt.fenced") {
        if (compact) return "Provider assignment expired.";
        return "The provider assignment expired before a result was accepted. Open the last attempt for stop status." + rerun;
      }
      if (task.issue?.code === "result.lost") {
        if (compact) return "Output reported lost.";
        return "The provider reported it could not recover the output. This task has no automatic retries left." + rerun;
      }
      const fallback = (task.attempt_history?.length || task.attempt)
        ? "No cause is available here. Check the attempt history for recorded events."
        : "No attempt history is available for this task.";
      return fallback + rerun;
    }
    if (task.state === "accepted" && task.issue?.code === "result.copy_lost") {
      if (compact) return "Provider copy reported lost.";
      return "The provider reported losing its copy. Open your saved result if you have one.";
    }
    return "";
  }

  const taskNumberPattern = "[1-9][0-9]{0,3}|10000";
  function taskNumber(value) {
    if (new RegExp("^(?:" + taskNumberPattern + ")$").test(value)) return Number(value);
    return null;
  }
  function taskLookup(onFind, initialNumber) {
    const form = document.createElement("form");
    form.className = "task-lookup";
    const label = document.createElement("label");
    label.textContent = "Task number";
    const input = document.createElement("input");
    input.name = "task_number";
    input.inputMode = "numeric";
    input.autocomplete = "off";
    input.placeholder = "e.g. 8029";
    input.pattern = taskNumberPattern;
    input.title = "Enter a whole number from 1 to 10000";
    input.required = true;
    input.value = initialNumber ?? "";
    label.append(input);
    const submit = document.createElement("button");
    submit.type = "submit";
    submit.className = "secondary";
    submit.textContent = "Find task";
    const status = document.createElement("p");
    status.className = "subtle task-lookup-status";
    status.setAttribute("role","status");
    status.hidden = true;
    form.append(label,submit,status);
    let request = 0;
    form.addEventListener("submit",async event => {
      event.preventDefault();
      const number = taskNumber(input.value);
      if (number === null) return;
      const current = ++request;
      status.hidden = false;
      status.textContent = "Looking up task " + number + "…";
      const updated = await onFind(number);
      if (current !== request || !form.isConnected) return;
      status.hidden = updated;
      status.textContent = updated ? "" : "Task lookup could not refresh. Try again.";
    });
    return form;
  }
  function evidenceReader({status,results,isCurrent,load,paint,signInHint}) {
    let controller;
    let displayed;
    function clear() {
      controller?.abort();
      controller = null;
      displayed = null;
      status.textContent = "";
      status.dataset.error = "false";
      results.removeAttribute("aria-busy");
      results.replaceChildren();
    }
    async function read(selection, trigger) {
      controller?.abort();
      const request = new AbortController();
      controller = request;
      const current = () => controller === request && isCurrent() && results.isConnected;
      if (displayed?.attempt !== selection.attempt) {
        displayed = null;
        results.replaceChildren();
      }
      const timer = setTimeout(() => request.abort(),8000);
      results.setAttribute("aria-busy","true");
      status.dataset.error = "false";
      status.textContent = "Loading " + selection.label + "…";
      try {
        const data = await load(selection,request.signal);
        if (!current()) return;
        if (request.signal.aborted) throw Error("Attempt evidence request expired");
        const {heading,content} = paint(data,selection);
        heading.tabIndex = -1;
        const moveFocus = document.activeElement === trigger;
        results.replaceChildren(...content);
        displayed = selection;
        status.textContent = "";
        if (moveFocus) heading.focus();
      } catch (error) {
        if (!current()) return;
        status.dataset.error = "true";
        if ([401,403,404,410].includes(error.status)) {
          if (results.contains(document.activeElement)) status.focus();
          displayed = null;
          results.replaceChildren();
          status.textContent = error.status === 401 ? signInHint : "This attempt is unavailable to your account.";
        } else {
          const retained = displayed ? " Still showing " + displayed.label + "." : "";
          status.textContent = "Could not load " + selection.label + "." + retained + " Use the same control to retry.";
        }
      } finally {
        clearTimeout(timer);
        if (controller === request) {
          controller = null;
          results.removeAttribute("aria-busy");
        }
      }
    }
    status.tabIndex = -1;
    status.setAttribute("role","status");
    return {read,clear};
  }
  return {render,timestamp,taskIssue,taskNumber,taskLookup,evidenceReader,cpuQuota,gpuUsageFields,gpuFailureFields,gpuOverflowTerms,cancellationControl};
})();
