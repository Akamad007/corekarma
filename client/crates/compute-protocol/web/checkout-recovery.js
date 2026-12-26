"use strict";

window.checkoutRecovery = (() => {
  const uuid = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i;
  const usd = new Intl.NumberFormat(undefined, {style:"currency", currency:"USD"});
  const states = new Map([
    ["pending", "Payment pending"],
    ["credited", "Credited"],
    ["expired", "Expired"],
    ["refunded", "Refunded"],
    ["partially_refunded", "Partially refunded"],
    ["disputed", "Disputed"],
    ["requires_reconciliation", "Needs operator review"],
  ]);

  function make(tag, content, className) {
    const node = document.createElement(tag);
    if (content) node.textContent = content;
    if (className) node.className = className;
    return node;
  }

  function action(label, handler, className = "secondary") {
    const button = make("button",label,className);
    button.type = "button";
    button.onclick = handler;
    return button;
  }

  function validReference(value) {
    return typeof value?.order === "string" && uuid.test(value.order)
      && Number.isInteger(value.cents) && value.cents >= 100 && value.cents <= 100000;
  }

  function testCheckoutLink(reply, order) {
    const url = new URL(reply?.url);
    if (reply.mode !== "test" || order !== reply.order || url.origin !== "https://checkout.stripe.com"
      || url.username || url.password) {
      throw Error("The pool did not return a valid test checkout link.");
    }
    return url.href;
  }

  function mount(root, {config, surface, createOrder, readOrder, listOrders}) {
    root.classList.add("checkout-flow");
    const heading = make(surface === "client" ? "h2" : "h3","Buy test compute");
    root.replaceChildren(heading);
    const scope = surface === "client" ? config.checkout_scope : config.account;
    const validScope = surface === "client" ? /^[a-f0-9]{64}$/ : uuid;
    if (config.mode !== "test" || typeof scope !== "string" || !validScope.test(scope)) {
      root.append(make("p","Payment access could not be verified. Refresh this page to try again.","subtle"));
      return;
    }
    const canPurchase = config.enabled === true && config.can_purchase === true;
    root.append(make("p",canPurchase
      ? "Use test payment details. Your balance changes after the coordinator confirms payment."
      : config.enabled ? "This credential can check orders. Use a purchasing credential to create or reopen checkout."
      : "Test checkout is unavailable. You can still check earlier orders.","subtle"));
    const key = "compute-pool-" + surface + "-checkout-v1-" + scope;
    let tracked;
    let receiptStorageAvailable = true;
    try {
      const value = JSON.parse(sessionStorage.getItem(key));
      if (validReference(value)) tracked = {order:value.order,cents:value.cents};
    } catch {
      receiptStorageAvailable = false;
    }
    let selected = tracked;
    let record;
    let missing = false;
    let link;
    let busy = false;
    let historyBusy = false;
    let statusVersion = 0;
    const orderSummaries = new Map();
    const live = () => form.isConnected && form.parentElement === root;
    const form = make("form",null,"actions");
    const amount = make("input");
    Object.assign(amount,{type:"number",min:"1",max:"1000",step:".01",required:true});
    const amountLabel = make("label","Amount (USD) ");
    amountLabel.append(amount);
    const submit = make("button","Create test checkout");
    form.append(amountLabel,submit);
    const active = make("div");
    const reference = make("p",null,"subtle");
    const code = make("code",null,"record-id");
    const summary = make("span");
    reference.append(summary,code);
    const controls = make("div",null,"actions");
    const check = action("Check order status", () => run(checkOrder));
    const resume = action("Reopen test checkout", () => run(startCheckout));
    const newer = action("New test order", clearSelection);
    const returnToTracked = action("Return to last checkout attempt", () => select(tracked));
    const checkout = make("a","Open Stripe test checkout","button secondary");
    checkout.target = "_blank";
    checkout.rel = "noopener noreferrer";
    controls.append(check,resume,checkout,newer,returnToTracked);
    active.append(reference,controls);
    const status = make("p",null,"subtle");
    status.setAttribute("role","status");
    status.tabIndex = -1;
    const history = make("div");
    const historyStatus = make("p",null,"subtle");
    historyStatus.setAttribute("role","status");
    const refreshOrders = action("Refresh recent orders", refresh);
    const orderChoices = make("ul",null,"checkout-orders");
    history.append(make(surface === "client" ? "h3" : "h4","Recent test orders"),
      refreshOrders,historyStatus,orderChoices);
    root.append(form,active,status,history);

    function remember(reference) {
      sessionStorage.setItem(key,JSON.stringify(reference));
      tracked = reference;
    }

    function forget(order) {
      if (tracked?.order !== order) return;
      try { sessionStorage.removeItem(key); } catch { /* Order is also recoverable from the pool. */ }
      tracked = undefined;
    }

    function paint() {
      form.hidden = Boolean(selected) || !canPurchase;
      submit.disabled = busy || !receiptStorageAvailable;
      active.hidden = !selected;
      if (selected) {
        summary.textContent = usd.format(selected.cents / 100) + " · Order ";
        code.textContent = selected.order;
      }
      check.disabled = busy;
      resume.hidden = !canPurchase || (!missing && record?.state !== "pending");
      resume.textContent = missing ? "Retry original checkout" : "Reopen test checkout";
      resume.disabled = busy;
      checkout.hidden = !link || busy;
      if (link) checkout.href = link;
      else checkout.removeAttribute("href");
      newer.hidden = !canPurchase || !selected || (tracked?.order === selected.order && !record);
      newer.disabled = busy;
      returnToTracked.hidden = !tracked || tracked.order === selected?.order;
      returnToTracked.disabled = busy;
      for (const item of orderChoices.querySelectorAll("button")) {
        item.disabled = busy;
        item.setAttribute("aria-pressed",String(item.dataset.order === selected?.order));
      }
    }

    async function run(operation) {
      if (busy) return;
      busy = true;
      paint();
      try { await operation(); }
      finally {
        busy = false;
        if (live()) paint();
      }
    }

    async function checkOrder() {
      status.textContent = "Checking this order with the coordinator…";
      record = undefined;
      missing = false;
      try {
        const item = await readOrder(selected.order);
        if (!live()) return;
        if (!validReference(item) || item.mode !== "test" || item.order !== selected.order
          || item.cents !== selected.cents) throw Error("Unexpected order record.");
        ++statusVersion;
        showRecord(item);
        if (orderSummaries.has(item.order)) orderSummaries.get(item.order).textContent = orderLabel(item);
      } catch (error) {
        if (!live()) return;
        link = undefined;
        missing = error.status === 404 && tracked?.order === selected.order;
        status.textContent = missing
          ? "The coordinator has no record for this reference yet. Retry uses the same order and amount."
          : "Could not verify this order. Check its status again before continuing.";
      }
    }

    function showRecord(item) {
      record = item;
      if (item.state !== "pending") link = undefined;
      if (["credited","refunded","expired"].includes(item.state)) forget(item.order);
      status.textContent = states.get(item.state) ?? "The coordinator returned an unfamiliar payment status.";
      if (item.state === "pending" && !link && canPurchase) {
        status.textContent += " Reopen this order to continue checkout if it is still unpaid.";
      } else if (item.state === "requires_reconciliation") {
        status.textContent += " Give the pool operator this order reference.";
      }
    }

    async function startCheckout() {
      status.textContent = "Requesting a checkout link for this order…";
      link = undefined;
      try {
        const reply = await createOrder(selected);
        if (!live()) return;
        link = testCheckoutLink(reply,selected.order);
        record = {...selected,state:"pending"};
        ++statusVersion;
        missing = false;
        status.textContent = "Test checkout is ready. Check order status after you return.";
        void refresh();
      } catch {
        if (!live()) return;
        await checkOrder();
        if (live()) status.textContent = "No checkout link was confirmed. " + status.textContent;
      }
    }

    function select(order) {
      if (busy || !validReference(order)) return;
      selected = {order:order.order,cents:order.cents};
      record = undefined;
      missing = false;
      link = undefined;
      return run(checkOrder);
    }

    function clearSelection() {
      if (tracked?.order === selected.order && ["pending","requires_reconciliation"].includes(record?.state)
        && !confirm("Leave this unresolved order in your history and start a separate test purchase?")) return;
      forget(selected.order);
      selected = tracked;
      record = undefined;
      missing = false;
      link = undefined;
      status.textContent = "";
      paint();
      if (selected) void select(selected);
      else amount.focus();
    }

    async function refresh() {
      if (historyBusy) return;
      const previousVersion = statusVersion;
      let needsRefresh = false;
      historyBusy = true;
      refreshOrders.disabled = true;
      historyStatus.textContent = "Loading recent orders…";
      try {
        const reply = await listOrders();
        if (!live()) return;
        if (previousVersion !== statusVersion) {
          needsRefresh = true;
          return;
        }
        if (!Array.isArray(reply?.orders) || reply.orders.length > 25
          || reply.orders.some(item => !validReference(item) || item.mode !== "test")) {
          throw Error("Unexpected recent orders response.");
        }
        const focusedOrder = orderChoices.contains(document.activeElement) ? document.activeElement.dataset.order : null;
        orderSummaries.clear();
        orderChoices.replaceChildren(...reply.orders.map(item => {
          const row = make("li");
          const button = action(`View order ${item.order.slice(0,8)}`, () => select(item));
          button.dataset.order = item.order;
          const label = make("span",orderLabel(item));
          orderSummaries.set(item.order,label);
          row.append(label,button);
          return row;
        }));
        const current = selected && reply.orders.find(item => item.order === selected.order && item.cents === selected.cents);
        if (!busy && current && current.state !== record?.state) {
          missing = false;
          showRecord(current);
        }
        historyStatus.textContent = reply.orders.length ? "Showing up to 25 recent orders." : "No test orders yet.";
        paint();
        if (focusedOrder) orderSummaries.get(focusedOrder)?.nextElementSibling.focus({preventScroll:true});
      } catch {
        if (live()) historyStatus.textContent = "Recent orders could not be refreshed. Try again.";
      } finally {
        historyBusy = false;
        if (live()) {
          refreshOrders.disabled = false;
          if (needsRefresh) void refresh();
        }
      }
    }

    function orderLabel(item) {
      const date = item.started_at ? new Date(item.started_at) : null;
      const when = Number.isFinite(date?.valueOf()) ? " · " + date.toLocaleString() : "";
      return `${usd.format(item.cents / 100)} · ${states.get(item.state) ?? "Status unavailable"}${when}`;
    }

    form.onsubmit = event => {
      event.preventDefault();
      const cents = Math.round(amount.valueAsNumber * 100);
      if (!amount.reportValidity() || busy || selected || !canPurchase) return;
      if (!confirm(`Create a ${usd.format(cents / 100)} test purchase?`)) return;
      const order = {order:crypto.randomUUID(),cents};
      try { remember(order); }
      catch {
        status.textContent = "This tab couldn’t save the order reference. Enable browser session storage and retry.";
        return;
      }
      selected = order;
      void run(startCheckout);
      status.focus();
    };
    paint();
    if (!receiptStorageAvailable && !selected) {
      status.textContent = "This tab can’t save order references. Enable browser session storage to create a checkout.";
    }
    if (selected) void run(checkOrder);
    void refresh();
  }

  return {mount};
})();
