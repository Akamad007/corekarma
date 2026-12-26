import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

const script = readFileSync(new URL("../../web/app.js", import.meta.url), "utf8");
const issued = {
  id:"aaaa1111-1111-1111-1111-111111111111", scope:"consumer_read",
  source:"password", issued_at:null, expires:"2027-01-01T02:00:00Z",
};
const older = {
  ...issued, id:"bbbb2222-2222-2222-2222-222222222222", scope:"consumer",
  source:"operator", issued_at:"2027-01-01T01:00:00Z",
};
function element(tag) {
  return {
    tag, children:[], value:"", textContent:"",
    append(...nodes) { this.children.push(...nodes); },
    replaceChildren(...nodes) { this.children = nodes; },
    setAttribute(key,value) { this[key] = value; },
    querySelectorAll(name) { return this.children.flatMap(row => row.children.filter(child => child.tag === name)); },
    focus() { this.focused = true; },
    showModal() { this.open = true; },
    close() { this.open = false; this.onclose(); },
  };
}
function label(node) {
  return typeof node === "string" ? node : node.textContent + node.children.map(label).join(" ");
}

// Execute the actual session-bound request code with only in-memory responses.
function fixture() {
  const controls = new Map();
  const get = id => {
    if (!controls.has(id)) controls.set(id,element(id));
    return controls.get(id);
  };
  const calls = [], responses = [], confirmations = [];
  const context = {
    AbortSignal, AbortController, File, Headers, URLSearchParams, DOMException,
    bindNavigation() {},
    document: {
      addEventListener() {}, querySelectorAll: () => [], getElementById:get,
      createElement:element, body:{},
    },
    window:{addEventListener() {}, confirm:message => { confirmations.push(message); return false; }},
    fetch: (url,options) => {
      if (url === "/console/settings" || url === "/console/overview") return new Promise(() => {});
      calls.push({url,method:options.method,headers:options.headers});
      return responses.shift();
    },
  };
  runInNewContext(script,context);
  const panel = runInNewContext('consoleSession = {scope:"consumer",view:"fixture",requests:new AbortController()}; setClientTokenPanel',context);
  get("client-token-access").value = "read_only";
  const list = get("client-tokens");
  return {
    get, calls, responses, confirmations, panel, list, window:context.window,
    sessions:runInNewContext("setBrowserSessions",context),
    inventory: tokens => responses.push(Response.json({tokens,limit:8})),
    click: id => get(id).onclick(),
  };
}

test("password customer sees metadata, can cancel, then revoke only the selected token", async () => {
  const f = fixture();
  f.get("desktop").hidden = true;
  await f.panel(true);
  assert.equal(f.calls.length,0);
  f.get("desktop").hidden = false;
  f.inventory([{...issued,token:"do-not-display"},older]);
  await f.panel(true);
  assert.match(label(f.list),/Read-only.*Password sign-in.*Not recorded.*Job access.*Operator/);
  assert.doesNotMatch(label(f.list),/do-not-display/);
  assert.match(f.get("client-tokens-summary").textContent,/2 of 8/);
  const revoke = f.list.querySelectorAll("button")[1];
  await revoke.onclick();
  assert.equal(f.calls.length,1);
  assert.ok(f.confirmations[0].includes(older.id));
  f.window.confirm = () => true;
  f.responses.push(new Response(null,{status:204}));
  f.inventory([issued]);
  await revoke.onclick();
  assert.deepEqual(f.calls.map(c => [c.method,c.url]),[
    ["GET","/console/client-tokens"],["POST","/console/client-tokens/" + older.id + "/revoke"],
    ["GET","/console/client-tokens"],
  ]);
  for (const {headers} of f.calls) {
    assert.equal(headers.get("X-Compute-Session-View"),"fixture");
    assert.equal(headers.get("X-Compute-Console"),"1");
  }
  assert.equal(f.list.children.length,1);
  assert.ok(label(f.list).includes(issued.id));
});

test("issue shows a one-time copy, refresh reconciles revocation and failure stays unconfirmed", async () => {
  const f = fixture();
  f.inventory([]);
  await f.panel(true);
  f.responses.push(Response.json({...issued,token:"synthetic"}));
  f.inventory([issued]);
  await f.click("issue-client-token");
  assert.equal(f.get("client-token").value,"synthetic");
  assert.doesNotMatch(label(f.list),/synthetic/);
  assert.ok(f.get("client-token-expiry").textContent.includes(issued.id));
  f.window.confirm = () => true;
  f.responses.push(new Response(null,{status:503}));
  f.inventory([issued]);
  await f.list.querySelectorAll("button")[0].onclick();
  assert.match(f.get("client-token-feedback").textContent,/could not be confirmed/);
  assert.equal(f.list.children.length,1);
  f.inventory([]);
  await f.click("refresh-client-tokens");
  assert.equal(f.get("client-token").value,"");
  assert.equal(f.get("client-credential").hidden,true);
});

test("a late reply cannot reveal a token after leaving settings", async () => {
  const f = fixture();
  f.inventory([older]);
  await f.panel(true);
  const late = Promise.withResolvers();
  f.responses.push(late.promise);
  f.get("client-token-access").value = "work";
  const pending = f.click("issue-client-token");
  assert.equal(f.get("issue-client-token").disabled,true);
  f.panel(false);
  late.resolve(Response.json({...older,token:"synthetic"}));
  await pending;
  assert.equal(f.get("client-token-access").value,"read_only");
  assert.equal(f.get("client-token").value,"");
  assert.equal(f.get("issue-client-token").disabled,false);
  assert.equal(f.list.children.length,0);
  assert.equal(f.get("client-tokens-summary").textContent,"");
});

test("an unconfirmed list stays unavailable and the slot limit points to recovery", async () => {
  const f = fixture();
  f.responses.push(new Response(null,{status:503}));
  await f.panel(true);
  assert.match(f.get("client-tokens-summary").textContent,/unavailable/);
  f.responses.push(new Response(null,{status:429}));
  f.inventory([older]);
  await f.click("issue-client-token");
  assert.match(f.get("client-token-feedback").textContent,/limit reached/);
  assert.equal(f.get("client-credential").hidden,true);
  assert.equal(f.list.children.length,1);
});

test("revoking a newly issued token clears the revealed copy before the next inventory", async () => {
  const f = fixture();
  f.inventory([]);
  await f.panel(true);
  f.responses.push(Response.json({...issued,token:"synthetic"}));
  f.inventory([issued]);
  await f.click("issue-client-token");
  f.window.confirm = () => true;
  f.responses.push(new Response(null,{status:204}),new Response(null,{status:503}));
  await f.list.querySelectorAll("button")[0].onclick();
  assert.equal(f.get("client-token").value,"");
  assert.equal(f.get("client-credential").hidden,true);
  assert.match(f.get("client-token-feedback").textContent,/no longer active/);
  assert.match(f.get("client-tokens-summary").textContent,/unavailable/);
});

const passwordCustomer = {scope:"consumer",can_issue_client_token:true};
const here = {id:issued.id, current:true, method:"password", issued_at:null, expires:issued.expires};
const other = {id:older.id, current:false, method:"client_token", issued_at:older.issued_at, expires:older.expires};
const sessionList = (...sessions) => Response.json({sessions});

test("only password customers and administrators may inspect their own browser sessions", async () => {
  const f = fixture();
  const trigger = f.get("browser-sessions-open");
  for (const session of [null,{scope:"audit"},{scope:"consumer",can_issue_client_token:false}]) {
    f.sessions(session);
    assert.equal(trigger.hidden,true);
    await trigger.onclick();
  }
  assert.equal(f.calls.length,0);
  for (const session of [passwordCustomer,{scope:"admin"}]) {
    f.sessions(session);
    assert.equal(trigger.hidden,false);
    f.responses.push(sessionList({...here,cookie:"never display this"}));
    await trigger.onclick();
    const list = f.get("browser-sessions-list");
    assert.match(label(list),/This session.*Password.*Issue time unknown/);
    assert.doesNotMatch(label(list),/never display this/);
    assert.equal(list.querySelectorAll("button").length,0);
    f.click("browser-sessions-close");
    assert.equal(list.children.length,0);
    assert.equal(trigger.focused,true);
  }
});

test("revocation asks first, sends one bound request and reconciles the remaining sessions", async () => {
  const f = fixture();
  f.sessions(passwordCustomer);
  f.responses.push(sessionList(here,other));
  await f.click("browser-sessions-open");
  const list = f.get("browser-sessions-list");
  const [revoke] = list.querySelectorAll("button");
  await revoke.onclick();
  assert.equal(f.calls.length,1);
  assert.ok(f.confirmations[0].includes(other.id));
  assert.match(f.confirmations[0],/copies.*client tokens stay active/);
  f.window.confirm = () => true;
  f.responses.push(new Response(null,{status:204}),sessionList(here));
  await Promise.all([revoke.onclick(),revoke.onclick()]);
  const base = "/console/browser-sessions";
  assert.deepEqual(f.calls.map(c => [c.method,c.url]),[
    ["GET",base],["POST",base + "/" + other.id + "/revoke"],["GET",base],
  ]);
  for (const {headers} of f.calls) {
    assert.equal(headers.get("X-Compute-Session-View"),"fixture");
    assert.equal(headers.get("X-Compute-Console"),"1");
  }
  assert.equal(list.children.length,1);
  const feedback = f.get("browser-sessions-feedback");
  assert.match(feedback.textContent,/Session revoked/);
  assert.equal(feedback.focused,true);
});

test("lost revocation response stays unconfirmed and refresh failure removes stale controls", async () => {
  const f = fixture();
  f.sessions(passwordCustomer);
  f.responses.push(sessionList(here,other));
  await f.click("browser-sessions-open");
  f.window.confirm = () => true;
  f.responses.push(Promise.reject(new TypeError()),new Response(null,{status:503}));
  const list = f.get("browser-sessions-list");
  await list.querySelectorAll("button")[0].onclick();
  assert.match(f.get("browser-sessions-feedback").textContent,/unconfirmed.*Refresh to retry/);
  assert.equal(list.children.length,0);
  f.responses.push(sessionList(here));
  await f.click("browser-sessions-refresh");
  assert.equal(list.children.length,1);
  assert.equal(f.calls.filter(c => c.method === "POST").length,1);
});

test("sign-out while reading clears the dialog and ignores late replies", async () => {
  const f = fixture();
  f.sessions(passwordCustomer);
  const {promise,resolve} = Promise.withResolvers();
  f.responses.push(promise);
  const read = f.click("browser-sessions-open");
  f.sessions(null);
  resolve(sessionList(here,other));
  await read;
  assert.equal(f.get("browser-sessions").open,false);
  assert.equal(f.get("browser-sessions-list").children.length,0);
  assert.equal(f.get("browser-sessions-feedback").textContent,"");
});
