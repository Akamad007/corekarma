import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

const app = readFileSync(new URL("../../web/app.js", import.meta.url), "utf8");

// Load the classic browser script with no network or browser session.
function accessControl(disabled) {
  const requests = [];
  const prompts = [];
  const feedback = {};
  const context = {
    AbortSignal, File,
    fetch: () => new Promise(() => {}), // Initial overview and settings stay pending.
    bindNavigation() {},
    document: {
      addEventListener() {},
      querySelectorAll: () => [],
      getElementById: id => id === "feedback" ? feedback : {},
      createElement: () => ({ setAttribute() {} }),
    },
    window: {
      addEventListener() {},
      confirm: message => prompts.push(message) === 2,
    },
  };
  runInNewContext(app, context);
  context.request = async (url, method, token, body) => {
    requests.push({ url, method, disabled: body.disabled });
    return { ok: true };
  };
  context.loadRecords = async () => {};
  const button = context.accessButton({ username: "sample-user", account: "sample-id", disabled });
  return { button, prompts, requests, feedback };
}

for (const disabled of [false, true]) {
  const action = disabled ? "Restore access" : "Suspend";
  test(`${action} explains the impact and sends a change only after confirmation`, async () => {
    const { button, prompts, requests, feedback } = accessControl(disabled);
    assert.equal(button.textContent, action);
    await button.onclick(); // Cancel
    assert.equal(requests.length, 0);
    assert.equal(feedback.textContent, undefined);
    assert.equal(prompts.length, 1);
    for (const detail of [/sample-user/, /sign/i, /schedule/i, /tokens/i, /provider certificates/i, /revoke/i, /history/i]) {
      assert.match(prompts[0], detail);
    }
    assert.match(prompts[0], disabled ? /new dispatches can resume/i : /requests termination/i);
    await button.onclick(); // Confirm
    assert.deepEqual(prompts, [prompts[0], prompts[0]]);
    assert.deepEqual(requests, [{
      url: "/console/admin/accounts/sample-id/access", method: "POST", disabled: !disabled,
    }]);
    assert.match(feedback.textContent, /sample-user/);
    assert.equal(button.disabled, false);
  });
}

// Account control tests use a synthetic DOM and session. No real account or
// coordinator is involved, including when the POST response is lost.
function incident({scope = "admin", administrator = false, disabled = false} = {}) {
  const ids = new Map(), calls = [], prompts = [];
  const fixture = {calls, prompts, confirm:true};
  function element(tag) {
    return {
      tag, children:[], textContent:"", isConnected:true,
      append(...children) { this.children.push(...children); },
      prepend(...children) { this.children.unshift(...children); },
      replaceChildren(...children) { this.children = children; },
      setAttribute(name,value) { this[name] = value; },
      focus() { fixture.focus = this; },
      scrollIntoView() {},
      querySelector(selector) {
        for (const child of this.children) {
          if (child.tag === selector || "#" + child.id === selector) return child;
          const descendant = child.querySelector?.(selector);
          if (descendant) return descendant;
        }
      },
    };
  }
  function get(id) {
    if (!ids.has(id)) ids.set(id,element(id));
    return ids.get(id);
  }
  const context = {
    AbortSignal, AbortController, File, Headers, URLSearchParams, CustomEvent,
    crypto: {randomUUID: () => "c06874f5-61a3-4281-9bc5-ba465742a587"},
    clearTimeout() {}, setTimeout() {},
    fetch: () => new Promise(() => {}), bindNavigation() {},
    document: {
      addEventListener() {}, dispatchEvent() {}, querySelectorAll: () => [],
      getElementById:get, createElement:element,
    },
    window: {
      addEventListener() {},
      confirm:message => { prompts.push(message); return fixture.confirm; },
    },
  };
  runInNewContext(app,context);
  context.scope = scope;
  runInNewContext('consoleSession = {scope,view:"fixture",requests:new AbortController()}',context);
  const access = {administrator,disabled,sessions:2,consumer_tokens:3,pending_enrollments:4,pools:[],spend_limits:[]};
  const panel = get("customer-access-panel");
  const path = "/console/admin/accounts/sample-id/";
  get("record-kind").options = [1];
  get("record-kind").value = "accounts";
  const view = "a".repeat(64);
  context.fetch = async (url,options) => {
    calls.push({url, ...options});
    if (url === path + "manage") {
      if (fixture.mutation) return fixture.mutation();
      Object.assign(access,{disabled:true,sessions:0,consumer_tokens:0,pending_enrollments:0});
      return Response.json({updated:true});
    }
    if (fixture.readFailure) return new Response(null,{status:503});
    if (url === "/console/overview") return Response.json({scope, session_view:view, customers:{suspended:Number(access.disabled)}});
    if (url === "/console/admin?kind=accounts") return Response.json({records:[{disabled:access.disabled}]});
    if (url === path + "activity") return Response.json({username:"sample-user", account:"sample-id",access,usage:[]});
    throw Error("Unexpected URL " + url);
  };
  // Exercise real refresh, directory and detail loading without unrelated tables.
  context.renderCustomerSummary = customers => { fixture.suspended = customers.suspended; };
  context.renderCustomers = records => { fixture.disabled = records[0].disabled; };
  context.renderCustomerCapacity = context.renderCustomerUsage = context.renderCustomerJobAttention = () => {};
  context.recordLink = () => element("a");
  context.renderCustomerAccess("sample-id","sample-user",{...access},[null]);
  return Object.assign(fixture,{get, panel, button:()=>panel.querySelector("#contain-customer"),
    accessButton:context.accessButton({account:"sample-id",username:"sample-user",disabled}),
    grantForm:()=>panel.querySelector("form"),
    grantRequest:request=>{ context.request = request; },
    reopen:()=>context.showCustomerActivity("sample-id"),
    close:context.closeCustomerActivity});
}

test("only an administrator viewing a non-admin customer can contain an account", () => {
  for (const scope of ["consumer","audit"]) assert.equal(incident({scope}).button(),undefined);
  assert.equal(incident({administrator:true}).button(),undefined);
  for (const disabled of [true,false]) {
    assert.equal(incident({disabled}).button().textContent,"Suspend and revoke access");
  }
});

test("a lost grant response retries the same operation", async () => {
  const live = incident();
  const form = live.grantForm();
  form.reportValidity = () => true;
  form.reset = () => {};
  const [amountLabel, reasonLabel, button, status] = form.children;
  amountLabel.children[0].valueAsNumber = 10;
  reasonLabel.children[0].value = "Synthetic test funding";
  const grants = [];
  live.grantRequest(async (path, method, _, body) => {
    assert.equal(path, "/console/admin/accounts/sample-id/credit-grants");
    assert.equal(method, "POST");
    grants.push(body);
    if (grants.length === 1) throw Error("response lost");
    return Response.json({grant:body.operation,credits:body.credits,replayed:true});
  });
  const submit = () => form.onsubmit({preventDefault() {}});
  await submit();
  assert.equal(button.textContent, "Retry same grant");
  assert.match(status.textContent, /unconfirmed/);
  await submit();
  assert.deepEqual(grants[0], grants[1]);
  assert.equal(live.prompts.length, 1);
  assert.match(status.textContent, /10 compute credits granted/);
});

test("cancelling containment explains current counts and leaves an already suspended customer alone", async () => {
  const f = incident({disabled:true});
  f.confirm = false;
  const button = f.button();
  await button.onclick();
  assert.equal(f.calls.length,0);
  assert.equal(f.button(),button);
  for (const detail of [/sample-user/,/sample-id/,/2 browser sessions/,/3 customer API tokens/,
    /4 pending provider enrollment codes/,/termination/,/history/,/certificates/,/passwords/,
    /OIDC/,/operator credentials/,/peer permits/,/before restoring/,/fresh tokens/]) {
    assert.match(f.prompts[0],detail);
  }
});

test("one confirmed containment refreshes directory, totals and the selected customer's access", async () => {
  const f = incident();
  const button = f.button();
  await Promise.all([button.onclick(),button.onclick()]);
  assert.equal(f.prompts.length,1);
  assert.equal(f.calls.filter(c => c.method === "POST").length,1);
  const post = f.calls[0];
  assert.equal(post.url,"/console/admin/accounts/sample-id/manage");
  assert.deepEqual(JSON.parse(post.body),{action:"contain_account"});
  assert.equal(post.headers.get("X-Compute-Session-View"),"fixture");
  assert.equal(post.headers.get("X-Compute-Console"),"1");
  assert.equal(f.disabled,true);
  assert.equal(f.suspended,1);
  assert.notEqual(f.button(),button);
  assert.ok(f.panel.querySelector("details").open);
  assert.match(f.panel.querySelector("details").children[1].textContent,/0 unexpired browser sessions/);
  assert.match(f.focus.textContent,/sample-user suspended/);
});

test("a lost response is unconfirmed, reconciled and never automatically retried", async () => {
  const f = incident();
  f.mutation = () => { throw new TypeError("offline"); };
  await f.button().onclick();
  assert.equal(f.calls.filter(c => c.method === "POST").length,1);
  assert.equal(f.disabled,false);
  assert.ok(f.button());
  assert.match(f.focus.textContent,/could not be confirmed/);
});

test("a rejected containment does not report success or leave the original controls active", async () => {
  const f = incident();
  const button = f.button();
  f.mutation = () => new Response(null,{status:403});
  await button.onclick();
  await button.onclick();
  assert.equal(f.calls.filter(c => c.method === "POST").length,1);
  assert.equal(f.disabled,false);
  assert.notEqual(f.button(),button);
  assert.match(f.focus.textContent,/could not be confirmed/);
});

test("failed reconciliation removes stale controls without reversing confirmed success", async () => {
  const f = incident();
  f.readFailure = true;
  await f.button().onclick();
  assert.equal(f.button(),undefined);
  assert.equal(f.get("customer-audit").hidden,true);
  assert.equal(f.focus,f.get("feedback"));
  assert.match(f.focus.textContent,/suspended.*could not reload/);
});

test("closing activity during containment does not reopen it or steal focus", async () => {
  const f = incident({disabled:true});
  const pending = Promise.withResolvers();
  f.mutation = () => pending.promise;
  const result = f.button().onclick();
  await Promise.resolve();
  await f.accessButton.onclick();
  await f.reopen();
  assert.equal(f.calls.length,1);
  assert.equal(f.prompts.length,1);
  f.close();
  f.focus = null;
  pending.resolve(Response.json({updated:true}));
  await result;
  assert.equal(f.get("customer-audit").hidden,true);
  assert.equal(f.focus,null);
  assert.equal(f.disabled,true);
});
