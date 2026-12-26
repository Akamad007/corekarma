"use strict";

const jobCopyHistory = (() => {
  const states = {
    queued: "Queued",
    in_progress: "In progress",
    awaiting_output: "Waiting for output",
    needs_attention: "Needs attention",
    cancellation_recorded: "Cancellation recorded",
    finished: "Finished",
  };

  function element(tag, label, className) {
    const node = document.createElement(tag);
    if (label) node.textContent = label;
    if (className) node.className = className;
    return node;
  }

  function create(openJob) {
    const panel = element("section", null, "job-copy-history");
    panel.hidden = true;
    panel.setAttribute("aria-label", "Recent reruns and duplicates");
    const list = element("ul");
    const more = element("p", "Showing the five most recent jobs created from this job.", "subtle");
    panel.append(element("h3", "Recent reruns and duplicates"), list, more);
    let latest, painted;

    function paint() {
      if (!latest || panel.contains(document.activeElement)) return;
      const copies = latest.recent_copies ?? [];
      const key = JSON.stringify([copies, latest.more_copies]);
      if (key === painted) return;
      painted = key;
      panel.hidden = !copies.length;
      more.hidden = !latest.more_copies;
      list.replaceChildren(...copies.map(copy => {
        const item = element("li");
        const kind = copy.selection === "missed" ? "Rerun of missed tasks" : "Full duplicate";
        const open = element("button", copy.label || kind);
        open.type = "button";
        open.onclick = () => openJob(copy.job);
        const info = element("div", null, "job-copy-facts");
        info.id = "job-copy-facts-" + copy.job;
        open.setAttribute("aria-describedby", info.id);
        if (copy.label) info.append(element("span", kind));
        info.append(
          element("span", copy.task_count === 1 ? "1 task" : copy.task_count + " tasks"),
          element("strong", states[copy.state] ?? "Status unavailable"),
        );
        const date = attemptActivity.timestamp(copy.created);
        if (date) info.append(date);
        item.append(open, info);
        return item;
      }));
    }

    panel.addEventListener("focusout", () => queueMicrotask(paint));
    return {
      panel,
      update(detail) {
        latest = detail;
        paint();
      },
    };
  }

  function hasActive(detail) {
    return detail?.recent_copies?.some(copy => ["queued", "in_progress", "awaiting_output"].includes(copy.state));
  }

  const activeReviews = new WeakMap();
  const isId = value => typeof value === "string" && /^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/i.test(value);
  function submissionReview({panel, trigger, key, isCurrent, read, send, reviewQuote, accepted, notify}) {
    const review = Symbol();
    activeReviews.set(panel, review);
    const active = () => activeReviews.get(panel) === review && isCurrent();
    const close = () => {
      if (!active()) return;
      activeReviews.delete(panel);
      panel.hidden = true;
      trigger.focus();
    };
    const button = (label, run) => {
      const control = element("button", label, "secondary");
      control.type = "button";
      control.onclick = run;
      return control;
    };
    const title = element("h3", "Confirm your job copy");
    const status = element("p");
    status.setAttribute("role", "status");
    const checkButton = button("Check copy status", () => { if (active()) return check(); });
    const retryButton = button("Review retry", async () => {
      retryButton.disabled = true;
      try {
        await reviewQuote();
      } catch (error) {
        if (active()) status.textContent = error.message;
      } finally {
        retryButton.disabled = false;
      }
    });
    const actions = element("div", null, "actions");
    actions.append(checkButton, retryButton, button("Close review", close));
    const reference = element("details", null, "submission-reference");
    const referenceId = element("code");
    reference.append(element("summary", "Request reference"), referenceId);
    let requestId = sessionStorage.getItem(key);
    if (requestId && !isId(requestId)) throw Error("The saved job copy reference is invalid.");
    let checking = false;
    let sending = false;

    function recovery(message, retryLabel) {
      if (!active()) return;
      const first = !status.isConnected;
      if (first) {
        panel.setAttribute("aria-label", title.textContent);
        panel.replaceChildren(title, status, actions, reference);
        panel.hidden = false;
      }
      status.textContent = message;
      panel.setAttribute("aria-busy", String(checking));
      checkButton.setAttribute("aria-disabled", String(checking));
      checkButton.hidden = !requestId;
      reference.hidden = !requestId;
      referenceId.textContent = requestId ?? "";
      retryButton.hidden = !retryLabel;
      if (retryLabel) retryButton.textContent = retryLabel;
      if (first) panel.focus();
    }
    function forget() {
      if (sessionStorage.getItem(key) === requestId) sessionStorage.removeItem(key);
      requestId = undefined;
    }
    async function check(submissionError) {
      if (!requestId || checking) return;
      checking = true;
      recovery("Checking whether the pool accepted this job copy…");
      let receipt;
      try {
        receipt = await read(requestId);
      } catch {
        checking = false;
        if (active()) recovery("Copy status is unavailable. The request is saved. Check again when the pool responds.");
        else notify();
        return;
      }
      checking = false;
      if (receipt?.state === "accepted" && isId(receipt.job)) {
        forget();
        await accepted(receipt.job, active());
      } else if (["withdrawn", "rejected"].includes(receipt?.state)) {
        forget();
        recovery(receipt.state === "withdrawn" ? "This copy request was withdrawn." :
          (receipt.message || "The pool declined this copy request."), "Review a new copy");
      } else if (receipt?.state === "unconfirmed") {
        const context = submissionError ? submissionError.message + " " : "";
        recovery(context + "The pool has no confirmation yet. You can check again or review a retry with the same request.", "Review retry");
        if (!active()) notify();
      } else {
        recovery("The pool returned an unreadable copy status. Check again before retrying.");
        if (!active()) notify();
      }
    }
    async function submit() {
      if (!active() || sending || checking) return;
      if (!requestId) {
        const saved = sessionStorage.getItem(key);
        if (saved) {
          if (!isId(saved)) throw Error("The saved job copy reference is invalid.");
          requestId = saved;
          await check();
          return;
        }
        const id = crypto.randomUUID();
        sessionStorage.setItem(key, id);
        requestId = id;
      }
      sending = true;
      let job;
      try {
        job = (await send(requestId)).job;
        if (!isId(job)) throw Error("The pool did not return a valid job ID.");
      } catch (error) {
        await check(error);
        return;
      } finally {
        sending = false;
      }
      forget();
      await accepted(job, active());
    }
    return {
      active, close, submit,
      label: () => requestId ? "Resend same request" : "Submit new job",
      open: () => requestId ? check() : reviewQuote(),
    };
  }
  return {create, hasActive, submissionReview};
})();
