// Shared by the installed client and the server console. The coordinator
// validates the resulting Timing and remains authoritative for occurrences.
const scheduleTiming = (() => {
  const weekdays = [
    ["MON", "Monday"], ["TUE", "Tuesday"], ["WED", "Wednesday"],
    ["THU", "Thursday"], ["FRI", "Friday"], ["SAT", "Saturday"], ["SUN", "Sunday"],
  ];
  const dayNames = new Map(weekdays);
  // The pinned cron parser numbers days from Sunday (1) through Saturday (7).
  const numberedDays = ["SUN", ...weekdays.slice(0, 6).map(([day]) => day)];
  const offsetLabel = offset => offset === "Z" ? "UTC" : "UTC" + offset.replace("-", "−");
  const pad = number => String(number).padStart(2, "0");
  const clockPattern = /^([01]\d|2[0-3]):([0-5]\d)$/;
  const minuteInstant = /^(\d{4}-\d{2}-\d{2})T(\d{2}:\d{2}):00(?:\.0+)?(Z|[+-]\d{2}:\d{2})$/;
  const offsetChoices = [["Z", "UTC"]];
  for (let minutes = -12 * 60; minutes <= 14 * 60; minutes += 15) {
    if (!minutes) continue;
    const absolute = Math.abs(minutes);
    const offset = `${minutes < 0 ? "-" : "+"}${pad(Math.floor(absolute / 60))}:${pad(absolute % 60)}`;
    offsetChoices.push([offset, offsetLabel(offset)]);
  }
  const offsets = new Set(offsetChoices.map(([offset]) => offset));
  const localZone = Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  const recordedClock = new Intl.DateTimeFormat(undefined,{
    timeZone:"UTC",dateStyle:"medium",timeStyle:"short",hourCycle:"h23",
  });
  const upcomingClock = new Intl.DateTimeFormat(undefined,{
    year:"numeric",month:"short",day:"numeric",hour:"numeric",minute:"2-digit",timeZoneName:"short",
  });
  const zones = [...new Set([
    "UTC", localZone, "America/Vancouver", "America/Toronto", "America/New_York",
    "Europe/London", "Europe/Paris", "Asia/Kolkata", "Asia/Tokyo", "Australia/Sydney",
    ...(Intl.supportedValuesOf?.("timeZone") ?? []),
  ])];
  const createState = () => ({
    date: "", time: "", offset: "Z", onceMode: "zone", onceZone: localZone, fold: "", at: "",
    repeat: "daily", clock: "09:00", day: "MON", zone: localZone, cron: "0 9 * * *",
  });
  function readRepeat(expression) {
    const [minute, hour, date, month, weekday, ...extra] = expression.trim().split(/\s+/);
    if (extra.length || date !== "*" || month !== "*" ||
        !/^([0-5]?\d)$/.test(minute) || !/^([01]?\d|2[0-3])$/.test(hour)) return null;
    const day = /^[1-7]$/.test(weekday) ? numberedDays[Number(weekday) - 1] : weekday?.toUpperCase();
    const repeat = day === "*" ? "daily" : ["MON-FRI", "2-6"].includes(day) ? "weekday" : dayNames.has(day) ? "weekly" : null;
    return repeat && {repeat, clock:`${pad(Number(hour))}:${pad(Number(minute))}`, ...(repeat === "weekly" ? {day} : {})};
  }
  function patternLabel(timing) {
    if (timing.kind === "immediate") return "Run now";
    if (timing.kind === "once") return "Run once";
    const pattern = readRepeat(timing.expression);
    if (!pattern) return "Custom recurrence";
    const repeat = {daily:"Every day", weekday:"Every weekday", weekly:`Every ${dayNames.get(pattern.day)}`};
    return `${repeat[pattern.repeat]} at ${pattern.clock}`;
  }
  const inputZones = new WeakMap();
  function previewLabel(instant, timing) {
    const utc = instant.replace("T", " ").replace(/(\.0+)?(?:Z|\+00:00)$/, " UTC");
    const offset = timing.kind === "once" ? timing.at.match(/([+-]\d{2}:\d{2})$/)?.[1] : null;
    const zone = timing.timezone || (offset && !/^[+-]00:00$/.test(offset) ? offset : null);
    if (!zone || zone === "UTC") return utc;
    try {
      let localInstant = new Date(instant);
      if (offset) {
        const minutes = Number(offset.slice(1, 3)) * 60 + Number(offset.slice(4, 6));
        localInstant = new Date(localInstant.getTime() + (offset.startsWith("-") ? -minutes : minutes) * 60_000);
      }
      const local = new Intl.DateTimeFormat(undefined, {
        timeZone: offset ? "UTC" : zone, dateStyle:"medium", timeStyle:"short", hourCycle:"h23",
      }).format(localInstant);
      const named = inputZones.get(timing);
      const label = offset ? offsetLabel(offset) : zone;
      return `${local} ${named ? named + " (" + label + ")" : label} · ${utc}`;
    } catch {
      return utc;
    }
  }

  function runTime(run) {
    const time = document.createElement("time");
    time.dateTime = run.scheduled_for;
    const utc = previewLabel(run.scheduled_for, {});
    time.textContent = utc;
    const zone = run.timing_snapshot?.timezone;
    const offset = run.utc_offset_seconds;
    if (zone && zone !== "UTC" && Number.isInteger(offset)) {
      const at = Date.parse(run.scheduled_for);
      if (!Number.isFinite(at)) return time;
      const absolute = Math.abs(offset);
      const seconds = absolute % 60;
      const hhmm = `${offset < 0 ? "-" : "+"}${pad(Math.floor(absolute / 3600))}:${pad(Math.floor(absolute / 60) % 60)}`;
      const recordedOffset = offsetLabel(seconds ? hhmm + ":" + pad(seconds) : hhmm);
      const local = recordedClock.format(at + offset * 1000);
      time.textContent = `${local} ${zone} (${recordedOffset}) · ${utc}`;
    }
    return time;
  }

  function runState(run) {
    if (run.job) return "Job created";
    return ({
      eligible: "Eligible",
      expired: "Start window expired",
      overlap: "Skipped because a run was active",
      skipped_overlap: "Skipped because a run was active",
      authorization_denied: "Authorization denied",
      profile_unavailable: "Required runtime unavailable",
      account_backlog_limit: "Account queue limit reached",
    })[run.status] ?? run.status.replaceAll("_", " ");
  }

  function scheduleState(schedule) {
    if (schedule.paused) return "Paused";
    return schedule.next_at ? "Scheduled" : "No future runs";
  }

  function controlQuery(record) {
    const revision = record.control_revision;
    if (typeof revision !== "string" || !/^[1-9]\d{0,18}$/.test(revision)) {
      throw new Error("Update the pool to a version that supports schedule control revisions.");
    }
    return "?" + new URLSearchParams({if_control_revision:revision});
  }

  async function reconcileControl({id, paused, write, read}) {
    let writeError;
    try {
      await write();
    } catch (error) {
      writeError = error;
    }
    const success = paused ? "Future occurrences paused." : "Schedule resumed.";
    let record;
    try {
      const current = await read();
      if (current.id !== id || typeof current.paused !== "boolean") throw new Error("Invalid schedule status.");
      record = current;
    } catch {
      const feedback = writeError
        ? "The schedule change could not be confirmed."
        : "The pool accepted the change. Current schedule status is unavailable.";
      return {feedback:feedback + " Refresh schedule status before trying again.", warning:true};
    }
    if (record.paused !== paused) {
      const reason = writeError?.message ?? "The schedule changed again after the request.";
      return {record, feedback:`${reason} Current status: ${scheduleState(record)}.`, warning:true};
    }
    const feedback = writeError ? `Current status confirmed: ${scheduleState(record)}.` : success;
    return {record, feedback, warning:false};
  }

  function searchParameters(filters, after) {
    const query = new URLSearchParams();
    if (filters.q) query.set("q", filters.q);
    if (filters.status) query.set("status", filters.status);
    if (after) query.set("after", after);
    return query;
  }

  function nextTime(schedule) {
    if (schedule.paused || !Number.isFinite(Date.parse(schedule.next_at))) return null;
    const time = document.createElement("time");
    time.dateTime = schedule.next_at;
    time.textContent = upcomingClock.format(Date.parse(schedule.next_at));
    return time;
  }

  function upcomingParameters({q, limit} = {}, after) {
    const query = searchParameters({q});
    if (limit) query.set("limit", limit);
    if (after) {
      query.set("after_time", after.time);
      query.set("after_id", after.id);
    }
    return query;
  }

  function dueMessage(count) {
    return count === 1 ? "1 schedule is due and awaiting processing."
      : count > 1 ? `${count.toLocaleString()} schedules are due and awaiting processing.` : "";
  }

  function upcomingIdentity(schedule, workload) {
    const identity = document.createElement("span");
    identity.className = "schedule-list-name";
    const title = document.createElement("bdi");
    title.textContent = schedule.label || workload;
    const meta = document.createElement("small");
    meta.className = "subtle";
    meta.textContent = [schedule.label && workload, schedule.timezone ?? "One-time schedule"].filter(Boolean).join(" · ");
    identity.append(title, meta);
    return identity;
  }

  function scheduleRow(schedule, workload, open) {
    const name = document.createElement("div");
    name.className = "schedule-list-name";
    const title = document.createElement("bdi");
    title.textContent = schedule.label || workload;
    const description = document.createElement("small");
    description.className = "subtle";
    const type = schedule.kind === "cron" ? "Recurring" : "One-time";
    description.textContent = schedule.label ? workload + " · " + type : type;
    name.append(title, description);

    const next = document.createElement("div");
    next.className = "schedule-list-next";
    const when = nextTime(schedule);
    const label = document.createElement("small");
    label.className = "subtle schedule-list-next-label";
    label.textContent = "Next eligible";
    next.append(label, when ?? "None");
    open.dataset.schedule = schedule.id;
    open.setAttribute("aria-label", "View schedule for " + (schedule.label || workload));
    return [name, scheduleState(schedule), schedule.timezone ?? "Fixed instant", next, open];
  }

  function layoutTable(grid, className) {
    if (!grid) return;
    grid.classList.add(className);
    grid.setAttribute("role","table");
    for (const [selector,role] of [["thead,tbody","rowgroup"],["tr","row"],["th","columnheader"],["td","cell"]]) {
      for (const cell of grid.querySelectorAll(selector)) cell.setAttribute("role",role);
    }
  }

  function jobOrigin(openSchedule) {
    const panel = document.createElement("section");
    panel.className = "job-schedule-origin";
    panel.hidden = true;
    const heading = document.createElement("h3");
    heading.textContent = "Scheduled run";
    const schedule = document.createElement("p");
    const eligible = document.createElement("p");
    const note = document.createElement("p");
    note.className = "subtle";
    note.textContent = "The original timing rule is unavailable for this run.";
    const open = document.createElement("button");
    open.type = "button";
    open.className = "secondary";
    open.textContent = "View source schedule";
    panel.append(heading, schedule, eligible, note, open);
    let previous;
    return {
      panel,
      update(run) {
        const key = JSON.stringify(run);
        if (key === previous) return;
        previous = key;
        panel.hidden = !run;
        if (!run) return;
        schedule.textContent = [run.label, "Revision " + run.revision].filter(Boolean).join(" · ");
        eligible.replaceChildren("Eligible at ", runTime(run));
        note.hidden = Boolean(run.timing_snapshot);
        open.onclick = () => openSchedule(run.schedule_id);
      },
    };
  }
  function build(prefix, state, changed, resolveLocal) {
    const root = document.createElement("div");
    root.className = "timing-controls";
    const inputs = {};
    let resolved;
    let version = 0;
    function field(key, title, options) {
      const label = document.createElement("label");
      label.textContent = title;
      const input = document.createElement(Array.isArray(options) ? "select" : "input");
      if (Array.isArray(options)) input.append(...options.map(([value, name]) => new Option(name, value)));
      else Object.assign(input, options);
      input.id = prefix + (key === "at" ? "when" : key);
      input.name = key;
      input.value = state[key];
      inputs[key] = input;
      input.oninput = () => {
        state[key] = input.value;
        if (["onceMode", "date", "time", "onceZone"].includes(key)) clearLocal();
        update();
        changed();
      };
      label.append(input);
      return label;
    }
    function layout(...fields) {
      const row = document.createElement("div");
      row.className = "timing-row";
      row.append(...fields);
      return row;
    }
    function help(copy) {
      const hint = document.createElement("p");
      hint.className = "timing-help";
      hint.textContent = copy;
      return hint;
    }
    const onceMode = field("onceMode", "Enter start time as", [
      ["zone", "Date, time and named zone"], ["calendar", "Date, time and fixed UTC offset"], ["timestamp", "Timestamp with offset"],
    ]);
    const fixedOffset = field("offset", "Fixed UTC offset", offsetChoices);
    const onceZone = field("onceZone", "Time zone", {placeholder:"America/Vancouver", spellcheck:false, maxLength:80});
    const calendar = layout(field("date", "Run date", {type:"date"}), field("time", "Run time", {type:"time"}), onceZone,fixedOffset);
    const fold = field("fold", "Choose an occurrence", [["", "Choose a time"]]);
    const localHelp = help("");
    localHelp.id = prefix + "local-time-help";
    inputs.time.setAttribute("aria-describedby",localHelp.id);
    inputs.fold.setAttribute("aria-describedby",localHelp.id);
    const timestamp = field("at", "Start timestamp", {placeholder:"2030-01-10T22:00:00-08:00", spellcheck:false});
    const once = layout(onceMode, calendar, timestamp, fold);
    once.className = "timing-controls";
    const offsetHelp = help("Choose the fixed UTC offset in effect on the selected date.");
    once.append(offsetHelp,localHelp);
    const repeat = field("repeat", "Repeat", [
      ["daily","Every day"], ["weekday","Weekdays (Monday to Friday)"], ["weekly","Once a week"], ["custom","Custom cron expression"],
    ]);
    const clock = field("clock", "Run at", {type:"time"});
    const day = field("day", "Day of week", weekdays);
    const cron = field("cron", "Cron expression (five fields)", {placeholder:"0 9 * * MON-FRI", spellcheck:false, maxLength:128});
    const zone = field("zone", "Schedule time zone", {placeholder:"America/Vancouver", spellcheck:false, maxLength:80});
    const list = document.createElement("datalist");
    list.id = prefix + "time-zones";
    list.append(...zones.map(value => new Option(value, value)));
    inputs.zone.setAttribute("list", list.id);
    inputs.onceZone.setAttribute("list", list.id);
    const recurring = layout(repeat, clock, day, cron, zone);
    const recurringHelp = help("During a clock change, a time that never occurs is skipped. If a time occurs twice, the run uses the earlier one.");
    const recurringFields = document.createElement("div");
    recurringFields.append(recurring, recurringHelp);
    root.append(once, recurringFields, list);
    let kind = "immediate";
    let loadedPattern = null;
    let loadedExpression = null;
    function update() {
      once.hidden = kind !== "once";
      recurringFields.hidden = kind !== "cron";
      calendar.hidden = state.onceMode === "timestamp";
      timestamp.hidden = !calendar.hidden;
      fixedOffset.hidden = offsetHelp.hidden = state.onceMode !== "calendar";
      onceZone.hidden = state.onceMode !== "zone";
      fold.hidden = state.onceMode !== "zone" || resolved?.length !== 2;
      localHelp.hidden = !localHelp.textContent;
      clock.hidden = state.repeat === "custom";
      day.hidden = state.repeat !== "weekly";
      cron.hidden = !clock.hidden;
      for (const input of Object.values(inputs)) input.disabled = root.contains(input.closest("[hidden]"));
    }
    function clearLocal() {
      version++;
      resolved = undefined;
      localHelp.textContent = "";
      state.fold = inputs.fold.value = "";
    }
    function invalid(key, message) {
      const input = inputs[key];
      if (input.matches(":disabled")) requestAnimationFrame(() => input.focus());
      else input.focus();
      throw new Error(message);
    }
    async function namedStart() {
      const timezone = state.onceZone.trim();
      if (!timezone) invalid("onceZone", "Choose a time zone, such as America/Vancouver or UTC.");
      if (!resolved) {
        const revision = version;
        const candidates = await resolveLocal({date:state.date,time:state.time,timezone});
        if (revision !== version) throw Error("The start time changed. Preview the new time.");
        resolved = candidates;
        if (!resolved.length) localHelp.textContent = "The clock skips this time. Choose a different run time.";
        if (resolved.length === 2) {
          localHelp.textContent = "The clock shows this time twice. Choose the earlier or later occurrence.";
          inputs.fold.replaceChildren(new Option("Choose a time",""), ...resolved.map((at, index) => {
            const offset = offsetLabel(at.slice(-6));
            return new Option(`${index === 0 ? "Earlier" : "Later"} · ${offset}`,at);
          }));
          inputs.fold.value = state.fold;
        }
        update();
      }
      if (!resolved.length) invalid("time", "This time is skipped when the clock moves forward. Choose a different time.");
      if (resolved.length === 2 && !state.fold) {
        invalid("fold", "This time occurs twice. Choose the earlier or later occurrence.");
      }
      const timing = {kind:"once",at:state.fold || resolved[0]};
      inputZones.set(timing,timezone);
      return timing;
    }
    update();
    return {
      element: root,
      setKind(value) { if (kind !== value) clearLocal(); kind = value; update(); },
      load(timing) {
        Object.assign(state, createState());
        clearLocal();
        loadedPattern = null;
        loadedExpression = null;
        if (timing.kind === "once") {
          const parsed = timing.at.match(minuteInstant);
          const offset = parsed?.[3] === "+00:00" ? "Z" : parsed?.[3];
          if (parsed && offsets.has(offset)) {
            Object.assign(state, {onceMode:"calendar", date:parsed[1], time:parsed[2], offset});
          } else {
            Object.assign(state, {onceMode:"timestamp", at:timing.at});
          }
        }
        if (timing.kind === "cron") {
          loadedPattern = readRepeat(timing.expression);
          loadedExpression = timing.expression;
          Object.assign(state, loadedPattern || {repeat:"custom"},
            {cron:timing.expression, zone:timing.timezone});
        }
        for (const [key, input] of Object.entries(inputs)) input.value = state[key];
        this.setKind(timing.kind);
      },
      async read() {
        if (kind === "once") {
          if (state.onceMode === "timestamp") {
            const at = state.at.trim();
            if (!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$/.test(at)) {
              invalid("at", "Enter a complete timestamp with seconds and a UTC offset, such as 2030-01-10T22:00:00-08:00.");
            }
            return {kind, at};
          }
          if (!/^\d{4}-\d{2}-\d{2}$/.test(state.date)) invalid("date", "Choose a run date.");
          if (!clockPattern.test(state.time)) invalid("time", "Choose a run time.");
          if (state.onceMode === "zone") return namedStart();
          return {kind, at:`${state.date}T${state.time}:00${state.offset}`};
        }
        if (kind === "cron") {
          const timezone = state.zone.trim();
          if (!timezone) invalid("zone", "Choose a schedule time zone, such as America/Vancouver or UTC.");
          let expression = state.cron.trim();
          if (state.repeat === "custom") {
            if (expression.split(/\s+/).length !== 5) invalid("cron", "Enter a five-field cron expression.");
          } else {
            const clockParts = state.clock.match(clockPattern);
            if (!clockParts) invalid("clock", "Choose the time for each run.");
            const original = loadedPattern?.repeat === state.repeat && loadedPattern.clock === state.clock &&
              (state.repeat !== "weekly" || loadedPattern.day === state.day);
            if (original) {
              expression = loadedExpression;
            } else {
              const days = {daily:"*", weekday:"MON-FRI", weekly:state.day};
              expression = `${Number(clockParts[2])} ${Number(clockParts[1])} * * ${days[state.repeat]}`;
            }
          }
          return {kind, expression, timezone};
        }
        return {kind};
      },
    };
  }
  return {build, createState, patternLabel, previewLabel, runTime, runState, layoutTable, scheduleState, controlQuery, reconcileControl, searchParameters,
    nextTime, upcomingParameters, upcomingIdentity, dueMessage, scheduleRow, jobOrigin};
})();
