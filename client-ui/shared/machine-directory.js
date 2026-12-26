(() => {
  "use strict";
  const node = (tag, text, className) => {
    const element = document.createElement(tag);
    if (text != null) element.textContent = text;
    if (className) element.className = className;
    return element;
  };
  const button = (label, click) => {
    const element = node("button", label, "secondary");
    element.type = "button";
    element.onclick = click;
    return element;
  };
  const labelFor = (id, text) => {
    const label = node("label", text);
    label.htmlFor = id;
    return label;
  };
  const nameOf = machine => machine.label || `Machine ${machine.id.slice(0, 8)}`;
  const shortTime = new Intl.DateTimeFormat(undefined, {dateStyle:"medium", timeStyle:"short"});

  const watches = new WeakMap();
  const checkInterval = 5000;
  const checkTime = new Intl.DateTimeFormat(undefined, {timeStyle:"medium"});

  function connectionOf(machine) {
    if (machine.revoked) return ["Access revoked", "Ask your pool administrator for fresh enrollment access if you need to connect this machine again."];
    if (!machine.online) return machine.last_seen
      ? ["Offline", "Check the provider service and outbound connection in Diagnostics on this machine."]
      : ["Awaiting first check-in", "Start the provider service on this machine. Open Diagnostics in its local machine console if the check-in does not arrive."];
    return machine.draining
      ? ["Draining", "The provider has checked in while draining. Check Running here in its local console for remaining work."]
      : ["Recent check-in", "The coordinator has heard from this machine. Check sharing readiness in its local machine console."];
  }

  function lastContact(machine) {
    return machine.last_seen ? `Last check-in ${shortTime.format(new Date(machine.last_seen))}` : "No check-in recorded";
  }

  function createConnectionWatch(root, list, updateRow, focusReturn) {
    const panel = node("section", null, "machine-watch");
    panel.hidden = true;
    const title = node("h4");
    title.id = "machine-watch-title";
    title.tabIndex = -1;
    panel.setAttribute("aria-labelledby", title.id);
    const state = node("strong");
    state.setAttribute("role", "status");
    const checked = node("p", null, "subtle");
    const guidance = node("p");
    panel.append(title, state, checked, guidance, button("Close connection check", () => close(true)));
    let active, timer;

    function stop() {
      clearTimeout(timer);
      active?.request?.abort();
      active = null;
      document.removeEventListener("visibilitychange", visibilityChanged);
    }

    function close(restore = false) {
      const id = panel.dataset.machine;
      stop();
      panel.hidden = true;
      if (restore) focusReturn(id).focus();
    }

    function visibilityChanged() {
      clearTimeout(timer);
      if (active && !active.request && !document.hidden) void check(active);
    }

    async function check(watch) {
      if (watch !== active || watch.request || document.hidden) return;
      if (!root.isConnected || root.closest("[hidden]")) return close();
      const controller = new AbortController();
      watch.request = controller;
      const deadline = setTimeout(() => controller.abort(), 12000);
      try {
        const page = await list(new URLSearchParams({id: watch.id}), controller.signal);
        if (watch !== active) return;
        const machine = page.machines.find(record => record.id === watch.id);
        if (!machine) {
          state.textContent = "Machine unavailable";
          checked.textContent = "";
          guidance.textContent = "Refresh the machine list to see registrations available to this account.";
          return stop();
        }
        watch.delay = checkInterval;
        watch.confirmed = new Date();
        const [label, advice] = connectionOf(machine);
        if (state.textContent !== label) state.textContent = label;
        guidance.textContent = advice;
        updateRow(machine);
        const time = checkTime.format(watch.confirmed);
        checked.replaceChildren(
          node("span", lastContact(machine)),
          node("span", machine.revoked ? `Checked at ${time}` : `Live check · Updated at ${time}`),
        );
        if (machine.revoked) return stop();
      } catch (error) {
        if (watch !== active) return;
        const denied = error.status === 401 || error.status === 403;
        const label = denied ? "Machine access unavailable" : "Connection status unavailable";
        if (state.textContent !== label) state.textContent = label;
        checked.textContent = watch.confirmed ? `Last checked at ${checkTime.format(watch.confirmed)}` : "";
        guidance.textContent = denied
          ? "Check your access to this account and sign in again if needed."
          : "The pool could not confirm the machine’s state. This check will retry when the pool is reachable.";
        if (denied) return stop();
        watch.delay = Math.min(watch.delay * 2, 60000);
      } finally {
        clearTimeout(deadline);
        watch.request = null;
      }
      if (watch === active && !document.hidden) timer = setTimeout(() => check(watch), watch.delay);
    }

    function open(machine) {
      stop();
      panel.dataset.machine = machine.id;
      title.textContent = `Connection check · ${nameOf(machine)}`;
      state.textContent = "Checking connection…";
      checked.textContent = "";
      guidance.textContent = "Waiting for the latest machine status from the pool.";
      panel.hidden = false;
      title.focus();
      active = {id: machine.id, delay: checkInterval};
      document.addEventListener("visibilitychange", visibilityChanged);
      void check(active);
    }

    return {panel, open, close};
  }

  async function mount(root, {list, rename, usageLink, initialQuery = "", onSearch = () => {}}) {
    unmount(root);
    const search = node("form", null, "machine-search");
    const query = node("input");
    query.id = "machine-search-query";
    query.type = "search";
    query.maxLength = 128;
    query.placeholder = "Name or machine ID";
    query.value = initialQuery;
    const submit = node("button", "Search", "secondary");
    const clear = button("Clear", () => {
      query.value = "";
      startSearch();
      query.focus();
    });
    clear.hidden = !query.value;
    search.append(labelFor(query.id, "Find a machine"), query, submit, clear);
    const status = node("p", null, "subtle");
    status.id = "machine-directory-status";
    status.tabIndex = -1;
    status.setAttribute("role", "status");
    const edit = node("section", null, "machine-editor");
    edit.hidden = true;
    const records = node("ul", null, "machine-list");
    records.setAttribute("role", "list");
    const pages = node("nav", null, "actions machine-pages");
    pages.setAttribute("aria-label", "Machine pages");
    const turnPage = target => { status.focus(); void load(target); };
    const prev = button("Previous page", () => turnPage(cursors.slice(0, -1)));
    const next = button("Next page", () => turnPage([...cursors, page.next_after]));
    prev.hidden = next.hidden = true;
    const reload = button("Refresh", () => load(cursors, true));
    pages.append(prev, next, reload);
    const watch = createConnectionWatch(root, list, updateCheckIn, id => watchButtons.get(id) ?? query);
    watches.set(root, watch.close);
    root.replaceChildren(search, status, watch.panel, edit, records, pages);

    let searchText = initialQuery, cursors = [null], resultSearch, page, generation = 0;
    let edited, editButtons = new Map();
    const rowCheckIns = new Map(), watchButtons = new Map();

    function updateCheckIn(machine) {
      const checkIn = rowCheckIns.get(machine.id);
      if (!checkIn) return;
      const record = page?.machines.find(item => item.id === machine.id);
      if (record && record !== machine) {
        const {last_seen, revoked, draining, online} = machine;
        Object.assign(record, {last_seen, revoked, draining, online});
      }
      const label = connectionOf(machine)[0];
      if (checkIn.firstChild.textContent !== label) checkIn.firstChild.textContent = label;
      checkIn.lastChild.textContent = lastContact(machine);
    }

    function closeEdit(restore) {
      const id = edited;
      edited = null;
      edit.hidden = true;
      edit.replaceChildren();
      if (restore) (editButtons.get(id) ?? query).focus();
    }

    function openEdit(machine) {
      edited = machine.id;
      const title = node("h3", `Rename ${nameOf(machine)}`);
      title.id = "machine-editor-title";
      edit.setAttribute("aria-labelledby", title.id);
      const form = node("form");
      const input = node("input");
      input.id = "machine-label";
      input.value = machine.label ?? "";
      input.placeholder = `Machine ${machine.id.slice(0, 8)}`;
      input.setAttribute("aria-describedby", "machine-editor-help machine-editor-error");
      const help = node("p", "Use up to 64 characters. Leave it blank to use the machine ID.", "subtle");
      help.id = "machine-editor-help";
      const warning = node("p", null, "machine-editor-error");
      warning.id = "machine-editor-error";
      warning.setAttribute("role", "alert");
      const save = node("button", "Save name");
      const cancel = button("Cancel", () => closeEdit(true));
      const actions = node("div", null, "actions");
      actions.append(save, cancel);
      form.append(labelFor(input.id, "Display name"), input, help, warning, actions);
      form.onsubmit = async event => {
        event.preventDefault();
        const label = input.value.trim();
        warning.textContent = "";
        if ([...label].length > 64 || /[\p{Cc}\u202a-\u202e\u2066-\u2069]/u.test(input.value)) {
          input.setAttribute("aria-invalid", "true");
          warning.textContent = "Enter up to 64 characters without control characters.";
          input.focus();
          return;
        }
        save.disabled = cancel.disabled = input.disabled = true;
        search.inert = pages.inert = records.inert = true;
        try {
          const updated = await rename(machine.id, {label});
          closeEdit(false);
          machine.label = updated.label;
          render();
          search.inert = pages.inert = records.inert = false;
          (editButtons.get(machine.id) ?? query).focus();
          await load(cursors, true, "Machine name saved.");
        } catch (error) {
          warning.textContent = error.message;
          input.disabled = false;
          input.focus();
        } finally {
          save.disabled = cancel.disabled = input.disabled = false;
          search.inert = pages.inert = records.inert = false;
        }
      };
      input.oninput = () => input.removeAttribute("aria-invalid");
      edit.replaceChildren(title, form);
      edit.hidden = false;
      input.focus();
    }

    function render() {
      editButtons = new Map();
      rowCheckIns.clear();
      watchButtons.clear();
      records.replaceChildren(...(page?.machines ?? []).map(machine => {
        const row = node("li", null, "machine-row");
        const identity = node("div", null, "machine-identity");
        identity.append(node("strong", nameOf(machine)), node("code", machine.id));
        const checkIn = node("div", null, "machine-check-in");
        checkIn.append(node("strong"), node("small", null, "subtle"));
        rowCheckIns.set(machine.id, checkIn);
        updateCheckIn(machine);
        const actions = node("div", null, "machine-actions");
        if (!machine.revoked) {
          const monitor = button("Check connection", () => watch.open(machine));
          monitor.setAttribute("aria-label", `Check connection for ${nameOf(machine)}`);
          watchButtons.set(machine.id, monitor);
          actions.append(monitor);
        }
      if (usageLink) {
        const usage = usageLink(machine.id);
        usage.setAttribute("aria-label", `View usage for ${nameOf(machine)}`);
        actions.append(usage);
      }
        if (page.can_rename && !machine.revoked) {
          const control = button("Rename", () => openEdit(machine));
          control.setAttribute("aria-label", `Rename ${nameOf(machine)}`);
          editButtons.set(machine.id, control);
        actions.append(control);
        }
      row.append(identity, checkIn, actions);
        return row;
      }));
    }

    async function load(target, preserve = false, feedback = "") {
      const current = ++generation, requested = searchText;
      const params = new URLSearchParams();
      if (requested) params.set("q", requested);
      if (target.at(-1)) params.set("after", target.at(-1));
      records.setAttribute("aria-busy", "true");
      prev.disabled = next.disabled = reload.disabled = true;
      status.textContent = feedback ? `${feedback} Refreshing machines…` : "Loading machines…";
      try {
        const answer = await list(params);
        if (current !== generation) return;
        const activeId = [...editButtons].find(([, button]) => button === document.activeElement)?.[0];
        cursors = target;
        page = answer;
        resultSearch = requested;
        render();
        if (activeId) (editButtons.get(activeId) ?? query).focus();
        const count = page.machines.length;
        const text = count
          ? `Page ${cursors.length} · ${count} ${count === 1 ? "machine" : "machines"}`
          : requested ? "No machines match this search." : "No machines are registered to this account.";
        const access = count && !page.can_rename ? " This connection has viewing access." : "";
        status.textContent = (feedback ? `${feedback} ${text}` : text) + access;
      } catch (error) {
        if (current !== generation) return;
        if (!preserve || resultSearch !== requested) {
          page = null;
          cursors = preserve ? target : [null];
          render();
        }
        const hint = page ? " Showing the last confirmed list." : " Use Refresh to retry.";
        status.textContent = `${feedback ? feedback + " " : ""}${error.message}${hint}`;
      } finally {
        if (current === generation) {
          records.removeAttribute("aria-busy");
          reload.disabled = false;
          prev.hidden = prev.disabled = !page || cursors.length <= 1;
          next.hidden = next.disabled = !page?.next_after;
        }
      }
    }

    function startSearch() {
      closeEdit(false);
      searchText = query.value.trim();
      clear.hidden = !query.value;
      onSearch(searchText);
      page = null;
      render();
      void load([null]);
    }
    search.onsubmit = event => {
      event.preventDefault();
      startSearch();
    };
    query.oninput = () => { clear.hidden = !query.value && !searchText; };
    await load(cursors);
  }

  function unmount(root) {
    watches.get(root)?.();
    watches.delete(root);
  }

  globalThis.poolMachineDirectory = {mount, unmount};
})();
