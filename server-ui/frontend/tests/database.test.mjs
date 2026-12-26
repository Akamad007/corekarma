import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";
import { allow, change, rowAction } from "../src/database-policy.ts";

const membership = {
  name:"pool_members", actions:["add","delete"],
  columns:["pool","account"].map(name => ({name,type:"text",redacted:false})),
};
const account = "aaaabbbb-1111-2222-3333-444444444444";
const reason = "Approved for private testing";
const form = (...pairs) => {
  const data = new FormData();
  for (const [name,value] of pairs) data.set(name,value);
  return data;
};

test("mutations require an allowed table, action and visible keys", () => {
  for (const table of [
    {...membership,name:"tokens"},
    {...membership,actions:[]},
    {...membership,columns:membership.columns.map(c => ({...c,redacted:true}))},
  ]) {
    assert.equal(allow(table,"add"),false);
    assert.equal(allow(table,"delete"),false);
    assert.throws(() => change(table,form(["reason",reason]),null));
  }
});

test("adding a membership requires a reason and excludes unknown fields and row versions", () => {
  const fields = form(["account",account.toUpperCase()],["pool","lab"],["extra","ignored"],["version","ignored"]);
  for (const value of ["", "  short  ", "a".repeat(241), "multiple\nlines"]) {
    fields.set("reason",value);
    assert.throws(() => change(membership,fields,null),/one line/);
  }
  fields.set("reason",reason);
  assert.deepEqual(change(membership,fields,null),{action:"add",values:{account,pool:"lab"},reason});
});

test("deleting limits uses the original row values and version, never form overrides", () => {
  const values = {tenant:account,outstanding_tasks:"25",schedules:"2"};
  const table = {...membership,name:"admission_limits",columns:Object.keys(values).map(name => ({name,redacted:false}))};
  const fields = form(["reason",reason],["tenant","ignored"]);
  assert.throws(() => change(table,fields,{values,version:""}));
  assert.deepEqual(change(table,fields,{version:"v1",values}),
    {action:"delete",values,version:"v1",reason});
});

const credentials = {
  name:"tokens", actions:["revoke"],
  columns:["management_id","account","scope","issued_at","expires","consumed"].map(name => ({name,redacted:false})),
};
const session = {...credentials,name:"console_sessions"};
const identity = {management_id:"77777777-1111-2222-3333-444444444444",account,scope:"consumer"};
const active = {revocable:true,version:"v2",values:{...identity,expires:"2030-01-01",consumed:null}};

test("revocation uses only server identity, original version and a one-line audit reason", () => {
  for (const [table,scope] of [[credentials,"consumer"],[credentials,"consumer_read"],[session,"consumer"]]) {
    const row = {...active,values:{...active.values,scope}};
    const fields = form(["reason",reason],["account","ignored"],["management_id","ignored"],["scope","ignored"],["version","ignored"]);
    assert.equal(rowAction(table,row),"revoke");
    assert.deepEqual(change(table,fields,row),{action:"revoke",values:{...identity,scope},reason,version:active.version});
    for (const value of ["", "short", "two\nlines", "a".repeat(241)]) {
      fields.set("reason",value);
      assert.throws(() => change(table,fields,row),/one line/);
    }
  }
});

test("only explicitly revocable customer records get a row action", () => {
  for (const table of [credentials,session]) {
    for (const row of [
      {...active,revocable:false}, {...active,revocable:undefined}, {...active,revocable:"true"},
      {...active,version:""}, {...active,values:{...identity,management_id:null}},
      ...["admin","audit","operator",...(table === session ? ["consumer_read"] : [])]
        .map(scope => ({...active,values:{...identity,scope}})),
    ]) {
      assert.equal(rowAction(table,row),undefined);
      assert.throws(() => change(table,form(["reason",reason]),row));
    }
    const unrestricted = {...table,actions:["add","delete","revoke"]};
    assert.equal(allow(unrestricted,"delete"),false);
    assert.equal(allow(unrestricted,"add"),false);
    for (const blocked of [
      {...table,actions:["add","delete"]}, {...table,name:"console_passwords"},
      {...table,columns:table.columns.map(c => ({...c,redacted:c.name === "management_id"}))},
    ]) {
      assert.equal(rowAction(blocked,active),undefined);
      assert.throws(() => change(blocked,form(["reason",reason]),active));
    }
  }
  assert.equal(allow({...membership,actions:["revoke"]},"revoke"),false);
});

const script = readFileSync(new URL("../../web/app.js",import.meta.url),"utf8");

function entry(pathname) {
  const controls = new Map();
  const get = id => {
    if (!controls.has(id)) controls.set(id,{setAttribute(){},replaceChildren(){}});
    return controls.get(id);
  };
  const calls = [];
  const context = {
    AbortSignal,AbortController,File,Headers,URLSearchParams,DOMException,
    location:{pathname,hash:"#database"},bindNavigation() {}, clearTimeout() {}, Event,
    document:{addEventListener(){},querySelectorAll:()=>[],getElementById:get,body:{},dispatchEvent(){}},
    window:{addEventListener(){}},
    fetch:(url,options) => {
      if (url === "/console/settings" || url === "/console/overview") return new Promise(() => {});
      calls.push([url,options.method,Object.keys(JSON.parse(options.body)).sort()]);
      return new Response(null,{status:403});
    },
  };
  runInNewContext(script,context);
  return {calls,get,context};
}

test("password sign-in uses the matching entry, and the admin entry blocks other login methods", async () => {
  for (const pathname of ["/","/admin","/admin/"]) {
    const {calls,context} = entry(pathname);
    const admin = pathname !== "/";
    assert.equal(runInNewContext("authState.admin",context),admin);
    if (admin) {
      for (const mode of ["token","invite","signup"]) {
        await assert.rejects(context.authenticate({mode}),/Administrator password/);
      }
    }
    await assert.rejects(context.authenticate({mode:"password",username:"example",password:""}),/Sign-in failed/);
    assert.deepEqual(calls,[[admin ? "/console/admin/password-session" : "/console/password-session","POST",["password","username"]]]);
  }
});

test("a regular sign-in cannot open the admin database even with a hash link", async () => {
  for (const scope of ["consumer","audit","admin"]) {
    const {context,get} = entry("/admin");
    runInNewContext("renderSignIn = () => {}",context);
    context.fetch = () => Response.json({scope,session_view:"0".repeat(64),admin_database:false});
    await context.refresh();
    assert.equal(runInNewContext("consoleSession",context),null);
    assert.equal(get("workspace").hidden,true);
    assert.equal(get("admin-database").hidden,true);
  }
});

test("audit rows distinguish CLI retries, shared database logins and browser administrators", () => {
  const {context} = entry("/admin");
  // Inspect cell text before it reaches the DOM.
  context.summaryCell = (primary,secondary) => ({primary,secondary});
  context.recordButton = () => "Inspect";
  context.formatDate = () => "Time";
  const details = {source:"operator_cli",database_login:"pool",table:"pool_members",pool:"lab",granted:true,changed:false};
  const row = {event:"console.membership_changed",entity:account,details};
  const cells = context.historyRow(row);
  assert.equal(cells[1].primary,"Granted pool access");
  assert.equal(cells[1].secondary,"pool_members");
  assert.equal(cells[2].secondary,"CLI · pool");
  assert.equal(cells[4],"No change · lab");
  assert.equal(context.historyRow({...row,details:{source:"operator_cli"}})[2].secondary,"Server CLI");
  const browser = context.historyRow({...row,details:{operator:account,reason}});
  assert.equal(browser[2].secondary,"By aaaabbbb…");
  assert.equal(browser[4],reason);
});
