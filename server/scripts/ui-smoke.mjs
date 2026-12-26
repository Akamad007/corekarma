import fs from 'node:fs/promises';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {setTimeout as sleep} from 'node:timers/promises';
// Use only a dedicated muted Firefox test profile and the labeled demo.
const endpoint = process.argv[2] ?? "http://127.0.0.1:18956";
const port = Number(process.argv[3] ?? 18954);
const output = process.argv[4] ?? "/tmp/compute-pool-ui-smoke";
await fs.mkdir(output,{recursive:true,mode:0o700});
const ws = new WebSocket(`ws://127.0.0.1:${port}/session`);
await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
const pending = new Map();
let seq = 0;
ws.onmessage = event => {
  const m = JSON.parse(event.data);
  if (m.method === "log.entryAdded" && m.params.level === "error") console.error("Browser",m.params.text);
  if (!pending.has(m.id)) return;
  const [resolve, reject] = pending.get(m.id);
  pending.delete(m.id);
  if (m.type === 'error') reject(Error(m.message)); else resolve(m.result);
};
const send = (method, params={}) => new Promise((resolve,reject) => {
  const id = ++seq;
  pending.set(id,[resolve,reject]);
  ws.send(JSON.stringify({id,method,params}));
});
await send('session.new',{capabilities:{alwaysMatch:{unhandledPromptBehavior:{default:"accept"}}}});
let {context} = await send('browsingContext.create',{type:'tab'});
const target = {context};
const evaluate = async expression => {
  const result = await send('script.evaluate',{expression,target,awaitPromise:true});
  if (result.type === 'exception') throw Error(result.exceptionDetails.text);
  return result.result.value;
};
const check = async (expr, timeout = 3000) => {
  const deadline = Date.now() + timeout;
  do {
    if (await evaluate(expr)) return;
    await sleep(100);
  } while (Date.now() < deadline);
  throw Error('DOM check failed: ' + expr + ' · ' + await evaluate('document.querySelector("#message")?.textContent || document.querySelector("[role=status]")?.textContent'));
};
const click = selector => evaluate(`document.querySelector(${JSON.stringify(selector)}).click()`);
const changeControl = async (id,value) => evaluate(`{const field=document.getElementById(${JSON.stringify(id)});field.value=${JSON.stringify(value)};field.dispatchEvent(new Event(['job-rate','job-budget'].includes(field.id)?'input':'change'));}`);
const clickText = async (label, prefix = "#member-data") => {
  const button = `[...document.querySelectorAll(${JSON.stringify(prefix + " button")})].find(button=>button.textContent===${JSON.stringify(label)})`;
  await check(`Boolean(${button})`);
  await evaluate(button+".click()");
};
const shot = async name => {
  if (process.argv.includes('--no-screenshots')) return;
  const {data} = await send('browsingContext.captureScreenshot',{context});
  await fs.writeFile(output + '/' + name + '.png',Buffer.from(data,'base64'),{mode:0o600});
};
const navigate = path => send('browsingContext.navigate',{context,url:new URL(path,endpoint).href,wait:'complete'});
async function runtimeQueueNotice(path, selector, frame) {
  await evaluate(`{
    const live=window.fetch;
    const observed_at=new Date().toISOString();
    window.restoreQueueFetch=()=>{window.fetch=live;};
    window.fetch=async (...args)=>{
      const response=await live(...args);
      if (String(args[0]).split('?')[0] !== ${JSON.stringify(path)} || !response.ok) return response;
      const result=await response.json();
      result.detail.queue_capacity={status:'owned_runtime_unavailable',observed_at};
      return Response.json(result);
    };
  }`);
  const panel = `document.querySelector(${JSON.stringify(selector + ' .queue-finding')})`;
  await clickText('Refresh tasks',selector);
  await check(`${panel}?.textContent.includes('Open Diagnostics in Machine Console') && ${panel}.textContent.includes('Runtime update')`);
  await evaluate(`${panel}.scrollIntoView({block:'center'})`);
  await shot(frame);
  await evaluate("window.restoreQueueFetch()");
  await clickText('Refresh tasks',selector);
  await check(`!${panel}?.textContent.includes('Runtime update')`);
  console.log(`Firefox verified runtime outage and recovery in ${frame}.`);
}
async function pressKey(value) {
  await send("input.performActions", {context, actions: [{
    type: "key", id: "ui-controls",
    actions: [{type: "keyDown", value}, {type: "keyUp", value}],
  }]});
}

async function checkUsageFilters(container, rows, screenshot) {
  const form = container + " .usage-filters";
  const field = key => `document.querySelector(${JSON.stringify(form + ' [name="' + key + '"]')})`;
  const apply = values => evaluate(`{
    ${Object.entries(values).map(([key,value]) => `${field(key)}.value=${JSON.stringify(value)}; ${field(key)}.dispatchEvent(new Event("input",{bubbles:true}));`).join("\n")}
    document.querySelector(${JSON.stringify(form)}).requestSubmit();
  }`);
  const status = `document.querySelector(${JSON.stringify(container + "-status")})?.textContent`;
  const result = `document.querySelectorAll(${JSON.stringify(rows + " tbody tr")}).length`;
  await apply({job:"",role:"provider",asset:"purchased-usd"});
  await check(`${status}?.includes("Page 1 · 5 entries") && ${result}===5`);
  await clickText("Next page", container);
  await check(`${status}?.includes("Page 2 · 2 entries") && ${result}===2`);
  const exportName = "Export all matches (CSV)";
  const exportStatus = `document.querySelector(${JSON.stringify(container + "-export-status")})?.textContent`;
  await evaluate(`{
    const live = window.fetch;
    window.fetch = (path,...args) => {
      if (!String(path).includes("/usage/export?")) return live(path,...args);
      window.fetch = live;
      return Promise.resolve(new Response(JSON.stringify({
        error:"More than 10,000 usage entries match. Narrow the filters and try again.",
      }),{status:422}));
    };
  }`);
  await clickText(exportName,container);
  await check(`${exportStatus}?.includes("Narrow the filters") && ${result}===2`);
  await evaluate(`{
    window.savedUsageCsv = null;
    const makeUrl = URL.createObjectURL.bind(URL);
    const anchorClick = HTMLAnchorElement.prototype.click;
    URL.createObjectURL = function(blob) {
      if (blob.type.startsWith("text/csv")) window.savedUsageCsv = {data:blob.text()};
      return makeUrl(blob);
    };
    HTMLAnchorElement.prototype.click = function() {
      if (this.download === "compute-pool-usage.csv") window.savedUsageCsv.filename = this.download;
      return anchorClick.call(this);
    };
    window.restoreUsageDownload = () => {
      URL.createObjectURL = makeUrl;
      HTMLAnchorElement.prototype.click = anchorClick;
    };
  }`);
  await clickText(exportName,container);
  await check(`${exportStatus}?.startsWith("CSV ready") && window.savedUsageCsv?.filename === "compute-pool-usage.csv"`);
  const statement = (await evaluate("window.savedUsageCsv.data")).trim().split("\n");
  assert.equal(statement.length,8);
  assert.equal(statement.slice(1).every(row => row.includes(",provider,purchased-usd,settled,")),true);
  await evaluate("window.restoreUsageDownload()");
  await apply({from:"2026-11-03",through:"2026-11-03"});
  await check(`${status}?.includes("Page 1 · 1 entry") && ${result}===1`);
  await check(`document.querySelector(${JSON.stringify(rows)})?.textContent.includes("UTC")`);
  await send('browsingContext.setViewport',{context,viewport:{width:320,height:800}});
  await check(`document.documentElement.scrollWidth === 320 && document.querySelector(${JSON.stringify(form)}).scrollWidth <= document.querySelector(${JSON.stringify(form)}).clientWidth`);
  await check(`[${field("asset")},${field("from")},${field("through")}].every(input => input.getBoundingClientRect().width >= 200)`);
  await evaluate(`window.scrollBy(0,document.querySelector(${JSON.stringify(form)}).getBoundingClientRect().top - 96)`);
  await shot(screenshot);
  await apply({from:"2026-11-04",through:"2026-11-03"});
  await check(`${field("through")}.validity.customError && ${result}===1 && ${exportStatus}?.includes("before exporting")`);
  await apply({from:"2026-11-17",through:"2026-11-17"});
  await check(`document.querySelector(${JSON.stringify(rows)})?.textContent.includes("No usage matches these filters.")`);
  await clickText("Clear filters", container);
  await check(`${result}===5 && document.activeElement === ${field("job")}`);
  await check(`!document.querySelector(${JSON.stringify(rows)})?.textContent.includes("Sample 3")`);
  await apply({job:"  sAmPlE 3  "});
  await check(`${result}===1 && document.querySelector(${JSON.stringify(rows + " .usage-job-identity strong")})?.textContent === "Sample 3"`);
  await check(`document.querySelector(${JSON.stringify(rows + " .usage-job-identity")})?.textContent.includes("Job 5e58414d")`);
  await evaluate(`window.scrollBy(0,document.querySelector(${JSON.stringify(container)}).getBoundingClientRect().top - 80)`);
  await shot(screenshot.replace("usage-search","usage-job-name"));
  await clickText("View usage", rows);
  await check("Boolean([...document.querySelectorAll('.usage-job-title,#usage-detail-title')].find(heading=>heading.checkVisibility() && heading.textContent==='Sample 3 usage'))");
  await apply({job:"5E58414D-C638-4070-BA40-E99BFD000002"});
  await check(`${status}?.includes("1 entry") && ${result}===1`);
  await clickText("Clear filters", container);
  await check(`${result}===5`);
}
async function checkSignInTour() {
  const checkTour = () => check("document.querySelector('#workspace-tour h2')?.textContent === 'Overview' && document.querySelector('#show-tour').getAttribute('aria-expanded') === 'true'");
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await navigate('/auth-demo/');
  await check("document.querySelector('#password-login')?.checkVisibility() && document.querySelector('#use-signup').checkVisibility()");
  await evaluate(`document.querySelector('#username').value = 'demo-account';
    const password = document.querySelector('#password');
    password.value = 'wrong-fixture-password';
    password.focus();`);
  await send('input.performActions',{context,actions:[{type:'key',id:'server-auth-enter',actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
  await check("document.querySelector('#auth-feedback').textContent.includes('Check your username and password') && document.querySelector('#username').value === 'demo-account' && !document.querySelector('#password').value && document.activeElement.id === 'password'");
  await evaluate("document.querySelector('#password').value='synthetic-long-password'; document.querySelector('#password-login').requestSubmit()");
  await check("document.querySelector('#workspace').checkVisibility() && !document.querySelector('#password-login') && document.activeElement.id === 'main-content'");
  await checkTour();
  await clickText("Next", "#workspace-tour");
  await check("document.querySelector('#workspace-tour h2').textContent === 'Settings'");
  await clickText("Back", "#workspace-tour");
  await checkTour();
  await evaluate("document.querySelector('#workspace-tour button').focus()");
  await pressKey("\uE00C");
  await check("document.querySelector('#workspace-tour').hidden && document.activeElement.id === 'show-tour'");
  await click('#refresh');
  await check("document.querySelector('.setup-checklist')?.textContent.includes('earlier grant') && document.querySelector('#workspace-tour').hidden");
  await navigate('/auth-demo/');
  await check("document.querySelector('.setup-checklist') && document.querySelector('#workspace-tour').hidden");
  await click('#show-tour');
  await checkTour();
  await clickText("Open Overview", "#workspace-tour");
  await check("document.querySelector('#workspace-tour').hidden && document.querySelector('.setup-checklist')");
  await click('#logout');
  await check("document.querySelector('#password-login')?.checkVisibility() && document.querySelector('#auth-feedback').textContent === 'Signed out.'");
  await evaluate("document.querySelector('#use-password').focus()");
  await pressKey("\uE014"); // ArrowRight
  await check("document.activeElement.id === 'use-token' && document.querySelector('#login')?.checkVisibility()");
  await pressKey("\uE014");
  await check("document.activeElement.id === 'use-signup'");
  await pressKey(" ");
  await check("document.querySelector('#signup')?.checkVisibility() && document.querySelector('#use-signup').checked");
  await evaluate("document.querySelector('#new-username').value='disconnected-demo'; document.querySelector('#new-password').value='synthetic-long-password'; document.querySelector('#signup').requestSubmit()");
  await check("document.querySelector('#auth-feedback').textContent.includes('Try signing in with the password you chose') && document.querySelector('#new-username').value === 'disconnected-demo' && !document.querySelector('#new-password').value");
  await evaluate("document.querySelector('#new-username').value='existing-demo'; document.querySelector('#new-password').value='synthetic-long-password'; document.querySelector('#signup').requestSubmit()");
  await check("document.querySelector('#auth-feedback').textContent.includes('username is unavailable') && document.querySelector('#new-username').value === 'existing-demo' && !document.querySelector('#new-password').value");
  await evaluate("document.querySelector('#new-username').value='new-demo'; document.querySelector('#new-password').value='synthetic-long-password'; document.querySelector('#signup').requestSubmit()");
  await checkTour();
  await check("document.querySelector('.setup-checklist')?.open && document.querySelector('.setup-checklist').textContent.includes('Earn 10 credits once') && document.querySelectorAll('.setup-checklist .setup-done').length === 1");
  await shot("server-signup-tour");
  await send("browsingContext.setViewport",{context,viewport:{width:390,height:844}});
  await check("document.documentElement.scrollWidth <= 390");
  await shot("server-signup-tour-mobile");
  await clickText("Skip tour", "#workspace-tour");
  await check("document.querySelector('#workspace-tour').hidden");
  await click('#logout');
  await check("document.querySelector('#use-invite')?.checkVisibility()");
  await click('#use-invite');
  await evaluate("document.querySelector('#invite-user').value='invited-example'; document.querySelector('#invite-code').value='a'.repeat(64); document.querySelector('#invite-password').value='synthetic-long-password'; document.querySelector('#accept-invitation').requestSubmit()");
  await check("document.querySelector('#auth-feedback').textContent.includes('current invitation code') && !document.querySelector('#invite-code').value && !document.querySelector('#invite-password').value && document.querySelector('#invite-user').value === 'invited-example'");
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await check("document.documentElement.scrollWidth <= 390 && document.querySelector('#use-invite').checked");
  await shot('server-react-invitation-mobile');
  await evaluate("document.querySelector('#invite-code').value='b'.repeat(64); document.querySelector('#invite-password').value='synthetic-long-password'; document.querySelector('#accept-invitation').requestSubmit()");
  await checkTour();
  for (const method of ['api','oidc']) {
    await click('#logout');
    await check("document.querySelector('#use-token')?.checkVisibility()");
    await click('#use-token');
    await evaluate(`document.querySelector('#method').value=${JSON.stringify(method)};
      document.querySelector('#secret').value='bad-fixture-token'; document.querySelector('#login').requestSubmit()`);
    await check("document.querySelector('#auth-feedback').textContent.includes(" + JSON.stringify(method === 'api' ? 'credential and its scope' : 'identity provider token was rejected') + ") && !document.querySelector('#secret').value && document.activeElement.id === 'secret'");
    await evaluate(`document.querySelector('#secret').value=${method === 'api' ? "'c'.repeat(64)" : "'synthetic-identity-access-token'"}; document.querySelector('#login').requestSubmit()`);
    await checkTour();
  }
  await click('#logout');
  console.log('Firefox verified React server sign-in, signup, invitation, API token and identity token entry using synthetic credentials.');

  await navigate('/operator-demo/');
  await check("document.querySelector('#administration').checkVisibility() && document.querySelector('#workspace-tour').hidden");
  await click('#show-tour');
  await check("document.querySelector('#workspace-tour h2')?.textContent === 'Customers'");
  await clickText('Next','#workspace-tour');
  await clickText('Next','#workspace-tour');
  await check("document.querySelector('#workspace-tour h2')?.textContent === 'Fleet'");
  await shot('server-admin-tour');
  await clickText('Open Fleet','#workspace-tour');
  await check("document.querySelector('#page-title').textContent === 'Fleet' && document.querySelector('#workspace-tour').hidden");
  console.log("Firefox verified automatic sign-in and signup tours, the new account checklist, refresh, keyboard dismissal, reopening and admin navigation.");}

let pickupReference;
let pickupReferenceFile;
async function checkClientTokens() {
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await navigate('/');
  await check("document.querySelector('#member-workspace')?.checkVisibility()");
  await click('[data-page=settings]');
  const ready = count => check(`document.querySelector('#client-tokens-summary').textContent.includes('${count} of 8') &&
    document.querySelectorAll('#client-tokens li').length === ${count} && !document.querySelector('#issue-client-token').disabled`);
  await ready(0);
  await check("document.querySelector('#member-health').dataset.connected === 'true'");
  await click('#issue-client-token');
  await ready(1);
  await check("document.querySelector('#client-token-expiry').textContent.includes('Read-only')");
  await changeControl('client-token-access','work');
  await click('#issue-client-token');
  await ready(2);
  await click('#hide-client-token');
  await check("document.querySelector('#client-token').value === '' && document.querySelector('#client-credential').hidden");
  await evaluate("window.scrollTo(0,0)");
  await shot('client-token-inventory');
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await evaluate("document.querySelector('#client-tokens-summary').scrollIntoView({block:'center'})");
  await check("document.documentElement.scrollWidth <= innerWidth && [...document.querySelectorAll('#client-tokens button')].every(b=>b.getBoundingClientRect().right <= innerWidth)");
  await shot('client-token-inventory-mobile');
  await evaluate("window.realConfirm=window.confirm;window.confirm=message=>{window.promptText=message;return false;}");
  await click('#client-tokens button');
  await check("window.promptText.includes(document.querySelector('#client-tokens code').textContent)");
  await ready(2);
  await evaluate("window.confirm=()=>true");
  await click('#client-tokens button');
  await ready(1);
  await check("document.querySelector('#client-tokens').textContent.includes('Read-only')");
  await click('#refresh-client-tokens');
  await ready(1);
  await click('#client-tokens button');
  await ready(0);
  await evaluate("window.confirm=window.realConfirm");
  console.log('Firefox verified client token list, issue, hide, cancel, selective revoke and refresh.');
}

async function checkBrowserSessions() {
  const opener = "document.querySelector('#browser-sessions-open')";
  const dialog = "document.querySelector('#browser-sessions')";
  const row = '#browser-sessions-list li[data-session-id]';
  const rows = `[...document.querySelectorAll('${row}')]`;
  const feedback = "document.querySelector('#browser-sessions-feedback').textContent";
  const loaded = count => check(`${dialog}.open && ${rows}.length === ${count}
    && ${rows}[0]?.textContent.includes('This session') && !${rows}[0].querySelector('button')
    && ${rows}.slice(1).every(item => item.querySelector('button')?.textContent === 'Revoke')
    && !document.querySelector('#browser-sessions-refresh').disabled`);
  const open = async count => {
    await check(`${opener}?.checkVisibility()`);
    await evaluate(`${opener}.focus()`);
    await pressKey('\uE007');
    await loaded(count);
    await check(`${dialog}.contains(document.activeElement) && ${dialog}.textContent.includes('Sign out')`);
  };
  const closed = () => check(`!${dialog}.open && document.activeElement === ${opener}`);
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  for (const [path, identity] of [['/token-demo/','Account'], ['/audit-demo/','Pool auditor']]) {
    await navigate(path);
    await check(`document.querySelector('#workspace')?.checkVisibility()
      && document.querySelector('#identity').textContent.startsWith('${identity}')
      && ${opener}.hidden && !${dialog}.open`);
  }

  for (const [path, role, count] of [['/', 'customer', 3], ['/operator-demo/', 'admin', 2]]) {
    await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
    await navigate(path);
    await open(count);
    const current = await evaluate(`${rows}[0].dataset.sessionId`);
    const selected = await evaluate(`${rows}.at(-1).dataset.sessionId`);
    assert.notEqual(current, selected);
    await check(`!/(Invalid Date|1970)/.test(${dialog}.innerText)`);
    if (role === 'customer') await check(`${rows}.at(-1).textContent.includes('Issue time unknown')`);
    await shot(`browser-sessions-${role}`);
    await pressKey('\uE00C');
    await closed();
    await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
    await open(count);
    await check(`document.documentElement.scrollWidth <= innerWidth && ${dialog}.scrollWidth <= ${dialog}.clientWidth
      && ${dialog}.getBoundingClientRect().right <= innerWidth && ${dialog}.getBoundingClientRect().left >= 0`);
    await check(`${rows}.at(-1).querySelector('button').getBoundingClientRect().bottom <= ${dialog}.getBoundingClientRect().bottom`);
    await shot(`browser-sessions-${role}-mobile`);
    const action = `${row}[data-session-id="${selected}"] button`;
    await evaluate("window.confirm=message=>{window.revokePrompt=message;return false;}");
    await click(action);
    await check(`window.revokePrompt?.includes('${selected}')`);
    await click('#browser-sessions-refresh');
    await loaded(count);
    await evaluate(`{
      window.confirm=()=>true;
      const live = window.fetch;
      window.fetch = (path, ...args) => {
        if (String(path) !== '/console/browser-sessions/${selected}/revoke') return live(path, ...args);
        window.fetch = live;
        return Promise.resolve(new Response(null,{status:503}));
      };
    }`);
    await click(action);
    await check(`${feedback}.includes('Revocation unconfirmed.') && document.activeElement.id === 'browser-sessions-feedback'`);
    await loaded(count);
    await evaluate(`document.querySelector('${action}').focus()`);
    await pressKey('\uE007');
    await check(`${feedback}.includes('Session revoked.') && document.activeElement.id === 'browser-sessions-feedback'`);
    await loaded(count - 1);
    await check(`${rows}[0].dataset.sessionId === '${current}' && !document.querySelector('${action}')`);
    await click('#browser-sessions-close');
    await closed();
    await navigate(path);
    await open(count - 1);
    await check(`${rows}[0].dataset.sessionId === '${current}' && !document.querySelector('${action}')`);
    await pressKey('\uE00C');
    await closed();
  }
  console.log('Firefox verified synthetic customer and administrator browser sessions, restricted roles, keyboard focus, mobile layout, cancellation and selective revocation after reload.');
}

async function checkContainment() {
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await navigate('/operator-demo/');
  await check("document.querySelector('#records').textContent.includes('Workshop')");
  await clickText('North Lab','#records');
  await check("document.querySelector('#customer-access-panel summary')?.textContent.includes('Access')");
  await click('#customer-access-panel summary');
  await evaluate("document.querySelector('#contain-customer').scrollIntoView({block:'center'})");
  await shot('admin-containment');
  await evaluate("window.realConfirm=window.confirm;window.confirm=message=>{window.promptText=message;return false;}");
  await click('#contain-customer');
  await check("window.promptText.includes('North Lab') && window.promptText.includes('1 customer API token') && document.querySelector('#records tbody tr').textContent.includes('Suspend')");
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await evaluate("window.confirm=()=>true; document.querySelector('#contain-customer').scrollIntoView({block:'center'})");
  await check("document.documentElement.scrollWidth<=innerWidth && document.querySelector('#contain-customer').getBoundingClientRect().right<=innerWidth");
  await click('#contain-customer');
  await check("document.querySelector('#customer-access-panel > [role=status]')?.textContent.includes('North Lab suspended') && document.activeElement.matches('#customer-access-panel > [role=status]')");
  await check("document.querySelector('#records tbody tr').textContent.includes('Restore access') && document.querySelector('#customer-access-panel details').open && document.querySelector('#customer-access-panel').textContent.includes('0 unexpired browser sessions')");
  await evaluate("window.confirm=window.realConfirm; document.activeElement.scrollIntoView({block:'center'})");
  await shot('admin-containment-mobile');
  console.log('Firefox verified account containment, confirmation, cancellation, directory and session refresh.');
}

async function checkDatabase() {
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await navigate('/operator-demo/');
  await check("document.querySelector('#admin-database-login')?.checkVisibility() && document.querySelector('#database-nav').hidden");
  await navigate('/admin#database');
  await check("document.querySelector('#password-login')?.checkVisibility() && !document.querySelector('#use-signup')?.checkVisibility()");
  await shot("database-login");
  await evaluate("document.querySelector('#username').value='demo-operator';document.querySelector('#password').value='synthetic-long-password';document.querySelector('#password').focus()");
  await pressKey("\uE007");
  await check("!document.querySelector('#workspace-tour').hidden && document.querySelector('#database-add')?.checkVisibility()");
  await clickText('Skip tour','#workspace-tour');
  await evaluate("{const t=document.querySelector('#database-table');t.value='console_passwords';t.dispatchEvent(new Event('change',{bubbles:true}));}");
  await check("document.querySelector('#database-rows')?.innerText.includes('consumer') && !document.querySelector('#database-add') && document.querySelector('.db-access').textContent.includes('Read only')");
  await evaluate("{const t=document.querySelector('#database-table');t.value='pool_members';t.dispatchEvent(new Event('change',{bubbles:true}));}");
  await check("document.querySelector('#database-rows')?.innerText.includes('research')");
  await click('#database-add');
  await check("document.querySelector('#database-editor')?.open");
  await evaluate(`{
    const field=name=>document.querySelector('#database-editor [name='+name+']');
    field('account').value='991b790f-6ca9-46dc-aed6-7d45bd874ffe';
    field('pool').value='night-shift';
    field('reason').value='Approve night pool access';
    field('reason').form.requestSubmit();
  }`);
  await check("document.querySelector('#database-rows')?.textContent.includes('night-shift') && document.querySelector('#database-status').textContent.includes('Row added')");
  await shot("database-members");
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await evaluate("document.querySelector('#database-rows tr:last-child [data-db-delete]').scrollIntoView({block:'center'})");
  await click('#database-rows tr:last-child [data-db-delete]');
  await check("document.querySelector('#database-editor')?.open && document.documentElement.scrollWidth <= 390 && document.querySelector('#database-editor [type=submit]').getBoundingClientRect().right <= 390");
  await shot('database-delete-mobile');
  await pressKey("\uE00C");
  await check("!document.querySelector('#database-editor') && document.querySelector('#database-rows').textContent.includes('night-shift')");
  await click('#database-rows tr:last-child [data-db-delete]');
  await check("document.querySelector('#database-editor')?.open");
  await evaluate("document.querySelector('#database-editor textarea').value='Withdraw night pool access';document.querySelector('#database-editor form').requestSubmit()");
  await check("document.querySelector('#database-status')?.textContent.includes('Row deleted') && document.querySelectorAll('#database-rows tbody tr').length === 1");
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  for (const [name,title] of [["console_sessions","Revoke browser session"],["tokens","Revoke client token"]]) {
    await evaluate(`{const t=document.querySelector('#database-table');t.value='${name}';t.dispatchEvent(new Event('change',{bubbles:true}))}`);
    await check("document.querySelectorAll('#database-rows tbody tr').length===2 && document.querySelectorAll('[data-db-revoke]').length===1 && !document.querySelector('#database-add')");
    await click('[data-db-revoke]');
    await check(`document.querySelector('#database-editor')?.open && document.querySelector('#database-editor-title')?.textContent==='${title}'`);
    if (name==="tokens") await shot("database-revoke");
    await evaluate("{const reason=document.querySelector('#database-editor [name=reason]'); reason.value='Retire temporary customer access';reason.form.requestSubmit()}");
    await check("document.querySelector('#database-status')?.textContent.includes('Access revoked') && document.querySelectorAll('#database-rows tbody tr').length===1 && !document.querySelector('[data-db-revoke]')");
  }
  await evaluate("{const t=document.querySelector('#database-table');t.value='pool_members';t.dispatchEvent(new Event('change',{bubbles:true}))}");
  await check("document.querySelector('#database-rows')?.innerText.includes('research')");
  await click('#database-history');
  await check("document.querySelector('#records')?.textContent.includes('Withdraw night pool access') && document.querySelector('#record-context-label').textContent.includes('pool_members')");
  await evaluate("document.querySelector('#page-title').scrollIntoView({block:'start'})");
  await check("document.querySelector('#records').scrollWidth <= document.querySelector('#records').clientWidth");
  await check("document.querySelector('#records').textContent.includes('CLI · demo-operator') && document.querySelector('#records').textContent.includes('Granted pool access')");
  await shot("database-history");
  await click('#records tbody .text-button');
  await check("document.querySelector('#record-detail-data').textContent.includes('console.database_row_deleted') && document.querySelector('#record-detail-data').textContent.includes('night-shift')");
  console.log('Firefox verified dedicated sign-in, protected table, add, cancel, delete, session and token revocation, and history.');
}

async function checkAutomation() {
  await click('[data-view=automation-workspace]');
  await check("document.activeElement.id === 'automation-title'");
  await check("document.querySelector('#automation-install')?.checkVisibility() && document.querySelector('.token-command').textContent.includes('python3')");
  await click('#automation-workspace summary');
  await check("[...document.querySelectorAll('#automation-workspace details code')].some(code=>code.textContent==='pool_read_output_chunk' && code.checkVisibility())");
  await shot('client-automation');
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  assert.equal(await evaluate("document.documentElement.scrollWidth <= 390"),true);
  await shot('client-automation-mobile');
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await click('[data-copy-mcp=inspect]');
  await check("document.querySelector('#automation-config')?.value.startsWith('[mcp_servers.compute-pool-monitor]') && document.querySelector('#automation-config').value.includes('desktop-mcp.py') && !document.querySelector('#automation-config').value.includes('--jobs')");
  await evaluate("const format=document.querySelector('#automation-format'); format.value='json'; format.dispatchEvent(new Event('change',{bubbles:true})); true");
  await check("!document.querySelector('#automation-config')");
  await click('[data-copy-mcp=jobs]');
  await check("document.querySelector('#automation-config') && JSON.parse(document.querySelector('#automation-config').value).mcpServers['compute-pool-jobs'].args.at(-1) === '--jobs'");
  await shot('client-automation-config');
  const replaceToken = () => evaluate("document.querySelector('#automation-token').value='replace'; document.querySelector('#automation-token').dispatchEvent(new Event('change',{bubbles:true})); true");
  await replaceToken();
  await check("[...document.querySelectorAll('.token-command')].every(code=>code.textContent.includes('python3 ./desktop-mcp.py --replace-token')) && document.querySelector('#automation-workspace [role=status]').textContent.includes('Reconnect MCP')");
  await evaluate("const field=document.querySelector('#automation-install'); field.value='windows'; field.dispatchEvent(new Event('change',{bubbles:true})); true");
  await check("!document.querySelector('#automation-config') && document.querySelector('.token-command').textContent.includes('py -3') && document.querySelector('.token-command').textContent.includes('--save-token') && document.querySelectorAll('.token-command')[1].textContent.includes('jobs.token')");
  await click('[data-copy-mcp=jobs]');
  await check(`(() => {
    const config = document.querySelector('#automation-config');
    if (!config) return false;
    const entry = JSON.parse(config.value).mcpServers['compute-pool-jobs'];
    return entry.command === 'py' && entry.args[0] === '-3' && entry.args.at(-1) === '--jobs'
      && entry.env.POOL_TOKEN_FILE === 'C:/Users/you/jobs.token';
  })()`);
  await evaluate("document.querySelector('#automation-title').scrollIntoView({block:'start'})");
  await shot('client-automation-windows');
  await replaceToken();
  await check("document.querySelector('.token-command').textContent.includes('--replace-token') && document.querySelectorAll('.token-command')[1].textContent.includes('jobs.token') && !document.querySelector('#automation-config').value.includes('--replace-token')");
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await check("document.documentElement.scrollWidth <= 390");
  await shot('client-automation-windows-mobile');
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await evaluate("const install=document.querySelector('.automation-settings select'); install.value='native'; install.dispatchEvent(new Event('change',{bubbles:true})); true");
  await click('[data-copy-mcp=inspect]');
  await check("document.querySelector('#automation-config') && JSON.parse(document.querySelector('#automation-config').value).mcpServers['compute-pool-monitor'].args.includes('--read-only')");
  await check("!document.querySelector('.token-command, #automation-token')");
  console.log('Firefox verified MCP setup, platform changes and scope-specific configuration templates.');
}

async function runSmoke() {
  await send('session.subscribe',{events:['log.entryAdded']});
if (process.argv.includes("--automation")) {
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await navigate('/client/');
  await check("document.querySelector('#client-home').checkVisibility()");
  return checkAutomation();
}
if (process.argv.includes("--database")) return checkDatabase();
if (process.argv.includes("--containment")) return checkContainment();
if (process.argv.includes("--client-tokens")) return checkClientTokens();
if (process.argv.includes("--browser-sessions")) return checkBrowserSessions();
if (process.argv.includes("--server-tour")) return checkSignInTour();

// A changed cookie cannot make a stale tab sign out the replacement account.
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await navigate('/client/unlock-demo/');
  await check("document.querySelector('#client-unlock-code') === document.activeElement && !document.querySelector('main').checkVisibility()");
  await evaluate("document.querySelector('#client-unlock-code').value = 'b'.repeat(64)");
  await click('#client-unlock-form button');
  await check("document.querySelector('#client-unlock-status').textContent.includes('Check the code') && !document.querySelector('#client-unlock-code').value && document.querySelector('#client-unlock-code') === document.activeElement");
  await shot('client-react-unlock-mobile');
  await evaluate("document.querySelector('#client-unlock-code').value = 'c'.repeat(64)");
  await click('#client-unlock-form button');
  await check("document.querySelector('main').checkVisibility() && !document.querySelector('#client-unlock').checkVisibility()");
await check("document.querySelector('#workspace-guide .tour-step')?.checkVisibility() && document.documentElement.scrollWidth <= 390");
await shot("client-unlock-tour-mobile");
await clickText("Skip tour","#workspace-guide");
await check("document.activeElement.textContent === 'Workspace tour' && document.querySelector('#client-todos').hidden");
await click('#workspace-guide button[aria-controls=client-todos]');
await check("document.querySelector('#client-todos')?.checkVisibility() && document.querySelector('#client-todos').textContent.includes('Submit a job') && document.querySelector('#client-todos').textContent.includes('Collect a verified result')");
await shot("client-checklist-mobile");
await clickText("Workspace tour","#workspace-guide");
await clickText("Next","#workspace-guide");
await check("document.querySelector('#workspace-guide .guide-kicker')?.textContent.includes('2 of')");
await pressKey("\uE00C");
await check("document.activeElement.textContent === 'Workspace tour'");
await navigate('/client/?tour=workspace');
await check("document.querySelector('#workspace-guide .tour-step')?.checkVisibility() && !location.search");
await navigate('/client/');
await check("document.querySelector('#workspace-guide aside') && !document.querySelector('#workspace-guide .tour-step')");
await navigate('/machine');
await check("document.querySelector('#machine-guide summary')?.checkVisibility()");
await click('#machine-guide summary');
await shot("machine-tour-mobile");
await click('#machine-guide [data-guide=resources]');
await check("document.querySelector('#machine-title').textContent === 'Resources'");
console.log('Firefox verified desktop tours, checklist, keyboard dismissal and local machine tour navigation.');
  console.log('Firefox verified React client unlock, error feedback, focus and secret clearing.');
await navigate('/client/setup/');
await check("document.querySelector('#step-unlock').getAttribute('aria-current') === 'step' && !document.querySelector('#setup').checkVisibility()");
await shot('client-pairing-unlock-mobile');
await evaluate("document.querySelector('#code').value = 'b'.repeat(64)");
await click('#unlock-submit');
await check("document.querySelector('#message').textContent.includes('Unlock failed') && !document.querySelector('#code').value");
await evaluate("document.querySelector('#code').value = 'a'.repeat(64)");
await click('#unlock-submit');
await check("document.querySelector('#step-details').getAttribute('aria-current') === 'step' && document.activeElement.id === 'url'");
const fillPairing = ca => evaluate(`(() => {
  document.querySelector('#url').value = 'https://pool.example.test:9443';
  document.querySelector('#token').value = 'c'.repeat(64);
  const files = new DataTransfer();
  files.items.add(new File([${JSON.stringify(ca)}], 'pool-ca.pem', {type:'application/x-pem-file'}));
  document.querySelector('#ca').files = files.files;
})()`);
await fillPairing('invalid synthetic CA');
await click('#connect');
await check("document.querySelector('#ca').getAttribute('aria-invalid') === 'true' && document.activeElement.id === 'ca' && document.querySelector('#url').value.includes('pool.example.test') && !document.querySelector('#token').value");
await shot('client-pairing-certificate-rejected');
await fillPairing('synthetic public CA');
await click('#connect');
await check("document.querySelector('#step-peer').getAttribute('aria-current') === 'step' && document.querySelector('#message').textContent.includes('Your account is verified')");
await shot('client-pairing-registering-mobile');
await navigate('/client/setup/');
await check("document.querySelector('#step-peer').getAttribute('aria-current') === 'step' && !document.querySelector('#setup').checkVisibility()");
assert.equal(await evaluate("fetch('/demo/pair-retry',{method:'POST'}).then(r=>r.status)"),204);
await check("document.querySelector('#connection-title').textContent === 'Try connecting again' && document.activeElement.id === 'url' && !document.querySelector('#token').value && document.documentElement.scrollWidth <= 390");
await shot('client-pairing-retry-mobile');
await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
await shot('client-pairing-retry-desktop');
console.log('Firefox verified setup field errors, secret clearing, and registration recovery after page reload.');

await checkSignInTour();
if (process.argv.includes("--tours")) return;
await navigate('/session-demo/?view=new');
await send('storage.deleteCookies',{filter:{name:'pool_fixture_session'},partition:{type:'context',context}});
await navigate('/session-demo/?view=new');
await check("document.querySelector('#identity').textContent.includes('First demo account') && !!document.querySelector('#web-job-name')");
await evaluate("document.querySelector('#web-job-name').value = 'First account private draft'; document.querySelector('#web-job-name').dispatchEvent(new Event('input',{bubbles:true})); document.cookie='pool_fixture_session=second; Path=/'");
await click('#logout');
await check("document.querySelector('#open-current-session')?.checkVisibility() && document.querySelector('#workspace').hidden && !document.querySelector('#web-job-name')");
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await check("document.documentElement.scrollWidth <= 390 && document.activeElement.id === 'session-handoff-message'");
await shot('web-account-session-changed-mobile');
await click('#open-current-session');
await check("document.querySelector('#identity').textContent.includes('Second demo account') && !new URL(location.href).searchParams.has('view')");
await evaluate("document.cookie='pool_fixture_session=; Path=/; Max-Age=0'");

// Signing in through a separate tab invalidates the old view on return.
await navigate('/session-demo/?view=new');
await check("document.querySelector('#identity').textContent.includes('First demo account') && !!document.querySelector('#web-job-name')");
const {context:otherSessionTab}=await send('browsingContext.create',{type:'tab'});
try {
  await send('browsingContext.navigate',{context:otherSessionTab,url:new URL('/session-demo/sign-in/',endpoint).href,wait:'complete'});
  await send('script.evaluate',{expression:"new Promise(resolve => { const deadline = Date.now() + 5000; const timer = setInterval(() => { if (document.querySelector('#password-login') || Date.now() >= deadline) { clearInterval(timer); resolve(); } },25); })",
    target:{context:otherSessionTab},awaitPromise:true});
  const login = await send('script.evaluate',{expression:
    "document.querySelector('#username').value='second-fixture'; document.querySelector('#password').value='synthetic-password'; document.querySelector('#password-login').requestSubmit();",
    target:{context:otherSessionTab},awaitPromise:true});
  assert.equal(login.type,'success');
  let signedIn=false;
  for (let i=0;i<30 && !signedIn;i++) {
    const result=await send('script.evaluate',{expression:"document.querySelector('#identity').textContent.includes('Second demo account')",target:{context:otherSessionTab},awaitPromise:true});
    signedIn=result.result.value;
    if (!signedIn) await sleep(100);
  }
  assert.equal(signedIn,true);
  await send('browsingContext.activate',{context});
  await check("document.querySelector('#open-current-session')?.checkVisibility() && !document.querySelector('#web-job-name')");
} finally {
  await send('browsingContext.close',{context:otherSessionTab});
}

// Account-wide history exercises an item beyond the default 100-row first page.
await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
await navigate('/job-history-demo/?view=overview');
await check("document.querySelector('.overview-metric a[href*=attention]')?.closest('.overview-metric').querySelector('dd').textContent === '1' && document.querySelector('.work-list').textContent.includes('Older stalled CPU job')");
await shot('web-account-queue-overview');
await click('[data-page=compute]');
await check("document.querySelector('.compute-readiness h3')?.textContent === 'GPU dispatch unavailable' && document.querySelector('.compute-metrics').textContent.includes('CPU cores reported') && document.querySelector('.compute-readiness').textContent.includes('usage meter')");
await shot('web-compute-readiness');
await click('[data-page=catalog]');
await check("Array.from(document.querySelectorAll('.catalog-grid article')).some(card=>card.textContent.includes('GPU vector addition') && card.textContent.includes('GPU dispatch unavailable') && !card.querySelector('button'))");
await click('[data-page=overview]');
await check("document.querySelector('.overview-metric a[href*=attention]')?.checkVisibility()");
await click('.overview-metric a[href*=attention]');
await check("new URL(location.href).searchParams.get('status') === 'attention' && document.querySelectorAll('#member-data tbody tr').length === 1 && document.querySelector('#member-data tbody').textContent.includes('Older stalled CPU job')");
await evaluate("history.back()");
await check("document.querySelector('.overview-metrics')?.checkVisibility()");
await navigate('/job-history-demo/?view=jobs');
await check("document.querySelectorAll('#member-data tbody tr').length === 100 && !document.querySelector('#member-data tbody').textContent.includes('Archive embedding review')");
await shot('web-account-job-history-desktop');
await evaluate("document.querySelector('[aria-label=\"Job history pages\"] button').focus()");
await pressKey("\uE007");
await check("document.querySelectorAll('#member-data tbody tr').length === 5 && document.querySelector('#member-data tbody').textContent.includes('Archive embedding review') && new URL(location.href).searchParams.has('after')");
await check("document.activeElement === document.querySelector('.job-history-table').parentElement");
await send('browsingContext.reload',{context,wait:'complete'});
await check("document.querySelectorAll('#member-data tbody tr').length === 5 && [...document.querySelectorAll('#member-data nav button')].some(button=>button.textContent==='First page')");
await clickText('First page');
await check("document.querySelectorAll('#member-data tbody tr').length === 100");
await evaluate("{const input=document.querySelector('.job-history-controls input'); input.value='archive embedding'; input.focus();}");
await send('input.performActions',{context,actions:[{type:'key',id:'account-search-enter',actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
await check("document.querySelectorAll('#member-data tbody tr').length === 1 && document.querySelector('#member-data tbody').textContent.includes('Archive embedding review') && document.activeElement === document.querySelector('.job-history-controls input')");
await send('browsingContext.reload',{context,wait:'complete'});
await check("document.querySelector('.job-history-controls input')?.value === 'archive embedding' && document.querySelectorAll('#member-data tbody tr').length === 1");
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await check(`[...document.querySelectorAll('.job-history-table tbody button')].some(button => {
  const rect = button.getBoundingClientRect();
  return button.textContent === 'View job' && rect.width > 0 && rect.left >= 0 && rect.right <= 390;
}) && document.documentElement.scrollWidth <= 390`);
await shot('web-account-job-search-mobile');
await clickText('View job');
await check("document.querySelector('#member-title').textContent === 'Job details' && document.querySelector('#member-data').textContent.includes('Archive embedding review')");
await evaluate("history.back()");
await check("document.querySelector('.job-history-controls input')?.value === 'archive embedding' && document.querySelector('#member-data tbody')?.textContent.includes('Archive embedding review')");
await evaluate(`{
  const original = window.fetch;
  window.fetch = (path,...args) => String(path).startsWith('/v1/jobs/history?')
    ? Promise.resolve(Response.json({error:'Search temporarily unavailable'},{status:503})) : original(path,...args);
  window.restoreJobHistoryFetch = () => { window.fetch = original; };
  const field = document.querySelector('.job-history-controls input');
  field.value = 'try this later';
  field.form.requestSubmit();
}`);
await check("document.querySelector('.job-history-feedback').textContent.includes('Showing the last loaded jobs') && document.querySelector('#member-data tbody').textContent.includes('Archive embedding review') && document.querySelector('.job-history-controls input').value === 'try this later'");
await evaluate("window.restoreJobHistoryFetch()");

await clickText('Clear filters');
await check("document.querySelectorAll('#member-data tbody tr').length === 100 && !new URL(location.href).searchParams.has('q')");
await evaluate("{const select=document.querySelector('[aria-label=\"Sort account jobs\"]'); select.value='asc'; select.dispatchEvent(new Event('change',{bubbles:true}));}");
await check("document.querySelector('#member-data tbody tr')?.textContent.includes('Archive embedding review')");
// A scoped-access denial clears cached rows. A later response must not replace a newer search.
await evaluate(`{
 const original = window.fetch;
 window.restoreJobHistoryFetch = () => { window.fetch = original; };
 window.fetch = (path,...args) => String(path).startsWith('/v1/jobs/history?') ?
   Promise.resolve(Response.json({error:'Access denied'},{status:403})) : original(path,...args);
 document.querySelector('.job-history-controls').requestSubmit();
}`);
await check("document.querySelector('.job-history-feedback').textContent.includes('Access denied') && !document.querySelector('.job-history-table') && document.querySelector('.pages button')?.textContent === 'Retry search'");
await evaluate("window.restoreJobHistoryFetch()");
await clickText("Retry search");
await check("document.querySelectorAll('.job-history-table tbody tr').length === 100");
await evaluate(`{
 const original = window.fetch;
 const form = document.querySelector('.job-history-controls');
 window.fetch = (path,...args) => String(path).includes('q=delay-first') ?
   new Promise(resolve => { window.releaseJobHistory = () => resolve(Response.json({jobs:[],next_after:null})); }) : original(path,...args);
 window.restoreJobHistoryFetch = () => { window.fetch = original; };
 form.querySelector('input').value = 'delay-first'; form.requestSubmit();
}`);
await check("typeof window.releaseJobHistory === 'function'");
await evaluate("document.querySelector('.job-history-controls input').value='archive embedding'; document.querySelector('.job-history-controls').requestSubmit()");
await check("document.querySelector('.job-history-table tbody')?.textContent.includes('Archive embedding review')");
await evaluate("window.releaseJobHistory(); window.restoreJobHistoryFetch()");
await check("new URL(location.href).searchParams.get('q') === 'archive embedding' && document.querySelectorAll('.job-history-table tbody tr').length === 1");
await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
await navigate('/client/job-history-demo/');
await check("document.querySelector('#home-attention-count')?.textContent === '1' && document.querySelector('#home-attention-jobs').textContent.includes('Older stalled CPU job') && document.querySelector('#home-active').textContent === '103'");
await check("document.querySelector('#home-attention-jobs progress')?.getAttribute('aria-label') === '1 of 1 closed' && document.querySelector('#home-attention-jobs').textContent.includes('1 failed')");
await evaluate(`window.summaryFetch=window.fetch;
  window.fetch=(path,...args)=>path === '/jobs/overview'
    ? Promise.reject(new TypeError("Synthetic connection loss")) : window.summaryFetch(path,...args);`);
await click('#home-summary-refresh');
await check("document.querySelector('#home-summary-status').textContent.includes('Update failed. Account jobs checked') && document.querySelector('#home-attention-count').textContent === '1'");
await evaluate("window.fetch=window.summaryFetch");
await click('#home-summary-refresh');
await check("document.querySelector('#home-summary-status').textContent.startsWith('Account jobs checked ')");
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await check("document.documentElement.scrollWidth <= 390 && document.querySelector('#home-attention').checkVisibility()");
await evaluate("document.querySelector('.home-metrics').scrollIntoView({block:'center'})");
await shot('client-account-queue-overview-mobile');
await click('[data-job-filter=attention]');
await check("document.querySelector('#jobs-kind').value === 'attention' && document.querySelectorAll('#jobs tbody tr').length === 1 && document.querySelector('#jobs tbody').textContent.includes('Older stalled CPU job')");
await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
await click('[data-view=client-home]');
await click('[data-job-filter=""]');
await check("document.querySelectorAll('#jobs tbody tr').length === 100 && document.querySelector('#jobs tbody tr').textContent.includes('Immediate')");
await evaluate("{const search=document.querySelector('#jobs-filter'); search.value='GPU text embeddings'; search.form.requestSubmit();}");
await check("document.querySelectorAll('#jobs tbody tr').length === 1 && document.querySelector('#jobs tbody').textContent.includes('Archive embedding review') && document.querySelector('#jobs tbody').textContent.includes('Scheduled')");
await shot('client-account-job-search');
await click('#jobs tbody button');
await check("document.querySelector('#detail h2')?.textContent === 'Archive embedding review'");
await evaluate(`{
  const original = window.fetch;
  window.fetch = (path,...args) => String(path).startsWith('/jobs/history?')
    ? Promise.resolve(Response.json({error:'Access to jobs expired'},{status:403})) : original(path,...args);
  window.restoreJobHistoryFetch = () => { window.fetch = original; };
  document.querySelector('#jobs-form').requestSubmit();
}`);
await check("document.querySelector('#jobs-search-status').textContent.includes('Access to jobs expired') && !document.querySelector('#jobs tbody')");
await evaluate("window.restoreJobHistoryFetch()");

await evaluate("{const select=document.querySelector('#jobs-kind'); select.value='immediate'; select.dispatchEvent(new Event('change'));}");
await check("document.querySelector('#jobs').textContent.includes('No jobs match')");
await click('#jobs-clear');
await check("document.querySelectorAll('#jobs tbody tr').length === 100 && document.activeElement.id === 'jobs-filter'");
await clickText('Next jobs','#jobs-pages');
await check("document.querySelectorAll('#jobs tbody tr').length === 5 && document.querySelector('#jobs tbody').textContent.includes('Archive embedding review')");
await navigate('/empty/');

  await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
  await navigate('/empty/');
  await check("document.querySelector('.entry-first')?.textContent.includes('Run your first job')");
  await shot('server-first-job-overview');
  await clickText('Prepare a job');
  await check("document.querySelector('.input-handoff')?.open && document.querySelector('.registered-input-tools').textContent.includes('No inputs are registered')");
  await shot('server-first-job-missing-input');
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await check("document.documentElement.scrollWidth <= 390 && document.querySelector('.input-handoff').checkVisibility()");
  await shot('server-first-job-mobile');
  await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
  await clickText('Review submission');
  await check("document.querySelector('#member-feedback').textContent.includes('for task 1') && document.activeElement === document.querySelector('.builder-fingerprint input')");
  await evaluate("{const cpu=document.querySelector('.member-fields input[type=number]'); cpu.value=900; cpu.dispatchEvent(new Event('input'));}");
  const webContext = context;
  const {context:localContext} = await send('browsingContext.create',{type:'tab'});
  context = target.context = localContext;
  try {
    await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
    await navigate('/client/empty/');
    await check("document.querySelector('#home-create-job').textContent === 'Open text sample' && document.documentElement.scrollWidth <= 390");
    await shot('client-first-job-mobile');
    await evaluate("document.querySelector('#home-create-job').focus()");
    await send('input.performActions',{context,actions:[{type:'key',id:'first-job-keyboard',actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
    await check("document.querySelector('#input-summary').textContent.includes('sample.txt') && document.activeElement.id === 'run-title'");
    await check("document.querySelector('#estimate-result').hidden");
    await click('#estimate');
    await check("!document.querySelector('#estimate-result').hidden && document.querySelector('#estimate-result').textContent.includes('Maximum per attempt')");
    await check("[...document.querySelector('#job-pool').options].map(option=>option.value).join(',') === ',demo' && document.querySelector('#job-pool').value === 'demo'");
    await evaluate(`{ const live=window.fetch; window.fetch=async (...args)=>{
      const response=await live(...args);
      if (!response.ok || String(args[0]) !== '/quote') return response;
      window.fetch=live;
      const quote=await response.json();
      quote.pool_fit={status:'owned_runtime_unavailable',sampled_at:new Date().toISOString()};
      return Response.json(quote);
    }; }`);
    await click('#estimate');
    await check("document.querySelector('.quote-pool-fit')?.textContent.includes('Open Diagnostics in Machine Console')");
    await evaluate("document.querySelector('.quote-pool-fit').scrollIntoView({block:'center'})");
    await shot('client-runtime-unavailable-quote-mobile');
    await changeControl('job-asset','contribution');
    await check("[...document.querySelector('#job-pool').options].map(option=>option.value).join(',') === ',demo,quiet-cpu,studio-cpu'");
    await changeControl('job-rate','0.00001');
    await changeControl('job-budget','0.002');
    await changeControl('job-asset','purchased-usd');
    await check("document.querySelector('#job-rate').value === '' && document.querySelector('#job-budget').value === '' && document.querySelector('#job-budget-label').textContent === 'Spending cap (USD)'");
    await changeControl('job-rate','0.0025');
    await changeControl('job-budget','2.50');
    await evaluate("document.querySelector('#job-pricing').scrollIntoView({block:'center'})");
    await shot('client-decimal-price-controls-mobile');
    await changeControl('job-asset','contribution');
    await changeControl('job-rate','0.00001');
    await changeControl('job-budget','1');
    await changeControl('job-pool','quiet-cpu');
    await click('#estimate');
    await check("document.querySelector('.quote-pool-fit')?.textContent.includes('No recent provider report')");
    await changeControl('job-pool','studio-cpu');
    await click('#estimate');
    await check("document.querySelector('.quote-pool-fit')?.textContent.includes('A recent provider report matches') && document.documentElement.scrollWidth <= 390");
    await evaluate("document.querySelector('.quote-pool-fit').scrollIntoView({block:'center'})");
    await shot('client-pool-check-mobile');
    await evaluate("{const fetchLive=window.fetch; window.fetch=(...args)=>{if (String(args[0]) !== '/pools') return fetchLive(...args); window.fetch=fetchLive; return Promise.resolve(new Response('{\"error\":\"Demo retry\"}',{status:503}));};}");
    await click('#job-pool-refresh');
    await check("document.querySelector('#job-pool-help').textContent.includes('Could not confirm') && document.querySelector('#job-pool').value === 'studio-cpu'");
    await click('#job-pool-refresh');
    await check("document.querySelector('#job-pool-help').textContent.includes('recent provider report') && document.querySelector('#job-pool').value === 'studio-cpu'");
    await changeControl('job-asset','owner');
    await check("document.querySelector('#job-pool').value === 'demo' && document.querySelector('#estimate-result').hidden");
    await click('#clear-input');
    await evaluate("{const cpu=document.querySelector('#job-cpu'); cpu.value=750; cpu.dispatchEvent(new Event('change'));}");
    await click('[data-view=client-home]');
    await click('#home-create-job');
    await check("document.querySelector('#job-cpu').value === '750' && !document.querySelector('#input-summary').textContent.includes('sample.txt') && document.querySelector('#message').textContent.includes('Your draft is open')");
  } finally {
    context = target.context = webContext;
    await send('browsingContext.close',{context:localContext});
  }
  await evaluate("{const fetchLive=window.fetch; window.fetch=(...args)=>{if (String(args[0]) !== '/console/workspace') return fetchLive(...args); window.fetch=fetchLive; return Promise.resolve(new Response('{\"error\":\"Demo retry\"}',{status:503}));};}");
  await clickText('Refresh inputs');
  await check("document.querySelector('.registered-input-tools [role=status]').textContent.includes('Could not refresh inputs')");
  await clickText('Refresh inputs');
  await check("document.querySelector('.registered-input-tools [role=status]').textContent.includes('1 registered input') && document.querySelector('.member-fields input[type=number]').value === '900'");
  await evaluate("{const picker=document.querySelector('.builder-task select'); picker.selectedIndex=1; picker.dispatchEvent(new Event('change',{bubbles:true}));}");
  await check("document.querySelector('.builder-summary').textContent.includes('1 of 1 selected')");
  await clickText('Review submission');
  await check("document.querySelector('.submission-review-card').textContent.includes('Maximum per attempt') && document.querySelector('.builder-pool-fit')?.textContent.includes('matches this workload')");
await evaluate(`{ const live=window.fetch; window.fetch=async (...args)=>{
  const response=await live(...args);
  if (!response.ok || String(args[0]) !== '/v1/quote') return response;
  window.fetch=live;
  const quote=await response.json();
  quote.pool_fit={status:'owned_runtime_unavailable',sampled_at:new Date().toISOString()};
  return Response.json(quote);
}; }`);
await clickText('Review submission');
await check("document.querySelector('.builder-pool-fit')?.textContent.includes('Open Diagnostics in Machine Console')");
  await evaluate(`{
    const name=document.querySelector('#web-job-name');
    name.value="x".repeat(65);
    name.dispatchEvent(new Event('input',{bubbles:true}));
  }`);
  await check("document.querySelector('#web-job-name').getAttribute('aria-invalid') === 'true' && document.querySelector('#web-job-name-error').textContent.includes('64 characters')");
  await evaluate(`{
    const name=document.querySelector('#web-job-name');
    name.value="  Morning <b>text</b> report  ";
    name.dispatchEvent(new Event('input',{bubbles:true}));
  }`);
  await clickText('Review submission');
  await check("document.querySelector('.builder-summary').textContent.includes('Morning <b>text</b> report') && document.querySelector('#web-job-name').validity.valid");
  await shot('server-first-job-review');
  await evaluate(`{
    const live = window.fetch;
    window.fetch = async (path,options) => {
      const response = await live(path,options);
      if (path === '/v1/jobs' && new Headers(options.headers).get('X-Pool-Submission-Recovery') === 'commit') throw Error('Connection lost after submit');
      return response;
    };
  }`);
  await clickText('Submit job');
  await check("document.querySelector('.submission-recovery [role=status]')?.textContent.includes('Connection lost') && document.querySelector('.builder-layout form').inert && document.querySelector('#member-create-job').textContent === 'Resolve submission'");
  await shot('web-submission-unconfirmed');
  const savedWebKey = await evaluate("document.querySelector('.submission-reference code').textContent");
  const closedTab = context;
  ({context} = await send('browsingContext.create',{type:'tab'}));
  target.context=context;
  await send('browsingContext.close',{context:closedTab});
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await navigate('/empty/?view=new');
  await check("document.querySelector('#member-title').textContent === 'Resolve submission' && document.querySelector('.builder-layout').hidden && document.querySelector('.submission-reference code').textContent === " + JSON.stringify(savedWebKey));
  await shot('web-saved-submission-fresh-tab-mobile');
  await check("document.querySelector('.submission-recovery')?.checkVisibility() && document.querySelector('.builder-layout form').inert");
  await check("[...document.querySelectorAll('.submission-recovery button')].find(x => x.textContent === 'Resend original request').hidden");
  await evaluate("[...document.querySelectorAll('.submission-recovery button')].find(x => x.textContent==='Check pool status').focus()");
  await send('input.performActions',{context,actions:[{type:'key',id:'web-recovery-keyboard',actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
  await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
  await check("document.querySelector('#member-title').textContent === 'Job details' && document.querySelector('#member-data .queue-finding')?.textContent.includes('Waiting for assignment')");
  await check("document.querySelector('#member-data h3').textContent === 'Morning <b>text</b> report' && !document.querySelector('#member-data h3 b')");
  await shot('web-named-job');

  await navigate('/empty/');
  await check("!document.querySelector('.entry-first') && document.querySelector('#member-data').textContent.includes('Queued jobs')");
  await navigate('/intro/');
  await check("document.querySelector('#signin').checkVisibility() && document.body.textContent.includes('Demo data')");
  await check("document.querySelector('#password-login')?.checkVisibility()");
  await shot('server-sign-in');
 await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
 await check("document.querySelector('#sign-in-form').getBoundingClientRect().top < document.querySelector('.entry-intro').getBoundingClientRect().top");
 await shot('server-sign-in-mobile');
await checkClientTokens();
 await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
  await navigate('/');
  await check("document.querySelector('#member-workspace').checkVisibility() && document.querySelector('#member-data').textContent.includes('Needs attention')");
  await check("document.querySelector('#member-data').textContent.includes('1 failed')");
  await shot('server-overview');
 await check("document.querySelector('.overview-metrics').textContent.includes('12 cores')");
  await click('[data-page=settings]');
  await check("document.querySelector('#client-token-access').checkVisibility() && document.querySelector('#client-token-access').value === 'read_only'");
  await check("!document.querySelector('#issue-client-token').disabled");
  await shot('server-automation-settings');
  await click('#issue-client-token');
  await check("document.querySelector('#client-token-expiry').textContent.includes('Read-only') && !document.querySelector('#issue-client-token').disabled");
  await evaluate(`(() => {
    const access = document.querySelector('#client-token-access');
    access.value = 'work';
    access.dispatchEvent(new Event('change'));
    const original = window.fetch;
    window.fetch = (...args) => {
      if (args[0] !== '/console/client-token?access=work') return original(...args);
      return new Promise(resolve => window.finishTokenRequest = () => {
        window.fetch = original;
        resolve(Response.json({scope:'consumer', token:'late-demo-token', expires:'2027-01-01T00:00:00Z'}));
      });
    };
  })()`);
  await check("document.querySelector('#client-credential').hidden && document.querySelector('#client-token').value === ''");
  await click('#issue-client-token');
  await check("typeof window.finishTokenRequest === 'function'");
  await click('#logout');
  await check("document.querySelector('#signin').checkVisibility()");
  await evaluate("window.finishTokenRequest()");
  await check("!document.querySelector('#issue-client-token').disabled && document.querySelector('#client-credential').hidden && document.querySelector('#client-token').value === ''");
  await navigate('/');
  await check("document.querySelector('#member-workspace').checkVisibility() && document.querySelector('#member-data').textContent.includes('Needs attention')");
  await evaluate("document.querySelector('.member-context button').focus()");
  await send('input.performActions',{context,actions:[{type:'key',id:'keyboard',actions:[
    {type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'},
  ]}]});
  await check("document.querySelector('#member-data').textContent.includes('Draft summary') && document.querySelector('.builder-task select')");
await check("document.querySelector('#member-create-job').hidden");
await evaluate(`window.useWorkload = kind => { const select=document.querySelector('.builder-step select');
  select.value=[...select.options].find(option=>option.value.startsWith(kind+'/')).value;
  select.dispatchEvent(new Event('change',{bubbles:true})); }; useWorkload('wav-flac');`);
await check("document.querySelector('.builder-task input[type=number]')?.value === '5'");
await clickText('Add task');
await check("document.activeElement === document.querySelector('.builder-task:last-child select')");
await evaluate("const level=document.querySelector('.builder-task:last-child input[type=number]'); level.value='8'; level.dispatchEvent(new Event('input',{bubbles:true}));");
await clickText('Remove task 1');
await check("document.querySelector('.builder-task input[type=number]').value === '8' && document.activeElement.textContent === 'Add task'");
await evaluate("useWorkload('line-stats')");
await check("!document.querySelector('.builder-task input[type=number]')");

  await evaluate("{ const picker=document.querySelector('.builder-task select'); picker.selectedIndex=1; picker.dispatchEvent(new Event('change',{bubbles:true})); }");
  await clickText('Add task');
  await evaluate("{ const task=document.querySelector('.builder-task:last-child'); task.querySelector('details').open=true; const input=task.querySelector('input'); input.value=task.querySelector('select option:nth-child(2)').value; input.dispatchEvent(new Event('input',{bubbles:true})); }");
  await evaluate(`window.webPriceRequests=[];
    const fetchPrices=window.fetch;
    window.fetch=(path,...args)=>{
      if (args[0]?.method==='POST' && ['/v1/quote','/v1/jobs'].includes(path)) window.webPriceRequests.push(args[0].body);
      return fetchPrices(path,...args);
    };
    window.setWebPrice=(id,value)=>{const input=document.getElementById('builder-'+id);input.value=value;input.dispatchEvent(new Event('input',{bubbles:true}));if (id==='asset') input.dispatchEvent(new Event('change',{bubbles:true}));};
    setWebPrice('asset','contribution');setWebPrice('rate','0.01');setWebPrice('budget','2.5');`);
  await check("document.querySelector('.builder-price-fields').textContent.includes('Spending cap (credits)')");
  await check("document.querySelector('#builder-rate').value === '0.01' && document.querySelector('#builder-budget').value === '2.5'");
  await evaluate("setWebPrice('asset','owner')");
  await check("document.querySelector('.builder-price-fields').hidden && document.querySelector('#builder-rate').disabled && document.querySelector('#builder-budget').disabled && document.querySelector('.builder-summary').textContent.includes('No charge')");

  await evaluate("setWebPrice('asset','purchased-usd')");
  await check("document.querySelector('#builder-rate').value === '' && document.querySelector('#builder-budget').value === '' && document.querySelector('.builder-price-fields').textContent.includes('Spending cap (USD)')");
  await evaluate("setWebPrice('rate','1.000001');setWebPrice('budget','9223372036854.775808')");
  await clickText('Review submission');
  await check("document.activeElement.id === 'builder-rate' && document.querySelector('#builder-price-rate-error').textContent.includes('six decimal places')");
  await evaluate("setWebPrice('rate','0.0025')");
  await clickText('Review submission');
  await check("document.activeElement.id === 'builder-budget' && document.querySelector('#builder-price-budget-error').textContent.includes('six decimal places') && window.webPriceRequests.length === 0");
  await evaluate("setWebPrice('budget','0.000001')");
  await clickText('Review submission');
  await check("document.querySelector('#builder-price-budget-error').textContent.includes('Raise the cap to at least 0.00018 USD') && document.querySelector('.submission-review-card').textContent.includes('Maximum per attempt')");
  await evaluate("setWebPrice('budget','2.50');document.querySelector('.builder-price-fields').scrollIntoView({block:'center'})");
  await check("!document.querySelector('.builder-price-fields [aria-invalid=true]') && !document.querySelector('#builder-price-budget-error').textContent");
  await shot('server-decimal-price-controls');
  await evaluate(`{
    const live = window.fetch;
    window.fetch = async (path, ...args) => {
      const response = await live(path, ...args);
      if (path !== "/v1/quote") return response;
      const quote = await response.json();
      quote.affordable_first_attempt = false;
      quote.funding_blockers = window.exerciseFundingGate
        ? ["dispatch_funding_unavailable"] : ["daily_spending_cap", "monthly_spending_cap"];
      quote.spending_allowances.daily.remaining_base_units = "100";
      quote.spending_allowances.monthly.remaining_base_units = "0";
      return Response.json(quote);
    };
    window.restoreWebQuote = () => { window.fetch = live; };
    window.changeWebTiming = value => {
      const timing = [...document.querySelectorAll("#member-data select")].find(
        select => [...select.options].some(option => option.value === "immediate"));
      timing.value = value;
      timing.dispatchEvent(new Event("input"));
      timing.dispatchEvent(new Event("change"));
    };
  }`);
  await clickText('Review submission');
  await check("document.querySelector('.quote-funding-review')?.textContent.includes('remaining daily allowance is below') && document.querySelector('.quote-funding-review').textContent.includes('remaining monthly allowance is below')");
  assert.equal(await evaluate("[...document.querySelectorAll('#member-data button')].some(button=>button.checkVisibility() && button.textContent==='Submit job')"),false);
  await evaluate("window.exerciseFundingGate=true");
  await clickText('Review submission');
  await check("document.querySelector('.quote-funding-review')?.textContent.includes('Choose an enabled payment method')");
  assert.equal(await evaluate("[...document.querySelectorAll('#member-data button')].some(button=>button.checkVisibility() && button.textContent==='Submit job')"),false);
  await evaluate("window.exerciseFundingGate=false");
  await evaluate(`{
    window.webSchedulePreviews = [];
    const sendPreview = window.fetch;
    window.fetch = (path, ...args) => {
      if (path === "/console/schedule-preview") window.webSchedulePreviews.push(args[0].body);
      return sendPreview(path, ...args);
    };
    window.setScheduleInput = (id, value) => {
      const input = document.getElementById(id);
      input.value = value;
      input.dispatchEvent(new Event("input", {bubbles:true}));
    };
    changeWebTiming("once");
  }`);
  await clickText('Review submission');
  await check("document.activeElement.id === 'builder-date' && window.webSchedulePreviews.length === 0");
  await evaluate(`setScheduleInput("builder-date","2030-01-10");
    setScheduleInput("builder-time","13:15"); setScheduleInput("builder-onceMode","calendar");
    setScheduleInput("builder-offset","-08:00");`);
  await clickText('Review submission');
  await check("document.querySelector('.submission-review-card')?.textContent.includes('2030-01-10 21:15:00 UTC')");
  assert.deepEqual(JSON.parse(await evaluate("window.webSchedulePreviews.at(-1)")), {kind:"once",at:"2030-01-10T13:15:00-08:00"});
  await check("document.querySelector('.submission-review-card details').textContent.includes('UTC−08:00')");
  await shot('web-one-time-offset-preview');
  await evaluate(`setScheduleInput("builder-onceMode","zone");
    setScheduleInput("builder-onceZone","America/Toronto");
    setScheduleInput("builder-date","2030-03-10");
    setScheduleInput("builder-time","02:30");`);
  await clickText('Review submission');
  await check("document.querySelector('#member-feedback').textContent.includes('time is skipped') && document.activeElement.id === 'builder-time'");
  await evaluate(`setScheduleInput("builder-date","2030-11-03"); setScheduleInput("builder-time","01:30");`);
  await clickText('Review submission');
  await check("document.activeElement.id === 'builder-fold' && document.querySelector('#builder-fold').options.length === 3");
  await shot('web-one-time-clock-overlap');
  await evaluate(`setScheduleInput("builder-fold","2030-11-03T01:30:00-05:00");`);
  await clickText('Review submission');
  await check("document.querySelector('.submission-review-card')?.textContent.includes('2030-11-03 06:30:00 UTC') && document.querySelector('.submission-review-card').textContent.includes('America/Toronto (UTC−05:00)')");
  assert.deepEqual(JSON.parse(await evaluate("window.webSchedulePreviews.at(-1)")), {kind:"once",at:"2030-11-03T01:30:00-05:00"});
  await evaluate(`changeWebTiming("cron"); setScheduleInput("builder-repeat","weekday");
    setScheduleInput("builder-clock","08:30"); setScheduleInput("builder-zone","America/Vancouver");`);
  await send('browsingContext.setViewport',{context,viewport:{width:320,height:800}});
  await evaluate("document.querySelector('#builder-repeat').scrollIntoView({block:'center'})");
  assert.equal(await evaluate("document.querySelector('#builder-cron').checkVisibility()"),false);
  assert.equal(await evaluate("document.documentElement.scrollWidth"),320);
  await shot('web-guided-recurrence-mobile');
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await clickText('Review submission');
  assert.deepEqual(JSON.parse(await evaluate("window.webSchedulePreviews.at(-1)")), {kind:"cron",expression:"30 8 * * MON-FRI",timezone:"America/Vancouver"});
  await check("document.querySelector('.submission-review-card details')?.textContent.includes('America/Vancouver')");
  await check("document.querySelector('.quote-funding-review')?.textContent.includes('0.0001 USD') && [...document.querySelectorAll('#member-data button')].some(button=>button.checkVisibility() && button.textContent==='Save schedule')");
  await shot('server-period-cap-review');
  await evaluate("restoreWebQuote();changeWebTiming('immediate')");
  await evaluate("window.webPriceRequests.length=0");
  await evaluate("setWebPrice('budget','9223372036854.775805')");
  await clickText('Review submission');
  await check("document.querySelector('.submission-review-card').textContent.includes('Maximum per attempt') && document.querySelector('.submission-review-card').textContent.includes('0.0025 USD per CPU-second')");
  const webWireQuote = "JSON.stringify(window.webPriceRequests.map(body=>JSON.parse(body,(key,value,context)=>key==='budget'?context.source:value).quote))";
  const exactWebQuote = JSON.parse(await evaluate(webWireQuote))[0];
  assert.equal(exactWebQuote.meter,"cpu-v2");
  assert.equal(exactWebQuote.cpu_rate,2500);
  assert.equal(exactWebQuote.budget,"9223372036854775805");
  await check("document.activeElement.id === 'web-submission-review-title'");
  const exactWebReview = (width) => `{
    const panel=document.querySelector('.submission-review-card');
    const amount=[...panel.querySelectorAll('.exact-amount-number')].find(span=>span.textContent==='9,223,372,036,854.775805');
    const cell=amount?.closest('dd');
    const rect=amount?.getBoundingClientRect();
    !!cell && amount.getClientRects().length===1 && rect.right<=cell.getBoundingClientRect().right && document.documentElement.scrollWidth<=${width};
  }`;
  await check(exactWebReview(1440));
  await check("document.querySelector('.builder-summary').getBoundingClientRect().bottom <= document.querySelector('.submission-review-card').getBoundingClientRect().top");
  await shot('server-job-review');
  await send('browsingContext.setViewport',{context,viewport:{width:320,height:844}});
  await check(exactWebReview(320));
  await evaluate("document.querySelector('.submission-review-card').scrollIntoView({block:'start'})");
  await shot('server-exact-spending-review-320');
  await clickText("Edit spending limits");
  await check("document.activeElement.id === 'builder-budget' && document.querySelector('#builder-budget').value === '9223372036854.775805'");
  await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
  await clickText('Submit job');
  await check("document.querySelector('#member-title').textContent==='Job details' && document.querySelector('#member-data .queue-finding')?.textContent.includes('Waiting for assignment')");
  assert.deepEqual(JSON.parse(await evaluate(webWireQuote)),[exactWebQuote,exactWebQuote,exactWebQuote]);
  await send('browsingContext.reload',{context,wait:'complete'});
  await check("document.querySelector('#member-data .queue-finding')?.textContent.includes('Waiting for assignment')");
  await check("document.querySelector('#member-health').textContent.includes('Pool connected')");
  const originalJob = await evaluate("document.querySelector('#member-data .record-id').textContent");
  await clickText('Duplicate job');
  await check("document.querySelector('#member-data').textContent.includes('Review job copy')");
  await shot('server-job-copy');
await evaluate(`(() => {
  const original = window.fetch;
  window.fetch = async (path, options) => {
    if (path.startsWith('/v1/jobs/') && path.endsWith('/copy') && options?.method === 'POST') {
      const response = await original(path, options);
      window.acceptedCopy = (await response.json()).job;
      throw new TypeError('Copy response was lost');
    }
    if (path.startsWith('/v1/submissions/')) throw new TypeError('Receipt lookup temporarily unavailable');
    return original(path, options);
  };
})()`);
  await clickText('Submit new job');
await check("document.querySelector('#member-data .job-copy-review').textContent.includes('Copy status is unavailable')");
const recoveredCopyId = await evaluate("window.acceptedCopy");
assert.match(recoveredCopyId,/^[a-f0-9-]{36}$/);
const copyStorageKey = "pool-job-copy-" + originalJob;
assert.match(await evaluate(`sessionStorage.getItem(${JSON.stringify(copyStorageKey)})`),/^[a-f0-9-]{36}$/);
await shot('server-job-copy-unconfirmed');
await send('browsingContext.reload',{context,wait:'complete'});
await check(`document.querySelector('#member-data .record-id')?.textContent === ${JSON.stringify(originalJob)}`);
await evaluate(`(() => {
  const original = window.fetch;
  window.fetch = (path, options) => path.endsWith('/copy-quote') ?
    Promise.reject(new Error('Fresh quote unavailable')) : original(path, options);
  window.restoreCopyFetch = () => { window.fetch = original; };
})()`);
await clickText('Duplicate job');
await check(`document.querySelector('#member-data .record-id')?.textContent === ${JSON.stringify(recoveredCopyId)} && document.querySelector('#member-data .queue-finding')?.textContent.includes('Waiting for assignment')`);
await runtimeQueueNotice(`/v1/jobs/${recoveredCopyId}`, '#member-data', 'server-owned-runtime-queue');
assert.equal(await evaluate(`sessionStorage.getItem(${JSON.stringify(copyStorageKey)}) === null`), true);
await evaluate("window.restoreCopyFetch()");
  await navigate('/?view=jobs&job=ed6b44f9-8217-44a2-acf1-f1259a75c1b2');
  await check("document.querySelector('#member-data .task-attempt-details summary')?.textContent.includes('Attempts and output')");
  await evaluate("for (const section of document.querySelectorAll('#member-data .task-attempt-details')) section.open=true");
  await check("document.querySelector('#member-data').innerText.includes('Provider can reconnect until') && document.querySelector('#member-data').innerText.includes('Recovery requeues') && document.querySelector('#member-data').innerText.includes('Stop unconfirmed')");
  assert.equal(await evaluate("document.querySelector('.task-attempt-details').closest('.table-wrap').scrollWidth === document.querySelector('.task-attempt-details').closest('.table-wrap').clientWidth"),true);
  await shot('server-worker-recovery');
  await send('browsingContext.activate',{context});
  await evaluate("document.querySelector('.task-filters button:nth-child(2)').focus()");
  await send('input.performActions',{context,actions:[{type:'key',id:'ready-task-filter',actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
  await check("document.querySelector('.job-task-table h3')?.textContent === 'Tasks ready to collect'");
  await check("document.querySelectorAll('.job-task-table tbody tr').length === 1 && document.querySelector('.job-task-table tbody tr').textContent.includes('Ready in installed client')");
  assert.equal(await evaluate("document.activeElement === document.querySelector('.task-filters button[aria-pressed=true]')"),true);
  await evaluate("document.querySelector('.task-filters').scrollIntoView({block:'center'})");
  await shot('web-ready-task-filter');
  await clickText('All tasks','.task-filters');
  await check("document.querySelectorAll('.job-task-table tbody tr').length === 4");
  await evaluate(`(async () => {
    const route = "/v1/jobs/ed6b44f9-8217-44a2-acf1-f1259a75c1b2";
    const originalFetch = window.fetch;
    const originalTimeout = window.setTimeout;
    const originalClear = window.clearTimeout;
    const sample = await originalFetch(route).then(response => response.json());
    const pending = new Map();
    let handle = 0;
    window.jobWatch = {
      mode: "active",
      requests: 0,
      due: () => [...pending.values()].map(task => task.delay),
      run() {
        const item = pending.entries().next().value;
        if (!item) throw Error("Expected an automatic check");
        const [id,task] = item;
        pending.delete(id);
        task.run();
      },
      restore() {
        window.fetch = originalFetch;
        window.setTimeout = originalTimeout;
        window.clearTimeout = originalClear;
      },
    };
    window.setTimeout = (run,delay,...args) => {
      if (![15000,30000,60000,120000].includes(delay)) return originalTimeout(run,delay,...args);
      const id = --handle;
      pending.set(id,{delay,run:() => run(...args)});
      return id;
    };
    window.clearTimeout = id => pending.delete(id) || originalClear(id);
    window.fetch = (path, options) => {
      if (String(path) !== route) return originalFetch(path,options);
      jobWatch.requests++;
      if (jobWatch.mode === "offline") return Promise.reject(new TypeError("Connection lost"));
      if (jobWatch.mode === "denied") return Promise.resolve(Response.json({}, {status:403}));
      if (jobWatch.mode === "hold") return new Promise((_resolve,reject) => {
        jobWatch.blockedSignal = options.signal;
        options.signal.addEventListener("abort",() => reject(options.signal.reason),{once:true});
      });
      const result = structuredClone(sample);
      if (jobWatch.mode === "ready") {
        result.tasks[0].state = "awaiting_delivery";
        result.tasks[0].attempt_state = "awaiting_delivery";
        result.tasks[0].can_download = true;
        result.tasks[0].output_sha256 = result.tasks[1].output_sha256;
        result.tasks[0].receipt = result.tasks[1].receipt;
        result.tasks[0].download_until = new Date(Date.now()+3600000).toISOString();
      }
      if (["finished","pending-stop"].includes(jobWatch.mode)) {
        for (const task of result.tasks) {
          task.state = "accepted";
          task.can_download = false;
        }
        result.detail.cancellation = {can_request:false,unconfirmed:jobWatch.mode === "pending-stop" ? 1 : 0};
      }
      result.detail.task_states = result.tasks.reduce((total,task) => {
        total[task.state] = (total[task.state] ?? 0) + 1;
        return total;
      }, {});
      const pickup = result.tasks.filter(task => task.state === "awaiting_delivery" && task.can_download);
      result.detail.ready_to_collect = pickup.length;
      result.detail.first_pickup_deadline = pickup.map(task => task.download_until).sort()[0] ?? null;
      return Promise.resolve(Response.json(result));
    };
  })()`);
  await clickText('Refresh tasks');
  await check("jobWatch.requests === 1 && jobWatch.due().join() === '15000'");
  await evaluate(`window.openProof = document.querySelector(".task-attempt-details");
    openProof.open = true;
    window.proofControl = openProof.querySelector("summary");
    proofControl.focus();
    window.previousCheck = document.querySelector(".job-monitor-freshness").textContent.split("Last checked ")[1];
    jobWatch.mode="offline";
    jobWatch.run();`);
  await check("document.querySelector('.job-monitor-freshness').textContent.includes('Showing last known status · Last checked ' + previousCheck) && document.querySelector('#member-health').dataset.connected === 'false' && jobWatch.due().join() === '30000'");
  await evaluate(`Object.defineProperty(document,"hidden",{configurable:true,value:true});
    document.dispatchEvent(new Event("visibilitychange"));`);
  assert.equal(await evaluate("jobWatch.due().length"),0);
  await shot('server-job-live-offline');
  await evaluate(`jobWatch.mode="ready";
    delete document.hidden;
    document.dispatchEvent(new Event("visibilitychange"));`);
  await check("document.querySelector('.job-monitor-freshness').textContent.includes('Updating automatically') && document.querySelector('#member-health').dataset.connected === 'true' && document.querySelector('.job-task-table tbody tr').textContent.includes('Ready in installed client') && jobWatch.due().join() === '15000'");
  assert.equal(await evaluate("openProof === document.querySelector('.task-attempt-details') && openProof.open && document.activeElement === proofControl"),true);
  await shot('server-job-live-ready');
  await check("document.querySelector('.job-collection-state').textContent.includes('2 ready to collect') && document.querySelector('.job-collection-deadline').textContent.includes('Earliest deadline')");
  await evaluate(`{
    const anchorClick = HTMLAnchorElement.prototype.click;
    HTMLAnchorElement.prototype.click = function () {
      if (!this.download.endsWith(".compute-pool-job")) return anchorClick.call(this);
      window.webReference = fetch(this.href).then(response => response.text())
        .then(text => JSON.stringify({text,name:this.download}));
    };
    window.restoreReferenceDownload = () => { HTMLAnchorElement.prototype.click = anchorClick; };
  }`);
  await clickText('Download job reference','.job-collection');
  pickupReferenceFile = JSON.parse(await evaluate("window.webReference"));
  assert.equal(pickupReferenceFile.name,'compute-job-ed6b44f9.compute-pool-job');
  assert.equal(pickupReferenceFile.text,'Compute Pool job reference v1\ned6b44f9-8217-44a2-acf1-f1259a75c1b2\n');
  await evaluate("window.restoreReferenceDownload()");
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await evaluate("document.querySelector('.job-collection').scrollIntoView({block:'center'})");
  await shot('web-job-reference-mobile');
  await evaluate("Object.defineProperty(navigator,'clipboard',{configurable:true,value:{writeText:()=>Promise.reject(new Error('Demo clipboard unavailable'))}})");
  await clickText('Copy job ID','.job-collection');
  await check("document.querySelector('.job-collection-reference input') === document.activeElement");
  pickupReference = await evaluate("document.activeElement.value");
  assert.equal(pickupReference,'ed6b44f9-8217-44a2-acf1-f1259a75c1b2');
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await check("document.documentElement.scrollWidth <= 390");
  await evaluate("document.querySelector('.job-collection').scrollIntoView({block:'center'})");
  await shot('web-result-collection-handoff-mobile');
  await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
  await evaluate("delete navigator.clipboard");
  await evaluate("jobWatch.mode='denied';jobWatch.run()");
  await check("document.querySelector('.job-monitor-freshness').textContent.includes('unavailable to your account') && !document.querySelector('.job-task-table') && jobWatch.due().length === 0");
  await evaluate("jobWatch.mode='pending-stop'");
  await clickText('Refresh tasks');
  await check("document.querySelector('.job-monitor-status').textContent.includes('4 verified') && document.querySelector('.job-stop-status').textContent.includes('Stop unconfirmed') && jobWatch.due().join() === '15000'");
  await evaluate("jobWatch.mode='finished';jobWatch.run()");
  await check("document.querySelector('.job-monitor-freshness').textContent.includes('Automatic updates finished') && document.querySelector('.job-monitor-status').textContent.includes('4 verified')");
  assert.equal(await evaluate("jobWatch.due().length"),0);
  await evaluate("jobWatch.mode='active'");
  await clickText('Refresh tasks');
  await check("jobWatch.due().join() === '15000'");
  await evaluate("jobWatch.mode='hold';jobWatch.run()");
  await click('[data-page=schedules]');
  await check("jobWatch.blockedSignal.aborted && !document.querySelector('.job-monitor') && jobWatch.due().length === 0");
  await evaluate("jobWatch.restore()");
  await clickText('View schedule');
  await check("document.querySelector('#member-data').textContent.includes('Per-run spending cap') && document.querySelector('#member-data').textContent.includes('America/Vancouver')");
  if (await evaluate("document.querySelector('#member-data').textContent.includes('Resume schedule')")) {
    await clickText('Resume schedule');
    await check("document.querySelector('#member-feedback').textContent==='Schedule resumed.'");
    await clickText('View schedule');
  }
  await clickText('Timeline');
  await check("document.querySelector('.schedule-agenda time')?.dateTime && document.querySelector('.schedule-agenda').textContent.includes('America/Vancouver')");
  await shot('server-schedule-timeline');
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  const overflow = await evaluate("document.documentElement.scrollWidth");
  if (overflow > 390) {
    await shot('server-schedule-mobile-overflow');
    const elements = await evaluate("JSON.stringify([...document.querySelectorAll('#member-data *')].filter(el => el.getBoundingClientRect().right>390).slice(0,12).map(el => [el.tagName,el.className,Math.round(el.getBoundingClientRect().right)]))");
    throw Error(`Schedule timeline overflows at 390px (${overflow}px): ${elements}`);
  }
  await shot('server-schedule-mobile');
  await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
  await clickText('Pause future runs');
  await check("document.querySelector('#member-data').textContent.includes('No future eligibility times.')");
  await clickText('List');
  await check("document.querySelector('#member-data').textContent.includes('Paused')");
  await shot('server-schedules');
  await click('[data-page=billing]');
  await check("document.querySelector('.credit-activity summary')?.checkVisibility()");
  await click('.credit-activity summary');
  await check("[...document.querySelectorAll('.credit-activity dd')].map(item=>item.textContent).join('|') === '0 credits|15 credits|1.25 credits|1.75 credits|14.5 credits'");
  await click('.credit-activity summary');
  await check("document.querySelector('.allowances-panel')?.textContent.includes('14.375 credits') && document.querySelector('.allowances-panel').textContent.includes('69.375 credits') && document.querySelector('.allowances-panel').textContent.includes('75 USD')");
  await clickText('View usage');
  await check("document.querySelector('#member-data').textContent.includes('0.125 credits') && document.querySelector('#member-data').textContent.includes('cpu-v2')");
  await check("document.querySelector('.usage-details').textContent.includes('0.675 credits') && document.querySelector('.usage-details').textContent.includes('0.05 credits') && document.querySelector('.usage-details').textContent.includes('2.5 s')");
  await check("['cpu-v2','Fraction from earlier jobs','Fraction carried forward','0.5 microcredits'].every(text=>document.querySelector('.usage-details').textContent.includes(text))");
await check("['CPU quota used (estimate)','50%','From start to output availability'].every(text=>document.querySelector('.usage-details').textContent.includes(text))");
assert.match(await evaluate(`attemptActivity.taskIssue({state:'queued',issue:{code:'gpu_memory_exhausted',
  outcome:'waiting_same_vram',vram_gib:16,deadline:'2026-12-05T12:00:00Z'}})`),
  /16 GiB GPU.*Waiting until.*a different GPU with the same memory/);
assert.match(await evaluate(`attemptActivity.taskIssue({state:'failed',issue:{code:'gpu_memory_exhausted',
  outcome:'spending_cap',vram_gib:16}})`),/spending cap.*Reduce memory demand/);
assert.deepEqual(await evaluate(`JSON.stringify([
  attemptActivity.cpuQuota({cpu_us:0, resources:{cpu_millis:1000}, started_at:'2026-12-05T12:00:00Z', result_available_at:'2026-12-05T12:00:01Z'})[1],
  attemptActivity.cpuQuota({cpu_us:2000000, resources:{cpu_millis:1000}, started_at:'2026-12-05T12:00:00Z', result_available_at:'2026-12-05T12:00:01Z'})[1],
  attemptActivity.cpuQuota({cpu_us:500000, resources:{cpu_millis:1000}})[1],
  attemptActivity.cpuQuota({cpu_us:null, resources:{cpu_millis:1000}})[1],
])`),JSON.stringify([
  '0% · From start to output availability',
  'Unavailable · CPU usage and observed timing disagree',
  'Unavailable · Start or output timing missing or invalid',
  'Unavailable · CPU measurement or quota missing',
]));
  await check("['0.125 credits charged','0.1 USD earned','Funds reserved','Hold released','Own machines'].every(text=>document.querySelector('.usage-statement').textContent.includes(text))");
  await clickText('Inspect attempt');
  await check("document.querySelector('.usage-details').textContent.includes('Attempt status') && document.querySelector('.usage-details').textContent.includes('2.500000 seconds')");
  await check(`document.querySelector('.usage-details [data-milestone="result.received"] small')?.textContent === '7.5 s after availability'`);
  assert.deepEqual(JSON.parse(await evaluate(`JSON.stringify([...document.querySelectorAll('.usage-details [data-milestone]')].map(el=>el.dataset.milestone))`)),
    ["assigned","started","output_available","transfer_observed","result.received"]);
  assert.equal(await evaluate(`attemptActivity.render({assigned:'2026-12-05T12:00:08Z',started:'2026-12-05T12:00:02Z'})
    .querySelector('[data-milestone=started] small') === null`),true);
  await shot('server-billing');
  for (const size of [{width:1280,height:800},{width:768,height:900},{width:390,height:844}]) {
    await send('browsingContext.setViewport',{context,viewport:size});
    assert.equal(await evaluate(`document.documentElement.scrollWidth <= ${size.width}`),true);
  }
  await shot('server-mobile');
  assert.equal(await evaluate("[...document.querySelectorAll(':is(.allowances-panel,.wallet-balances) .table-wrap')].every(region=>region.scrollWidth===region.clientWidth)"),true);
  await evaluate("document.querySelector('.allowances-panel').scrollIntoView({block:'center'})");
  await shot('server-spending-allowances-mobile');
  assert.equal(await evaluate("document.querySelector('.usage-statement .table-wrap').scrollWidth === document.querySelector('.usage-statement .table-wrap').clientWidth"),true);
  await evaluate("document.querySelector('.usage-statement').scrollIntoView({block:'center'})");
  await shot('server-usage-statement-mobile');
  await evaluate("document.querySelector('.usage-details').scrollIntoView({block:'start'})");
  await shot('server-usage-settlement-mobile');
  await evaluate("document.querySelector('.usage-details .attempt-milestones').scrollIntoView({block:'center'})");
  await shot('server-attempt-activity-mobile');
  await clickText('View peer transfers','.usage-details');
  await check("document.querySelector('.attempt-transfer-results h4')?.textContent==='Peer transfers · page 1' && document.querySelectorAll('.attempt-transfer-record').length===25");
  await check("document.querySelector('.attempt-transfer-record summary')?.textContent.includes('Grant issued') && [...document.querySelectorAll('.attempt-transfer-record summary')].some(row=>row.textContent.includes('Validation rejected'))");
  await clickText('Next transfers','.attempt-transfer-panel');
  await check("document.querySelector('.attempt-transfer-results h4')?.textContent==='Peer transfers · page 2' && document.querySelectorAll('.attempt-transfer-record').length===2");
  await click('.attempt-transfer-record summary');
  await check("document.querySelector('.attempt-transfer-record').open && document.querySelector('.attempt-transfer-record').innerText.includes('Output verified') && document.querySelector('.attempt-transfer-record').innerText.includes(Number(65536).toLocaleString() + ' B') && document.querySelector('.attempt-transfer-record').innerText.includes('544 B')");
  await send('browsingContext.setViewport',{context,viewport:{width:320,height:844}});
  assert.equal(await evaluate("document.documentElement.scrollWidth <= 320"),true);
  assert.equal(await evaluate("document.querySelector('.attempt-transfer-id').scrollWidth <= document.querySelector('.attempt-transfer-id').clientWidth"),true);
  await evaluate("window.scrollBy(0,document.querySelector('.attempt-transfer-results').getBoundingClientRect().top - 68)");
  await shot('web-attempt-transfer-history-mobile');
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await evaluate(`{
    const click = HTMLAnchorElement.prototype.click;
    window.restoreTransferDownloads = () => { HTMLAnchorElement.prototype.click = click };
    HTMLAnchorElement.prototype.click = function() {
      if (!this.download.includes("-transfers-")) return click.call(this);
      window.transferDownload = fetch(this.href).then(response=>response.text());
    };
  }`);
  await clickText('Download this page (JSON)','.attempt-transfer-panel');
  const exportedTransferPage = JSON.parse(await evaluate("window.transferDownload"));
  assert.equal(exportedTransferPage.version,1);
  assert.equal(exportedTransferPage.transfers.length,2);
  assert.equal(exportedTransferPage.transfers[0].segment_bytes,544);
  assert.equal(exportedTransferPage.transfers[0].verified_output,true);
  assert.equal('permit' in exportedTransferPage.transfers[0],false);
  await evaluate("restoreTransferDownloads()");
  await clickText('Previous transfers','.attempt-transfer-panel');
  await check("document.querySelector('.attempt-transfer-results h4')?.textContent==='Peer transfers · page 1'");
  await evaluate(`{
    const origin = window.fetch.bind(window);
    window.restoreTransferFetch = () => { window.fetch = origin };
    window.fetch = (url,options) => String(url).includes('/transfers')
      ? Promise.resolve(Response.json({},{status:403})) : origin(url,options);
  }`);
  await clickText('Refresh transfers','.attempt-transfer-panel');
  await check("document.querySelector('.attempt-transfer-panel > p')?.textContent.includes('unavailable to your account') && !document.querySelector('.attempt-transfer-record')");
  await evaluate("restoreTransferFetch()");
  await clickText('Refresh transfers','.attempt-transfer-panel');
  await check("document.querySelector('.attempt-transfer-results h4')?.textContent==='Peer transfers · page 1'");
  console.log("Firefox verified paginated peer transfer stages, resume offsets, metadata export, and viewer access-denial recovery.");
  await clickText('Close usage details');
  assert.equal(await evaluate("document.activeElement.textContent"),"View usage");
await click('.usage-statement tbody tr:nth-child(5) button');
await check("['GPU ran out of memory on a 16 GiB GPU','retry deadline','No covered telemetry','Overflow attempt charge','No charge'].every(text=>document.querySelector('.usage-details').textContent.includes(text))");
await evaluate("document.querySelector('.usage-details').scrollIntoView({block:'start'})");
await shot('server-gpu-memory-overflow');
await click('.usage-statement tbody tr:nth-child(2) button');
  await check("document.querySelector('.usage-details').textContent.includes('Provider payable (USD)') && ![...document.querySelectorAll('.usage-details button')].some(button=>button.textContent==='View job')");
  await checkUsageFilters("#member-usage-search",".usage-statement","web-usage-search-mobile");
  await navigate('/?view=billing&q=Sample+3');
  await check("document.querySelector('#member-usage-search [name=job]')?.value === 'Sample 3' && document.querySelectorAll('.usage-statement tbody tr').length === 1");
  await navigate('/?view=jobs&job=ed6b44f9-8217-44a2-acf1-f1259a75c1b2');
  await check(`Boolean(document.querySelector('a[href*="view=billing"][href*="job="]'))`);
  await click('a[href*="view=billing"][href*="job="]');
  await check("document.querySelector('#member-usage-search [name=job]')?.value === 'ed6b44f9-8217-44a2-acf1-f1259a75c1b2' && document.querySelectorAll('.usage-statement tbody tr').length === 4");
  const filteredUsagePage = await evaluate("location.pathname + location.search");
  await navigate(filteredUsagePage);
  await check("document.querySelectorAll('.usage-statement tbody tr').length === 4");
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await navigate('/operator-demo/');
  await check("document.querySelector('#records').textContent.includes('Workshop')");
  await shot('admin-users');
 await check("document.querySelector('#open-invitations').checkVisibility() && !document.querySelector('#operator-guide').open");
 await click('#open-invitations');
 await check("document.activeElement.id === 'invite-name' && !document.querySelector('#open-invitations').checkVisibility()");
 await click('[data-admin-page=customers]');
 await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
 await check("!document.querySelector('#admin-navigation').checkVisibility() && document.documentElement.scrollWidth <= 390");
 await click('[aria-controls=admin-navigation]');
 await check("document.querySelector('#admin-navigation').checkVisibility()");
 await evaluate("document.querySelector('[data-admin-page=capacity]').focus()");
 await send('input.performActions',{context,actions:[{type:'key',id:'keyboard',actions:[
   {type:'keyDown',value:'\uE00C'},{type:'keyUp',value:'\uE00C'},
 ]}]});
 await check("document.activeElement.getAttribute('aria-controls') === 'admin-navigation' && !document.querySelector('#admin-navigation').checkVisibility()");
 await click('[aria-controls=admin-navigation]');
 await click('[data-admin-page=capacity]');
 await check("document.activeElement.id === 'page-title' && !document.querySelector('#admin-navigation').checkVisibility()");
 await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
 await check("document.querySelector('#capacity-totals').textContent.includes('CPU')");
 await shot('admin-fleet');
  await evaluate(`{
    document.querySelector('#fleet-query').value='encode GPU 52';
    document.querySelector('#fleet-search').requestSubmit();
  }`);
  await check("document.querySelectorAll('#records tbody tr').length===1 && document.querySelector('#records').textContent.includes('Offline encode GPU 52')");
  await shot('admin-fleet-search');
  await click('#fleet-clear-query');
  await check("document.querySelectorAll('#records tbody tr').length===50");
  const fleetFilter = value => evaluate(`{ const select=document.querySelector('#fleet-state'); select.value=${JSON.stringify(value)}; select.dispatchEvent(new Event('change')); }`);
  await fleetFilter("restricted");
  await check("document.querySelectorAll('#records tbody tr').length===4 && document.querySelector('#records').textContent.includes('Paused by owner') && document.querySelector('#records').textContent.includes('Low disk space') && document.querySelector('#records').textContent.includes('Reconciling local attempts') && document.querySelector('#records').textContent.includes('Runtime unavailable') && document.querySelector('#records').textContent.includes('Recent check-in')");
  await click('#records tbody tr:first-child button');
  await check("document.activeElement.id==='record-detail-title' && document.querySelector('#machine-next-step').textContent.includes('owner can resume') && document.querySelector('#machine-facts').textContent.includes('Last capacity report')");
  await click('#close-record-detail');
  await check("document.activeElement.closest('#records') !== null");
  await click('#records tbody tr:nth-child(2) button');
  await check("document.activeElement.id==='record-detail-title' && document.querySelector('#machine-next-step').textContent.includes('local free-disk minimum') && document.querySelector('#machine-facts').textContent.includes('Recent check-in') && document.querySelector('#machine-facts').textContent.includes('Low disk space')");
  await shot('admin-fleet-low-disk');
  await click('#close-record-detail');
  await click('#records tbody tr:nth-child(3) button');
  await check("document.querySelector('#machine-next-step').textContent.includes('Check Attempt cleanup')");
  await shot('admin-fleet-local-recovery');
  await click('#close-record-detail');
  await click('#records tbody tr:nth-child(4) button');
  await check("document.querySelector('#machine-next-step').textContent.includes('open Diagnostics') && document.querySelector('#machine-facts').textContent.includes('Admission update') && document.querySelector('#machine-facts').textContent.includes('Recent check-in')");
  await shot('admin-fleet-runtime-unavailable');
  await click('#close-record-detail');
  await fleetFilter("offline");
  await check("document.querySelectorAll('#records tbody tr').length===50 && document.querySelector('#records').textContent.includes('No check-in yet') && !document.querySelector('#records').textContent.includes('Remote workshop')");
  await click('#next-records');
  await check("document.querySelector('#records').textContent.includes('Remote workshop') && document.querySelector('#next-records').hidden");
  await fleetFilter("reserved");
  await check("document.querySelectorAll('#records tbody tr').length===1 && document.querySelector('#records').textContent.includes('1 reservation')");
  await click('#records tbody button');
  await check("document.querySelector('#machine-facts').textContent.includes('4,096') && document.querySelector('#machine-facts').textContent.includes('Offering to pools') && !document.querySelector('#record-raw-details').open");
  await check("document.querySelector('#machine-facts').textContent.includes('Approved for owner jobs') && document.querySelector('#machine-facts').textContent.includes('16 CPU')");
  await shot('admin-fleet-reservation-detail');
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await check("document.querySelector('#machine-actions button').checkVisibility() && document.documentElement.scrollWidth===390 && document.querySelector('#machine-facts').scrollWidth===document.querySelector('#machine-facts').clientWidth");
  await shot('admin-fleet-reservation-mobile');
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await evaluate(`{
    const liveFetch=window.fetch;
    window.fetch=(path,...args)=>{
      if (!String(path).startsWith('/console/capacity?')) return liveFetch(path,...args);
      window.fetch=liveFetch;
      return Promise.reject(new TypeError('Demo connection interrupted'));
    };
  }`);
  await click('#refresh');
  await check("document.querySelector('#record-count').textContent.includes('last confirmed fleet snapshot') && document.querySelector('#records').textContent.includes('1 reservation') && document.querySelector('#machine-investigation').checkVisibility()");
  await click('#refresh');
  await check("document.querySelector('#record-count').textContent.includes('1 record') && document.querySelector('#machine-investigation').checkVisibility()");
  await clickText('View reserved attempts','#machine-actions');
  await check("document.querySelector('#record-context-label').textContent.includes('View reserved attempts') && document.querySelector('#records').textContent.includes('Waiting for stop confirmation')");
  await click('#records tbody button');
  await clickText('Inspect assigned machine','#record-detail-links');
  await check("document.querySelector('#fleet-controls').checkVisibility() && document.querySelectorAll('#records tbody tr').length===1 && document.querySelector('#records').textContent.includes('North Lab')");
  await click('[data-admin-page=capacity]');
  await check("document.querySelector('#capacity-reservations table')?.isConnected");
 await click('.capacity-reservation-details summary');
 await check("document.querySelector('#capacity-reservations table').checkVisibility()");
 await click('[data-admin-page=customers]');
  await clickText('North Lab','#records');
  await check("document.querySelector('#customer-job-attention').textContent.includes('Failed')");
  await shot('admin-customer-attention');
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await check("[...document.querySelectorAll('#audit-capacity .metric strong')].some(metric=>metric.textContent==='12') && document.querySelector('#audit-capacity').textContent.includes('1 registered') && document.querySelector('#audit-capacity').scrollWidth===document.querySelector('#audit-capacity').clientWidth");
  await evaluate("document.querySelector('.customer-capacity').scrollIntoView({block:'start'})");
  await shot('admin-customer-capacity-mobile');
  await clickText('View machines','#audit-capacity-actions');
  await check("document.querySelector('#record-context-label').textContent==='Machines owned by North Lab' && document.querySelectorAll('#records tbody tr').length===2 && document.querySelector('#records').textContent.includes('Revoked') && !document.querySelector('#records').textContent.includes('Workshop')");
  await check("[...document.querySelectorAll('#capacity-totals .metric strong')].some(metric=>metric.textContent==='12') && document.querySelector('#records').textContent.includes('12 CPU cores') && document.querySelector('#records').scrollWidth===document.querySelector('#records').clientWidth");
  await check("document.querySelector('#capacity-reservations').scrollWidth===document.querySelector('#capacity-reservations').clientWidth");
  await evaluate("document.querySelector('#record-context').scrollIntoView({block:'center'})");
  await shot('admin-customer-fleet-mobile');
  await click('#records tbody tr:first-child button');
  await check("document.querySelector('#record-detail').checkVisibility() && document.querySelector('#record-detail-data').textContent.includes('North Lab') && document.querySelector('#record-detail-links').textContent.includes('Customer account')");
  await click('#close-record-detail');
  await click('#return-to-customer');
  await check("document.querySelector('#customer-audit-title').textContent==='North Lab activity' && document.activeElement.id==='customer-audit-title'");
  await check("['0.125 credits charged','0.1 USD earned','Funds reserved','Hold released','Own machines','Settlement status unavailable'].every(text=>document.querySelector('#audit-usage').textContent.includes(text))");
  await check("document.querySelector('#audit-usage tbody tr').textContent.includes('CPU time not recorded') && document.querySelector('#audit-usage tbody tr').textContent.includes('0.8 credits')");
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await check("document.documentElement.scrollWidth===390 && document.querySelector('#audit-usage').scrollWidth===document.querySelector('#audit-usage').clientWidth");
  await evaluate("document.querySelector('#audit-usage-title').scrollIntoView({block:'start'})");
  await shot('admin-customer-settlements-mobile');
  await click('#audit-usage tr:nth-child(4) button');
  await check("document.activeElement.id==='audit-usage-detail-title' && document.querySelector('#audit-usage-detail').textContent.includes('Currently reserved') && !document.querySelector('#audit-usage-detail').textContent.includes('Final charge')");
  await clickText('Close details','#audit-usage-detail');
  await check("document.activeElement===document.querySelector('#audit-usage tr:nth-child(4) button') && document.querySelector('#audit-usage-detail').hidden");
  await click('#audit-usage tr:nth-child(2) button');
  await check("document.querySelector('#audit-usage-detail').textContent.includes('0.125 credits') && document.querySelector('#audit-usage-detail').textContent.includes('0.675 credits')");
  await shot('admin-customer-settlement-detail-mobile');
  await clickText('Open spending hold','#audit-usage-detail');
  await check("document.querySelector('#record-context-label').textContent.includes('Open spending hold') && document.querySelector('#records table tbody')?.textContent.includes('Settled')");
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await click('[data-admin-page=customers]');
  await clickText('North Lab','#records');
  await check("!!document.querySelector('#customer-job-attention li:nth-child(2) button')");
  await click('#customer-job-attention li:nth-child(2) button');
  await check("document.querySelector('#investigation-status').textContent.includes('No execution attempts recorded.') && document.querySelector('#investigation-status').textContent.includes('No eligible pool capacity') && document.querySelector('#investigation-content').hidden");
  await click('#close-record-detail');
  await clickText('Investigate job','#customer-job-attention');
  await check("document.querySelector('#investigation-facts').textContent.includes('Reservation released') && document.querySelector('#investigation-facts').textContent.includes('Latest coordinator contact')");
  await check(`document.querySelector('.investigation-activity [data-milestone="attempt.fenced"] time')?.dateTime && document.querySelector('.investigation-activity [data-milestone="attempt.termination_confirmed"] time')?.dateTime`);
  await check("document.querySelector('#investigation-attempt').selectedOptions[0].textContent === 'Task 3 · Attempt 2 · Failed'");
  await check("document.querySelector('#investigation-facts').textContent.includes('0.24 credits') && document.querySelector('#investigation-facts').textContent.includes('0 credits') && !document.querySelector('#record-raw-details').open");
  await shot('admin-job-investigation');
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await evaluate("document.querySelector('#job-investigation').scrollIntoView({block:'start'})");
  await check("document.documentElement.scrollWidth === 390");
  await shot('admin-job-investigation-mobile');
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await clickText('More attempts','#investigation-pages');
  await check("document.querySelector('#investigation-attempt').selectedOptions[0].textContent.includes('Attempt 1') && document.querySelector('#investigation-facts').textContent.includes('Reserved')");
  assert.equal(await evaluate(`!!document.querySelector('.investigation-activity [data-milestone="attempt.termination_confirmed"]')`),false);
  await clickText('Previous attempts','#investigation-pages');
  await check("document.querySelector('#investigation-attempt').selectedOptions[0].textContent.includes('Attempt 2')");
  await click('#close-record-detail');
  await check("document.activeElement.textContent === 'Investigate job'");
  await clickText('Investigate job','#customer-job-attention');
  await check("document.querySelector('#investigation-facts').textContent.includes('Reservation released')");
  await clickText('Open machine record','#investigation-facts');
  await check("document.querySelector('#record-context-label').textContent.includes('Open machine record') && document.querySelectorAll('#records tbody tr').length === 1 && document.querySelector('#records').textContent.includes('North Lab')");
  await click('[data-admin-page=customers]');
  await clickText('North Lab','#records');
  await check("document.querySelector('#customer-access-panel summary')?.textContent.includes('Access')");
  await click('#customer-access-panel summary');
  await clickText('Generate enrollment token','#customer-access-panel');
  await check("document.querySelector('#customer-access-panel').textContent.includes('This token is only shown here')");
  await clickText('Hide token','#customer-access-panel');
  await check("!document.querySelector('#customer-access-panel').textContent.includes('This token is only shown here')");
  await shot('admin-provider-enrollment');
  await clickText('Revoke pending tokens','#customer-access-panel');
  await check("document.querySelector('#customer-access-panel').textContent.includes('0 unused enrollment tokens')");
  await click('[data-admin-page=invitations]');
  await check("document.querySelector('#invitation-history')?.textContent.includes('invited-example')");
  await shot('admin-invitations');
  await evaluate("document.querySelector('#invite-name').value='synthetic-new-account'");
  await click('#invite-form button[type=submit], #invite-form button');
  await check("document.querySelector('#invite-once').checkVisibility() && document.querySelector('#invitation-history').textContent.includes('synthetic-new-account')");
  await click('#invite-clear');
  await check("document.querySelector('#invite-issued-code').value === ''");
  await click('[aria-label="Reissue code for synthetic-new-account"]');
  await check("document.activeElement.textContent === 'Keep current code'");
  await clickText('Keep current code','#admin-invitations');
  await check("document.activeElement.getAttribute('aria-label') === 'Reissue code for synthetic-new-account'");
  await click('[aria-label="Reissue code for synthetic-new-account"]');
  await clickText('Issue replacement','#admin-invitations');
  await check("document.querySelector('#invite-issued-code').value.length === 64");
  await click('[aria-label="Revoke invitation for synthetic-new-account"]');
  await clickText('Revoke invitation','#admin-invitations');
  await check("[...document.querySelectorAll('#invitation-history tbody tr')].some(row => row.textContent.includes('synthetic-new-account') && row.textContent.includes('Revoked')) && !document.querySelector('#invite-issued-code').value");
  await navigate('/machine');
  await check("document.querySelector('#machine-workspace').checkVisibility() && document.querySelector('#machine-admission').textContent.includes('Pause new jobs')");
  if (await evaluate("document.querySelector('#machine-mode').textContent === 'Stopped'")) {
    await clickText('Resume accepting jobs','#machine-admission');
    await check("document.querySelector('#machine-mode').textContent === 'Waiting for coordinator contact'");
  }
  await shot('machine-overview');
 await check("document.querySelector('.machine-stats').textContent.includes('Unconfirmed')");
  await check("document.querySelector('#machine-readiness-title').textContent === 'Waiting for coordinator contact' && document.querySelector('#machine-running-count').textContent === '1'");
  await click('#machine-readiness-action');
  await check("document.querySelector('#machine-title').textContent === 'Diagnostics' && document.querySelector('#machine-readiness').hidden");
  await click('[data-machine=overview]');
  const machineCondition = async (condition, expectedMode) => {
    const response = await evaluate(`fetch('/demo/machine-condition', {method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({condition:${JSON.stringify(condition)}})}).then(response => response.status)`);
    assert.equal(response,200);
    await click('#machine-refresh');
    await check(`document.querySelector('#machine-readiness-title').textContent === ${JSON.stringify(expectedMode)}`);
  };
  await machineCondition('outside-hours','Outside sharing hours');
  await check("document.querySelector('#machine-readiness-detail').textContent.startsWith('Next sharing window opens')");
  await click('#machine-readiness-action');
  await check("document.querySelector('#machine-title').textContent === 'Availability'");
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await evaluate("document.querySelector('.weekly-editor summary').focus()");
await send('input.performActions',{context,actions:[{type:'key',id:'weekly-hours-edit',actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
await evaluate(`(() => {
  const [opens, closes] = document.querySelectorAll('.weekly-times input');
  opens.value = '20:00'; closes.value = '04:00';
  opens.dispatchEvent(new Event('input', {bubbles:true}));
})()`);
await check("document.querySelector('.weekly-times input').validity.customError");
await evaluate(`(() => {
  const opens = document.querySelector('.weekly-times input');
  opens.value = '23:30';
  opens.dispatchEvent(new Event('input', {bubbles:true}));
})()`);
await click('.weekly-days input[value="2"]');
await check("document.querySelector('.weekly-editor form').checkValidity() && document.documentElement.scrollWidth <= 390");
await evaluate("window.scrollBy(0, document.querySelector('.weekly-editor').getBoundingClientRect().top - 62)");
let refreshYear = 2040;
const refreshMachineEditor = async (changeStatus = "() => {}") => {
  const year = ++refreshYear;
  await evaluate(`(() => {
    const fetchStatus = window.fetch;
    window.fetch = async (path, ...args) => {
      if (path !== '/machine/status') return fetchStatus(path, ...args);
      window.fetch = fetchStatus;
      const response = await fetchStatus(path, ...args);
      const status = await response.json();
      status.sampled_at = '${year}-06-01T12:00:00Z';
      (${changeStatus})(status);
      return Response.json(status);
    };
  })()`);
  await click('#machine-refresh');
  await check(`document.querySelector('#machine-updated').textContent.includes('${year}')`);
};
await evaluate("window.draftField = document.querySelector('.weekly-times input'); window.draftField.focus()");
await refreshMachineEditor();
await check("document.activeElement === window.draftField && window.draftField.value.startsWith('23:30') && document.querySelector('.weekly-editor').open");
await shot('machine-weekly-editor-mobile');
await evaluate("document.querySelector('.weekly-editor button[type=submit]').focus()");
await send('input.performActions',{context,actions:[{type:'key',id:'weekly-hours-save',actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
await check("document.querySelector('#machine-feedback').textContent.includes('Weekly hours saved') && document.querySelector('.availability-windows tbody').textContent.includes('Mon, Wed, Thu, Fri') && /4:00.*next day/.test(document.querySelector('.availability-windows tbody').textContent)");
assert.equal(await evaluate("document.activeElement.matches('.weekly-editor summary')"),true);
await evaluate("window.scrollBy(0, document.querySelector('.availability-windows').getBoundingClientRect().top - 62)");
await shot('machine-weekly-hours-saved');
await click('.weekly-editor summary');
await check("!document.querySelector('.weekly-days input[value=\"2\"]').checked && document.querySelector('.weekly-times input').value.startsWith('23:30')");
await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
await evaluate("window.scrollBy(0, document.querySelector('.availability-windows').getBoundingClientRect().top - 70)");
await shot('machine-weekly-editor-desktop');
await click('[data-machine=resources]');
await clickText('Save sharing choices','#machine-data');
await check("document.querySelector('#machine-feedback').textContent.includes('Sharing choices saved')");
await clickText('Manage weekly hours','#machine-data');
await check("/(11|23):30/.test(document.querySelector('.availability-windows tbody').textContent)");
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await check("document.querySelector('#machine-dates-off').textContent.includes('Machine administrator') && !document.querySelector('#machine-dates-off button[aria-label]')");
await click('#date-exception-edit summary');
const updateDateRange = (from, through) => evaluate(`(() => {
  document.querySelector('#date-off-from').value = ${JSON.stringify(from)};
  const end = document.querySelector('#date-off-through');
  end.value = ${JSON.stringify(through)};
  end.dispatchEvent(new Event('input', {bubbles:true}));
})()`);
await updateDateRange("2026-12-09", "2026-12-07");
await check("document.querySelector('#date-off-through').validity.customError && document.querySelector('.date-exception-error').textContent.includes('on or after')");
await updateDateRange("2026-12-07", "2026-12-09");
await check("document.querySelector('#date-exception-edit form').checkValidity() && document.documentElement.scrollWidth <= 390");
await evaluate("window.scrollBy(0, document.querySelector('#machine-dates-off').getBoundingClientRect().top - 60)");
await evaluate("window.draftField = document.querySelector('#date-off-through'); window.draftField.focus()");
await refreshMachineEditor();
await check("document.activeElement === window.draftField && window.draftField.value === '2026-12-09' && document.querySelector('#date-off-from').value === '2026-12-07'");
await shot('machine-dates-off-editor');
await evaluate("document.querySelector('#date-exception-edit button[type=submit]').focus()");
await send('input.performActions',{context,actions:[{type:'key',id:'dates-off-save',actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
await check("document.querySelector('#machine-feedback').textContent.includes('Dates off saved') && document.querySelector('#machine-mode').textContent === 'Dates off in effect' && document.querySelector('#machine-dates-off').textContent.includes('Includes today') && document.querySelector('#machine-dates-off button[aria-label]')");
await check("document.activeElement.matches('#date-exception-edit summary') && /(11|23):30/.test(document.querySelector('.availability-windows tbody').textContent)");
await click('[data-machine=resources]');
await clickText('Save sharing choices','#machine-data');
await check("document.querySelector('#machine-feedback').textContent.includes('Sharing choices saved')");
await clickText('Manage weekly hours','#machine-data');
await check("document.querySelector('#machine-dates-off').textContent.includes('Includes today')");
await click('a[href="#machine-dates-off"]');
await evaluate("window.scrollBy(0, document.querySelector('#machine-dates-off').getBoundingClientRect().top - 60)");
await shot('machine-dates-off-list');
await click('[data-machine=overview]');
await check("document.querySelector('#machine-readiness-title').textContent === 'Dates off in effect' && document.querySelector('#machine-window-state').textContent === 'Dates off in effect'");
await shot('machine-dates-off-active');
await click('#machine-readiness-action');
await evaluate("window.realConfirm = window.confirm; window.confirm = () => false");
await click('#machine-dates-off button[aria-label]');
await check("document.querySelector('#machine-dates-off button[aria-label]') && document.querySelector('#machine-mode').textContent === 'Dates off in effect'");
await evaluate("window.confirm = window.realConfirm");
await click('#machine-dates-off button[aria-label]');
await check("document.querySelector('#machine-feedback').textContent.includes('Dates off removed') && document.querySelector('#machine-mode').textContent === 'Outside sharing hours' && document.querySelector('#machine-dates-off').textContent.includes('Machine administrator') && !document.querySelector('#machine-dates-off button[aria-label]')");
await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await click('[data-machine=overview]');
await machineCondition('overnight-overlap','Accepting eligible work');
await check("document.querySelector('#machine-window-next').textContent.includes('11:00') && document.querySelector('#machine-window-next').textContent.endsWith('UTC-07:00') && document.querySelector('#machine-window-deadline').textContent.includes('8:03') && document.querySelector('#machine-window-deadline').checkVisibility()");
await send('browsingContext.setViewport',{context,viewport:{width:320,height:800}});
await check("document.documentElement.scrollWidth <= 320 && document.querySelector('#machine-stop').checkVisibility()");
await shot('machine-sharing-deadline-mobile');
await click('[data-machine=availability]');
await check("document.querySelector('#machine-data').textContent.includes('New job deadline') && /8:03.*next day/.test(document.querySelector('#machine-data td:nth-child(3)').textContent)");
await check("(() => { const table = document.querySelector('.availability-windows .table-wrap'); return table.scrollWidth <= table.clientWidth; })()");
await shot('machine-availability-overnight-mobile');
await evaluate("document.querySelector('#machine-data table').scrollIntoView({block:'end'})");
await shot('machine-availability-weekly-windows-mobile');
await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
await click('[data-machine=overview]');
  await machineCondition('image-unavailable','Runtime setup required');
  await check("document.querySelector('#machine-readiness-detail').textContent.includes('stage each approved image by its exact digest')");
  await click('#machine-readiness-action');
  await check("document.querySelector('.diagnostic-check[data-check=runtime] [role=status]').textContent==='Workload image unavailable'");
  await click('[data-machine=overview]');
  await machineCondition('runtime-unavailable','Runtime setup required');
await check("document.querySelector('#machine-readiness-detail').textContent.includes('Re-run the documented CPU qualification')");
await click('#machine-readiness-action');
await check("document.querySelector('.diagnostic-check[data-check=runtime] [role=status]').textContent==='CPU qualification missing or out of date' && document.querySelector('.diagnostic-check[data-check=coordinator] [role=status]').textContent==='Recent contact'");
await check("document.querySelector('#machine-feedback').textContent===''");
await shot('machine-runtime-qualification');
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await check("document.documentElement.scrollWidth===390");
await evaluate("document.querySelector('.machine-diagnostic-details summary').focus()");
await send('input.performActions',{context,actions:[{type:'key',id:'machine-diagnostics-keyboard',actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
await check("document.querySelector('.machine-diagnostic-details').open && document.querySelector('.machine-diagnostic-details pre').textContent.includes('compute-agent doctor')");
await shot('machine-diagnostics-local-command-mobile');
await evaluate(`{ const live=window.fetch;window.fetch=(...args)=>{
  if (args[0] !== '/machine/status') return live(...args);
  window.fetch=live;
  return Promise.resolve(Response.json({error:"Fixture supervisor unavailable"},{status:503}));
}; }`);
await click('#machine-refresh');
await check("document.querySelector('.diagnostic-check[data-check=supervisor] [role=status]').textContent==='Unavailable' && document.querySelector('.diagnostic-check[data-check=coordinator] [role=status]').textContent==='Unconfirmed' && document.querySelector('.diagnostic-check[data-check=runtime] [role=status]').textContent==='Unconfirmed'");
await check("document.querySelector('.diagnostic-check[data-check=coordinator] p').textContent.includes('Last reported contact') && document.querySelector('.machine-diagnostic-details').open && document.activeElement.tagName==='SUMMARY'");
await evaluate("document.querySelector('.machine-diagnostics').scrollIntoView({block:'start'})");
await shot('machine-diagnostics-supervisor-unavailable-mobile');
await click('#machine-refresh');
await check("document.querySelector('.diagnostic-check[data-check=runtime] [role=status]').textContent==='CPU qualification missing or out of date' && document.activeElement.tagName==='SUMMARY'");
await check("document.querySelector('#machine-feedback').textContent===''");
await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
await click('[data-machine=overview]');
console.log('Firefox verified reason-specific machine diagnostics, stale status, recovery, and keyboard focus.');
  await machineCondition('permissions','Local permissions block new jobs');
await machineCondition('unreadable-attempts','Attempt records need attention');
await click('#machine-readiness-action');
await check("document.querySelector('[data-check=journals]').textContent.includes('2 unreadable records') && document.querySelector('[data-check=supervisor]').textContent.includes('Responded')");
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await evaluate("document.querySelector('[data-check=journals]').scrollIntoView({block:'center'})");
await check("document.documentElement.scrollWidth===390");
await shot('machine-unreadable-attempts-mobile');
await evaluate("fetch('/demo/machine-condition',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({condition:'cleanup-pending'})}).then(r=>r.ok)");
await click('#machine-refresh');
await check("document.querySelector('[data-check=journals] [role=status]').textContent==='Cleanup pending'");
await click('[data-machine=overview]');
await machineCondition('reconciling-attempts','Reconciling local attempts');
await click('#machine-readiness-action');
await check("document.querySelector('[data-check=journals]').textContent.includes('1 attempt still needs local cleanup confirmation')");
await evaluate("document.querySelector('[data-check=journals]').scrollIntoView({block:'center'})");
await shot('machine-reconciling-attempts-mobile');
await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
await click('[data-machine=overview]');
await machineCondition('contact-delayed','Waiting for coordinator contact');
  await check("document.querySelector('.machine-stats').textContent.includes('Contact delayed')");
  await machineCondition('waiting-for-report','All worker slots in use');
  await check("document.querySelector('#machine-running-count').textContent === '0' && document.querySelector('.machine-stats').textContent.includes('1 of 1 worker slots in use')");
  await machineCondition('ready','Accepting eligible work');
  await check("document.querySelector('#machine-running-count').textContent === '1' && document.querySelector('.machine-stats').textContent.includes('1 of 2 worker slots in use')");
  await shot('machine-ready-with-active-work');
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await check("document.documentElement.scrollWidth === 390 && document.querySelector('#machine-stop').checkVisibility()");
  await shot('machine-readiness-mobile');
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await evaluate(`(() => {
    const original = window.fetch;
    window.fetch = (path, ...args) => {
      if (path === '/machine/status') {
        window.fetch = original;
        return Promise.resolve(Response.json({error:"Supervisor unavailable"},{status:502}));
      }
      return original(path, ...args);
    };
  })()`);
  await click('#machine-refresh');
  await check("document.querySelector('#machine-readiness-title').textContent === 'Current state unknown' && !document.querySelector('#machine-stop').disabled");
  await check("document.querySelector('#machine-updated').textContent.includes('last verified') && document.querySelector('#machine-coordinator-state').textContent === 'Unconfirmed'");
  await click('#machine-readiness-action');
  await check("document.querySelector('#machine-readiness-title').textContent === 'Accepting eligible work'");
  await evaluate(`(() => {
    const original = window.fetch;
    window.machineTest = {commands:0, fail:{path:'/machine/status', network:true}};
    window.fetch = (path,...args) => {
      if (path === '/machine/control') window.machineTest.commands++;
      const failure = window.machineTest.fail;
      if (path !== failure?.path) return original(path,...args);
      window.machineTest.fail = null;
      return failure.network
        ? Promise.reject(new TypeError('Network error'))
        : Promise.resolve(Response.json({error:'Unlock this machine console.'},{status:401}));
    };
    window.machineTest.restore = () => { window.fetch = original; delete window.machineTest; };
  })()`);
  await click('#machine-refresh');
  await check("document.querySelector('#machine-contact').textContent === 'Console unreachable' && document.querySelector('#machine-feedback').textContent.includes('restart it from the terminal') && !document.querySelector('#machine-stop').disabled");
  await click('#machine-refresh');
  await check("document.querySelector('#machine-contact').textContent === 'Supervisor connected'");
  const machineLocked = "document.querySelector('#machine-unlock').checkVisibility() && !document.querySelector('#machine-workspace').checkVisibility() && document.activeElement.id === 'machine-code'";
  const unlockMachine = async () => {
    await evaluate("document.querySelector('#machine-code').value='synthetic'");
    await click('#machine-login button');
    await check("document.querySelector('#machine-workspace').checkVisibility() && document.activeElement.id === 'machine-title'");
  };
  await evaluate("window.machineTest.fail = {path:'/machine/control'}");
  await click('#machine-stop');
  await check(machineLocked);
  await shot('machine-session-locked');
  await unlockMachine();
  assert.equal(await evaluate("window.machineTest.commands"),1);
  await check("!document.querySelector('#machine-stop').disabled && document.querySelector('#machine-mode').textContent !== 'Stopped'");
  await evaluate("window.machineTest.fail = {path:'/machine/status'}");
  await click('#machine-refresh');
  await check(machineLocked);
  await unlockMachine();
  assert.equal(await evaluate("window.machineTest.commands"),1);
  await evaluate("window.machineTest.restore()");
  console.log('Firefox verified machine-console transport recovery and reauthentication without replaying the stop command.');
  await machineCondition('no-contact','Waiting for coordinator contact');
  await clickText('Pause new jobs','#machine-admission');
  await check("document.querySelector('#machine-mode').textContent==='Paused'");
  await clickText('Drain current work','#machine-admission');
  await check("document.querySelector('#machine-mode').textContent==='Finishing current work'");
await evaluate(`{
  const fetchStatus = window.fetch;
  let held = false;
  window.fetch = async (...args) => {
    if (held || args[0] !== '/machine/status') return fetchStatus(...args);
    held = true;
    const response = await fetchStatus(...args);
    await new Promise(resolve => { window.releaseMachineStatus = resolve; });
    return response;
  };
  window.restoreMachineStatus = () => { window.fetch = fetchStatus; window.releaseMachineStatus(); };
}`);
await clickText('Pause new jobs','#machine-admission');
await check("typeof window.releaseMachineStatus === 'function' && !document.querySelector('#machine-stop').disabled");
  await click('#machine-stop');
  await check("document.querySelector('#machine-mode').textContent==='Stop unconfirmed'");
await evaluate("window.restoreMachineStatus()");
await check("document.querySelector('#machine-mode').textContent==='Stop unconfirmed'");
  await check("document.querySelector('#machine-feedback').textContent.includes('Admission is closed')");
  await check("[...document.querySelectorAll('#machine-admission button')].find(button=>button.textContent==='Resume accepting jobs').disabled");
  await check("document.querySelector('#machine-readiness-detail').textContent.includes('needs stop confirmation')");
  await shot('machine-stop-unconfirmed');
  assert.equal(await evaluate("fetch('/demo/confirm-local-stop',{method:'POST'}).then(response=>response.status)"),200);
  await check("document.querySelector('#machine-mode').textContent==='Stopped'");
  await check("document.querySelector('#machine-stop').disabled");
  await check("![...document.querySelectorAll('#machine-admission button')].find(button=>button.textContent==='Resume accepting jobs').disabled");
await clickText('Resume accepting jobs','#machine-admission');
await check("document.querySelector('#machine-feedback').textContent.includes('recorded the admission change')");
await check("document.querySelector('#machine-mode').textContent!=='Stopped'");
  await click('[data-machine=resources]');
  await clickText('Read NVIDIA device inventory','#machine-data');
  await check("document.querySelector('#machine-data').textContent.includes('24.00 GiB') && document.querySelector('#machine-data').textContent.includes('16.00 GiB')");
  await check("document.querySelector('#machine-data').textContent.includes('CUDA cores') && document.querySelector('#machine-data').textContent.includes('Compute capability') && document.querySelector('#machine-data').textContent.includes('NVIDIA driver Demo driver')");
  await check("document.querySelector('#machine-data').textContent.includes('Offer fits detected capacity') && document.querySelector('#machine-data').textContent.includes('Usable now')");
  await shot('machine-resources');
await evaluate("document.querySelector('#machine-data input[name=cpu_millis]').value = '1000'");
if (!await evaluate("document.querySelector('#machine-data input[name=parallel_workers]').checked")) {
  await click('#machine-data input[name=parallel_workers]');
}
await check("document.querySelector('#machine-data').textContent.includes('2 slots reserve 1 CPU cores')");
await evaluate("(() => {const count=document.querySelector('#machine-data input[name=worker_count]'); count.value='3'; count.dispatchEvent(new Event('input',{bubbles:true}));})()");
await check("!document.querySelector('#machine-data input[name=parallel_workers]').validity.valid");
await evaluate("(() => {const count=document.querySelector('#machine-data input[name=worker_count]'); count.value='2'; count.dispatchEvent(new Event('input',{bubbles:true}));})()");
await evaluate("window.draftField = document.querySelector('#sharing-choices-edit input[name=cpu_millis]'); window.draftField.focus()");
await refreshMachineEditor("status => { status.capacity_check.usable.ram_mib = 1701; }");
await check("document.activeElement === window.draftField && window.draftField.value === '1000' && document.querySelector('#machine-data').textContent.includes('1,701 MiB RAM')");
await click('[data-machine=availability]');
await click('[data-machine=resources]');
await check("document.querySelector('#sharing-choices-edit input[name=cpu_millis]') === window.draftField && window.draftField.value === '1000'");
await refreshMachineEditor("status => { status.policy_sha256 = 'a'.repeat(64); }");
await check("document.querySelector('#sharing-choices-edit button[type=submit]').disabled && document.querySelector('#sharing-choices-edit').textContent.includes('Sharing choices changed while you were editing')");
await refreshMachineEditor();
await check("!document.querySelector('#sharing-choices-edit button[type=submit]').disabled");
await evaluate(`(async () => {
  const headers={"X-Machine-Console":"1","Content-Type":"application/json"};
  const state=await (await fetch("/machine/status",{headers})).json();
  const policy=state.ceiling;
  const selection={
    policy_sha256:state.policy_sha256,
    limits:{...policy.limits,cpu_millis:2000,gpus:0},
    pools:policy.pools,templates:policy.templates,gpu_uuids:[],windows:[0],
    cpu_workers:{count:1,cpu_millis:500,ram_mib:1024,scratch_mib:8},
  };
  const response=await fetch("/machine/control",{method:"POST",headers,body:JSON.stringify({
    op:"save_sharing",update:{expected_revision:state.selection_revision,selection},
  })});
  if (!response.ok) throw Error("Synthetic second editor save failed");
})()`);
await clickText('Save sharing choices','#machine-data');
await check("document.querySelector('#machine-feedback').textContent.includes('settings or administrator limits changed')");
await check("document.querySelector('#sharing-choices-edit input[name=cpu_millis]').value==='1000' && document.querySelector('#sharing-choices-edit input[name=worker_count]').value==='2' && document.querySelector('#sharing-choices-edit button[type=submit]').disabled");
assert.equal(await evaluate("document.activeElement.id"),"machine-feedback");
await evaluate("document.querySelector('#sharing-choices-edit button[type=submit]').scrollIntoView({block:'center'})");
await shot('machine-sharing-conflict');
await clickText('Discard draft','#sharing-choices-edit');
await check("document.activeElement.name === 'cpu_millis' && document.querySelector('#sharing-choices-edit input[name=cpu_millis]').value==='2000' && document.querySelector('#sharing-choices-edit input[name=worker_count]').value==='1'");
await evaluate(`(() => {
  const form = document.querySelector('#machine-data form');
  form.elements.cpu_millis.value='1000';
  form.elements.worker_count.value='2';
  form.elements.worker_count.dispatchEvent(new Event('input',{bubbles:true}));
})()`);
await clickText('Save sharing choices','#machine-data');
await check("document.querySelector('#machine-feedback').textContent.includes('saved for future attempts')");
await navigate('/machine');
await click('[data-machine=resources]');
await check("document.querySelector('#machine-data input[name=parallel_workers]')?.checked && document.querySelector('#machine-data input[name=worker_count]')?.value==='2'");
console.log('Firefox verified local policy drafts across live refreshes and navigation, stale policy protection, explicit discard, and revision-safe saving.');
await evaluate("document.querySelector('#machine-data input[name=worker_count]').closest('fieldset').scrollIntoView({block:'center'})");
await shot('machine-worker-slots');
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  assert.equal(await evaluate("document.documentElement.scrollWidth <= 390"),true);
  await shot('machine-mobile');
await evaluate(`window.machineFreeDiskMiB=24*1024; {
  const original = window.fetch;
  window.fetch = async (path,...args) => {
    const response = await original(path,...args);
    if (path !== '/machine/status' || !response.ok) return response;
    const status = await response.json();
    const floor = 10;
    const minimum = Math.max(floor,status.selection?.minimum_free_disk_gib ?? 0);
    status.disk_minimum_floor_gib = floor;
    status.disk = {minimum_free_gib:minimum,available_mib:window.machineFreeDiskMiB,
      ready:window.machineFreeDiskMiB >= 1024 * minimum};
    status.local_mode = "enabled";
    status.policy.paused = false;
    return Response.json(status);
  };
}`);
await click('#machine-refresh');
await check("document.querySelector('input[name=minimum_free_disk_gib]')?.min === '10'");
await evaluate(`{
  const field = document.querySelector('input[name=minimum_free_disk_gib]');
  field.value = '9';
  if (!field.validity.rangeUnderflow) throw Error('disk floor did not validate');
  field.value = '30';
  field.dispatchEvent(new Event('input',{bubbles:true}));
}`);
await clickText('Save sharing choices','#machine-data');
await check("document.querySelector('#machine-feedback').textContent.includes('saved for future attempts')");
await check("document.querySelector('#machine-readiness-title').textContent === 'Low disk space' && document.querySelector('#machine-readiness-detail').textContent.includes('30 GiB')");
await evaluate("document.querySelector('#machine-readiness-title').scrollIntoView({block:'center'})");
await shot('machine-low-disk');
await evaluate("window.machineFreeDiskMiB=40*1024");
await click('#machine-refresh');
await check("document.querySelector('#machine-readiness-title').textContent !== 'Low disk space' && document.querySelector('input[name=minimum_free_disk_gib]').value === '30'");
console.log("Firefox verified a saved 30 GiB machine disk minimum, low-space guidance and recovery.");
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await navigate('/client/');
  await check("document.querySelector('#client-home').checkVisibility()");
 await check("document.querySelector('#home-ready').textContent !== '…'");
 await shot('client-overview');
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await check("document.querySelector('#home-pickup').checkVisibility() && document.querySelector('#home-pickup-jobs time')?.textContent.includes('Collect by') && document.querySelector('#home-pickup-jobs').textContent.includes('1 output ready') && document.documentElement.scrollWidth <= 390");
await evaluate("document.querySelector('#home-pickup').scrollIntoView({block:'center'})");
await shot('client-pickup-overview-mobile');
await send('browsingContext.activate',{context});
await evaluate("document.querySelector('#home-pickup-jobs button').focus()");
await send('input.performActions',{context,actions:[{type:'key',id:'home-pickup',actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
await check("document.querySelector('#detail .local-task-heading')?.textContent === 'Tasks ready to collect' && document.querySelectorAll('#detail .task-list article').length === 1 && document.activeElement.id === 'detail'");
await click('[data-view=client-home]');
await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
await click('[data-job-filter=ready]');
await check("document.querySelector('#job-history').checkVisibility() && document.querySelector('#jobs-kind').value === 'ready'");
await clickText('Collect outputs','#jobs');
await check("document.querySelector('#detail .local-task-heading')?.textContent === 'Tasks ready to collect'");
 await click('[data-view=client-home]');
 await click('[data-job-filter=""]');
 await check("document.querySelector('#jobs-kind').value === ''");
await click('[data-view=capacity-workspace]');
await check("document.querySelector('#capacity-workspace').checkVisibility() && document.querySelector('#capacity-readiness-title').textContent === 'GPU dispatch unavailable' && document.querySelector('#offer-metrics').textContent.includes('CPU cores reported')");
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await check("document.documentElement.scrollWidth <= 390");
await check("document.querySelector('#capacity-cards').checkVisibility() && !document.querySelector('#capacity').checkVisibility() && document.querySelector('#capacity-cards').textContent.includes('GPU devices')");
await evaluate("document.querySelector('#capacity-readiness').scrollIntoView({block:'start'})");
await shot('client-compute-readiness-mobile');
await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
 await click('[data-view=new-job]');
 await check("document.querySelector('.job-review').checkVisibility()");
await check(`document.querySelector('#catalog option[value="vector-add/1"]').disabled && document.querySelector('#gpu-catalog-note').textContent.includes('qualified NVIDIA sandbox')`);
await evaluate(`{
  const editor=document.querySelector('#job');
  window.cpuDraft=editor.value;
  window.gpuTraffic=[];
  window.beforeGpuCheck=window.fetch;
  window.fetch=(path,...args)=>{if (['/input','/quote','/submit'].includes(path)) window.gpuTraffic.push(path);return beforeGpuCheck(path,...args);};
  const draft=JSON.parse(editor.value);
  draft.resources.gpus=1;
  draft.isolation='runsc-nvidia-v1';
  editor.value=JSON.stringify(draft);
  editor.dispatchEvent(new Event('input'));
}`);
await check("document.querySelector('#submit').disabled && document.querySelector('#estimate').disabled && document.querySelector('#submission-profile-status').textContent.includes('Choose a CPU workload')");
await click('#estimate');
await click('#submit');
assert.equal(await evaluate("gpuTraffic.length"),0);
await evaluate(`{const editor=document.querySelector('#job');editor.value=cpuDraft;editor.dispatchEvent(new Event('input'));window.fetch=beforeGpuCheck;}`);
await check("!document.querySelector('#submit').disabled && !document.querySelector('#estimate').disabled");
 await shot('client-job-builder');
 await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
 await check("!document.querySelector('#client-navigation').checkVisibility() && document.documentElement.scrollWidth <= 390");
 await click('[aria-controls=client-navigation]');
 await check("document.querySelector('#client-navigation').checkVisibility()");
 await click('[data-view=client-home]');
 await check("document.activeElement.id === 'home-title' && !document.querySelector('#client-navigation').checkVisibility()");
 await shot('client-overview-mobile');
 await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await checkAutomation();
  await click('[data-view=job-history]');
  await check("document.querySelector('#jobs tbody button')");
  await click('#jobs tbody button');
  await check("document.querySelector('#detail .job-name-editor summary')?.checkVisibility()");
  await click('#detail .job-name-editor summary');
  await evaluate("{ const input=document.querySelector('#detail .job-name-editor input'); input.value='Weekend text report'; input.form.requestSubmit(); }");
  await check("document.querySelector('#detail h2').textContent === 'Weekend text report' && document.querySelector('#detail .job-name-workload').textContent && document.querySelector('#jobs tbody').textContent.includes('Weekend text report')");
  await click('#detail .job-name-editor summary');
  await check("document.querySelector('#detail .job-name-editor input').value === 'Weekend text report'");
  await evaluate("document.querySelector('#detail .job-name-editor').scrollIntoView({block:'center'})");
  await shot('client-edit-job-name');
  await evaluate("{ const input=document.querySelector('#detail .job-name-editor input'); input.value=''; input.form.requestSubmit(); }");
  await check("document.querySelector('#detail h2').textContent !== 'Weekend text report' && !document.querySelector('#detail .job-name-editor').open");
  await clickText('Duplicate job','#detail');
  await check("document.querySelector('#detail').textContent.includes('Review job copy')");
  await shot('client-job-copy');
  await evaluate(`(() => {
    const original = window.fetch;
    window.copyAttempts = [];
    window.fetch = (path, options) => {
      if (path.startsWith('/job/') && path.endsWith('/copy') && options?.method === 'POST') {
        window.copyAttempts.push(JSON.parse(options.body).request_id);
        if (window.copyAttempts.length === 1) return Promise.reject(new TypeError('Copy request was interrupted'));
        window.fetch = original;
      }
      return original(path, options);
    };
  })()`);
  await clickText('Submit new job','#detail');
  await check("document.querySelector('#detail .job-copy-review').textContent.includes('The pool has no confirmation yet')");
  await clickText('Review retry','#detail');
  await check("[...document.querySelectorAll('#detail .job-copy-review button')].some(b=>b.textContent==='Resend same request')");
  assert.equal(await evaluate("window.copyAttempts.length"),1);
  await clickText('Resend same request','#detail');
  await check("document.querySelector('#message').textContent.includes('New job submitted')");
  assert.equal(await evaluate("window.copyAttempts.length === 2 && window.copyAttempts[0] === window.copyAttempts[1]"),true);
  console.log('Firefox verified lost copy response recovery after reload, and a reviewed retry with the original request ID.');
  await evaluate("{const filter=document.querySelector('#jobs-filter'); filter.value='ed6b44f9'; filter.form.requestSubmit();}");
  await check("document.querySelectorAll('#jobs tbody tr').length === 1 && document.querySelector('#jobs tbody').textContent.includes('ed6b44f9')");
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await send('browsingContext.activate',{context});
await evaluate(`{
  const picker = document.querySelector('#job-reference-file');
  const original = window.fetch;
  window.referenceRequests = [];
  window.fetch = (path,...args) => {
    if (typeof path === "string" && /^\\/(job|result)\\//.test(path)) window.referenceRequests.push(path);
    return original(path,...args);
  };
  picker.click = () => { window.openedReferencePicker = true; };
  window.chooseReference = text => {
    const file = new DataTransfer();
    file.items.add(new File([text],${JSON.stringify(pickupReferenceFile.name)}));
    picker.files = file.files;
    picker.dispatchEvent(new Event("change"));
  };
  window.restoreReferencePicker = () => { delete picker.click; window.fetch = original; };
  document.querySelector('#job-history [data-job-reference-file]').focus();
}`);
await send('input.performActions',{context,actions:[{type:'key',id:'local-job-reference',actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
await check("window.openedReferencePicker === true");
await evaluate("chooseReference('Compute Pool job reference v1\\nhttps://untrusted.example/')");
await check("document.querySelector('#job-file-status').textContent.includes('valid job reference') && document.activeElement.id === 'job-file-status' && referenceRequests.length === 0");
await evaluate("chooseReference('a'.repeat(129))");
await check("document.querySelector('#job-file-status').textContent.includes('valid job reference') && referenceRequests.length === 0");
await evaluate(`chooseReference(${JSON.stringify(pickupReferenceFile.text.replace(pickupReference,'00112233-4455-6677-8899-aabbccddeeff'))})`);
await check("document.querySelector('#job-file-status').textContent.includes('account that submitted it') && !document.querySelector('#detail .task-list')");
await evaluate(`chooseReference(${JSON.stringify(pickupReferenceFile.text)})`);
await check("document.querySelector('#detail .local-task-heading')?.textContent === 'Tasks ready to collect' && document.activeElement.id === 'detail'");
assert.deepEqual(JSON.parse(await evaluate("JSON.stringify(referenceRequests)")),[
  '/job/00112233-4455-6677-8899-aabbccddeeff?ready_only=true',`/job/${pickupReference}?ready_only=true`,
]);
await evaluate("document.querySelector('#detail .task-filters').scrollIntoView({block:'center'})");
await check("document.documentElement.scrollWidth <= 390");
await shot('client-open-job-reference-mobile');
await evaluate("window.restoreReferencePicker()");
  await click('#job-reference summary');
  await evaluate("{const field=document.querySelector('#job-reference-id');field.value='not-a-job';field.form.requestSubmit();}");
  await check("document.querySelector('#job-reference-id').getAttribute('aria-invalid') === 'true' && document.querySelector('#job-reference-status').textContent.includes('full job ID')");
  await evaluate("{const field=document.querySelector('#job-reference-id');field.value='00112233-4455-6677-8899-aabbccddeeff';field.dispatchEvent(new Event('input'));field.form.requestSubmit();}");
  await check("document.querySelector('#job-reference-status').textContent.includes('account that submitted it')");
  await evaluate(`{const field=document.querySelector('#job-reference-id');field.value=${JSON.stringify(pickupReference)};field.dispatchEvent(new Event('input'));}`);
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await check("document.documentElement.scrollWidth <= 390 && document.querySelector('#job-reference-form button').checkVisibility()");
  await evaluate("document.querySelector('#job-reference').scrollIntoView({block:'center'})");
  await shot('client-open-job-by-id-mobile');
  await click('#job-reference-form button');
await check("document.querySelectorAll('#detail .task-list article').length === 4");
await send('browsingContext.activate',{context});
await evaluate("document.querySelector('#detail .task-filters button:nth-child(2)').focus()");
await send('input.performActions',{context,actions:[{type:'key',id:'local-ready-task-filter',actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
await check("document.querySelector('#detail .local-task-heading')?.textContent === 'Tasks ready to collect' && document.querySelectorAll('#detail .task-list article').length === 1 && document.activeElement.getAttribute('aria-pressed') === 'true'");
await check("document.querySelector('#detail .task-list article h3').textContent === 'Task 2' && document.documentElement.scrollWidth <= 390");
await evaluate("document.querySelector('#detail .task-filters').scrollIntoView({block:'start'})");
await shot('client-ready-task-filter-mobile');
await clickText('All tasks','#detail .task-filters');
await check("[...document.querySelectorAll('#detail .task-list article h3')].map(task=>task.textContent).join() === 'Task 1,Task 2,Task 3,Task 4'");
await evaluate(`(async () => {
  const path = "/job/" + ${JSON.stringify(pickupReference)};
  const original = window.fetch;
  const sample = await original(path).then(response => response.json());
  const task = sample.tasks.find(task => task.can_download);
  const expires = Date.now() + 2500;
  window.pickupExpiryChecks = 0;
  window.fetch = (url, ...args) => {
    if (url !== path) return original(url, ...args);
    window.pickupExpiryChecks++;
    const result = structuredClone(sample);
    result.detail.task_states = {accepted:1};
    result.detail.cancellation = {can_request:false};
    result.detail.ready_to_collect = 0;
    result.detail.first_pickup_deadline = null;
    result.tasks = [{...task,state:"accepted",can_download:Date.now() < expires,download_until:new Date(expires).toISOString()}];
    return Promise.resolve(Response.json(result));
  };
  window.restoreExpiryFixture = () => { window.fetch = original; };
})()`);
await clickText('Refresh tasks','#detail');
await check("document.querySelector('#detail .local-job-freshness').textContent.includes('Watching download deadline')");
await evaluate("window.expiringDownload=[...document.querySelectorAll('#detail .task-list button')].find(button=>button.textContent.startsWith('Download result')); expiringDownload.focus()");
await check("pickupExpiryChecks === 2 && document.querySelector('#detail .local-job-freshness').textContent.includes('Automatic updates finished') && expiringDownload.checkVisibility() && expiringDownload.textContent === 'Check for saved copy for task 2' && document.querySelector('#detail .task-list').textContent.includes('The provider pickup window closed') && document.activeElement === expiringDownload");
await evaluate("window.restoreExpiryFixture()");
await clickText('Refresh tasks','#detail');
await check("document.querySelectorAll('#detail .task-list article').length === 4");
await evaluate(`(async () => {
  const path = "/job/" + ${JSON.stringify(pickupReference)};
  const original = window.fetch;
  const sample = await original(path).then(response=>response.json());
  const fixtures = sample.tasks.slice(0,3).map((task,shard) => ({
    ...task,state:"awaiting_delivery",attempt_state:"awaiting_delivery",can_download:true,
    attempt:crypto.randomUUID(),output_sha256:String(shard+1).repeat(64),
    download_until:new Date(Date.now()+3600000).toISOString(),
  }));
  const calls = [];
  const zips = [];
  let collection;
  const local = new Map();
  let failSecond = true;
  let sendFirst;
  const clickDownload = HTMLAnchorElement.prototype.click;
  HTMLAnchorElement.prototype.click = function() {
    if (!this.download.endsWith(".zip")) return clickDownload.call(this);
    zips.push({name:this.download,data:original(this.href).then(response=>response.arrayBuffer())
      .then(buffer => btoa(String.fromCharCode(...new Uint8Array(buffer))))});
  };
  window.batchPickups = {calls,zips,finishFirst:() => sendFirst?.(),firstStarted:() => Boolean(sendFirst)};
  window.fetch = async (url,...args) => {
    if (url === "/result-pickup") {
      if (args[0]?.method !== "POST") return Response.json(collection ?? null);
      collection = {...JSON.parse(args[0].body),exported:false,files:[]};
    }
    if (collection && url === "/result-pickup/"+collection.id+"/exported") {
      collection.exported = true;
      return Response.json({exported:true});
    }
    if (collection && url === "/result-pickup/"+collection.id) {
      collection = null;
      return Response.json({discarded:true});
    }
    if (collection && url.startsWith("/result-pickup/"+collection.id+"/files/")) {
      const saved = local.get(url.split("/").at(-1));
      return new Response(saved.text,{headers:{"x-pool-plaintext-sha256":saved.checksum}});
    }
    if (url === path || url === path+"?ready_only=true" || url === "/result-pickup") {
      const ready = fixtures.filter(task => task.can_download);
      const detail = {...sample.detail,ready_to_collect:ready.length,first_pickup_deadline:ready[0]?.download_until,
        cancellation:{can_request:true,awaiting_provider:0,unconfirmed:0},
        task_states:{awaiting_delivery:ready.length,accepted:fixtures.length-ready.length}};
      return Response.json({detail,tasks:url === path ? fixtures : ready,next_after:null});
    }
    const task = fixtures.find(task => url.startsWith("/result/"+task.output_sha256+"/"+task.attempt+"?"));
    if (!task) return original(url,...args);
    calls.push(task.shard + 1);
    if (task.shard === 0) await new Promise(resolve => {sendFirst = resolve;});
    if (task.shard === 1 && failSecond) {
      failSecond = false;
      return Response.json({code:"result_transfer_interrupted",error:"Connection interrupted. Retry to reuse saved chunks."},{status:502});
    }
    const text = JSON.stringify({result:task.shard+1});
    const hash = await crypto.subtle.digest("SHA-256",new TextEncoder().encode(text));
    const checksum = Array.from(new Uint8Array(hash),value=>value.toString(16).padStart(2,"0")).join("");
    task.state = task.attempt_state = "accepted";
    task.can_download = false;
    local.set(task.attempt,{text,checksum});
    collection.files.push({attempt:task.attempt,task_number:task.shard+1,bytes:new TextEncoder().encode(text).length,
      sha256:checksum,delivery_confirmed:true});
    return new Response(text,{headers:{"x-pool-plaintext-sha256":checksum}});
  };
  window.restoreBatchPickup = () => {window.fetch = original; HTMLAnchorElement.prototype.click = clickDownload;};
})()`);
await clickText('Refresh tasks','#detail');
await clickText('Collect ready outputs','#detail .result-batch');
await check("batchPickups.firstStarted() && document.querySelector('#detail .result-batch-status').textContent.includes('Collecting task 1')");
await clickText('Pause after this file','#detail .result-batch');
await evaluate("batchPickups.finishFirst()");
await check("document.querySelector('#detail .result-batch-status').textContent.includes('Collection paused.') && batchPickups.calls.join() === '1'");
await clickText('Save verified ZIP','#detail .result-batch');
await check("document.querySelector('#detail .result-batch-status').textContent.includes('ZIP sent')");
await clickText('Collect next ZIP','#detail .result-batch');
await check("document.querySelector('#detail .result-batch-errors').textContent.includes('Task 2. Connection interrupted.') && batchPickups.calls.join() === '1,2,3'");
await check("document.querySelector('#detail .result-batch-status').textContent.includes('1 output verified.')");
await evaluate("document.querySelector('#detail .result-batch').scrollIntoView({block:'center'})");
await check("document.documentElement.scrollWidth <= 390");
await shot('client-partial-result-batch-mobile');
await clickText('Save verified ZIP','#detail .result-batch');
await check("document.querySelector('#detail .result-batch-status').textContent.includes('ZIP sent')");
await clickText('Collect next ZIP','#detail .result-batch');
await check("batchPickups.calls.join() === '1,2,3,2' && document.querySelector('#detail .result-batch-status').textContent.includes('1 output verified.') && !document.querySelector('#detail .result-batch-errors').checkVisibility()");
await clickText('Save verified ZIP','#detail .result-batch');
await check("document.querySelector('#detail .result-batch-status').textContent.includes('ZIP sent')");
const zipNames = await evaluate("batchPickups.zips.map(file=>file.name).join(',')");
assert.deepEqual(zipNames.split(',').map(name=>name.match(/task-([1-3])\.zip$/)?.[1]),['1','3','2']);
for (let index=0; index<3; index++) {
  const data = await evaluate(`batchPickups.zips[${index}].data`);
  await fs.writeFile(`${output}/result-batch-${index+1}.zip`,Buffer.from(data,'base64'));
}
await clickText('Discard ZIP','#detail .result-batch');
await check("!document.querySelector('#detail .result-batch').checkVisibility() && document.querySelector('#message').textContent.includes('verified files remain')");
await evaluate("window.restoreBatchPickup()");
await clickText('Refresh tasks','#detail');
await check("document.querySelectorAll('#detail .task-list article').length === 4");
  await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
  await check("document.querySelector('#detail').innerText.includes('Attempt started') && document.querySelector('#detail').innerText.includes('Provider can reconnect until') && document.querySelector('#detail').innerText.includes('1 recovery requeue') && document.querySelector('#detail').innerText.includes('Waiting for stop confirmation')");
  await evaluate("[...document.querySelectorAll('#detail .task-list article')].find(task=>task.innerText.includes('1 recovery requeue')).scrollIntoView({block:'center'})");
  await shot('client-worker-recovery');
  await check("document.querySelector('#detail .attempt-evidence summary')?.textContent.includes('Attempt history')");
  await click('#detail .attempt-evidence summary');
await evaluate(`const attemptButton = [...document.querySelectorAll('.attempt-evidence button')].find(button => button.textContent === 'View attempt 1');
  attemptButton.focus();
  attemptButton.click();`);
await check("document.activeElement.textContent === 'Attempt 1 evidence · page 1'");
await check("['Started','Provider last seen','Reconnect deadline','Measured CPU time','Reserved'].every(label=>document.querySelector('.attempt-evidence-page').innerText.includes(label))");
await check("document.querySelector('.trace-fields dd').textContent.includes('64d7b888')");
await evaluate("document.querySelector('.attempt-transfers summary').click()");
await check("document.querySelector('.attempt-transfers').innerText.includes('Input · Receiver receipt recorded')");
await check(`Date.parse(document.querySelector('.attempt-transfers time').dateTime) ===
  Date.parse(document.querySelector('.attempt-milestones li:nth-child(2) time').dateTime) - 1_000`);
await shot('client-attempt-trace');
await evaluate(`(async () => {
  const realFetch = window.fetch;
  const realSetTimeout = window.setTimeout;
  const realClearTimeout = window.clearTimeout;
  const route = "/job/" + ${JSON.stringify(pickupReference)};
  const payload = await (await realFetch(route)).json();
  window.inspectorEvidence = document.querySelector('.attempt-evidence');
  window.inspectorFocus = document.querySelector('.attempt-evidence-page h4');
  inspectorFocus.focus();
  let next = -1;
  const scheduled = new Map();
  window.inspectorWatch = {
    mode:"normal", reads:0,
    advance() { const [id,step] = scheduled.entries().next().value; scheduled.delete(id); step.run(); },
    delays() { return [...scheduled.values()].map(step => step.delay); },
    restore() { window.fetch=realFetch; window.setTimeout=realSetTimeout; window.clearTimeout=realClearTimeout; }
  };
  window.setTimeout = (fn,delay,...args) => {
    if (!String(fn).includes("refreshJob(inspection)")) return realSetTimeout(fn,delay,...args);
    const id = next--;
    scheduled.set(id,{delay,run:()=>fn(...args)});
    return id;
  };
  window.clearTimeout = id => scheduled.delete(id) || realClearTimeout(id);
  window.fetch = (path,options) => {
    if (path !== route) return realFetch(path,options);
    inspectorWatch.reads++;
    if (inspectorWatch.mode === "offline") return Promise.reject(Error("Demo connection interrupted"));
    const sample = structuredClone(payload);
    if (inspectorWatch.mode === "recovering") {
      sample.tasks[0].attempt_state = "recovering";
      sample.tasks[0].attempt_history.push("00112233-4455-6677-8899-aabbccddeeff");
    }
    return Promise.resolve(Response.json(sample));
  };
})()`);
await clickText('Refresh tasks','#detail');
await check("inspectorWatch.reads === 1 && inspectorWatch.delays()[0] === 15000");
await evaluate("inspectorWatch.mode='recovering';inspectorWatch.advance()");
await check("inspectorWatch.reads === 2 && inspectorEvidence.querySelector('summary').textContent === 'Attempt history (2)' && document.querySelector('.task-list article .badge').textContent.includes('Waiting for provider') && inspectorEvidence.open && document.activeElement === inspectorFocus");
await evaluate("inspectorWatch.mode='offline';inspectorWatch.advance()");
await check("document.querySelector('.local-job-freshness').dataset.stale === 'true' && inspectorWatch.delays()[0] === 30000 && document.activeElement === inspectorFocus");
await evaluate("Object.defineProperty(document,'hidden',{configurable:true,value:true}); document.dispatchEvent(new Event('visibilitychange'));");
assert.equal(await evaluate("inspectorWatch.delays().length"),0);
await evaluate("inspectorWatch.mode='recovering'; delete document.hidden; document.dispatchEvent(new Event('visibilitychange'));");
await check("inspectorWatch.reads === 4 && !document.querySelector('.local-job-freshness').dataset.stale && document.querySelector('.attempt-evidence-page h4') === inspectorFocus && inspectorEvidence.open");
await evaluate("document.querySelector('#detail').scrollIntoView({block:'start'})");
await shot('client-live-inspector-recovered');
await evaluate("inspectorWatch.advance();inspectorWatch.restore()");
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await check("document.documentElement.scrollWidth === document.documentElement.clientWidth");
await evaluate("document.querySelector('.attempt-evidence-page').scrollIntoView({block:'center'})");
await shot('client-attempt-trace-mobile');
await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
await evaluate(`window.traceFetch = window.fetch;
  window.fetch = (path, ...args) => typeof path === 'string' && path.startsWith('/trace/') && path.includes('after=')
    ? Promise.reject(new Error('synthetic peer-trace fetch failure')) : window.traceFetch(path, ...args);`);
await clickText('Next evidence page','#detail');
await check("document.querySelector('.attempt-evidence .attempt-notice').innerText.includes('retry')");
await check("document.querySelector('.attempt-evidence-page h4').textContent.includes('page 1')");
await evaluate("window.fetch = window.traceFetch");
await clickText('Next evidence page','#detail');
await check("document.querySelector('#detail').textContent.includes('Attempt 1 evidence · page 2')");
await evaluate(`window.testDownloads = [];
  const clickDownload = HTMLAnchorElement.prototype.click;
  HTMLAnchorElement.prototype.click = function() {
    if (!this.download) return clickDownload.call(this);
    window.testDownloads.push({name:this.download, text:fetch(this.href).then(response=>response.text())});
  };`);
await evaluate("[...document.querySelectorAll('#detail summary')].find(item=>item.textContent==='View raw evidence').click()");
await check("document.querySelector('#detail pre').textContent.includes('9223372036854775807')");
const evidencePath = '/trace/ca90a522-b280-4dfe-b8d9-9c7690fb6cb9?after=ca90a522-b280-4dfe-b8d9-9c7690fb6cb9';
const evidenceBytes = await evaluate(`fetch(${JSON.stringify(evidencePath)}).then(response=>response.text())`);
await clickText('Download evidence page','#detail');
assert.equal(await evaluate('window.testDownloads.at(-1).text'), evidenceBytes);
await evaluate(`window.resultFetch = window.fetch; window.pickupRefreshes = 0;
  window.failResult = [
    {code:"result_transfer_interrupted",error:"The peer download did not finish. Retry to reuse any saved chunks."},
    {code:"result_confirmation_unverified",error:"The verified file was saved locally. Delivery could not be confirmed. Check the task status before trying again."},
  ];
  window.fetch = (path, ...args) => {
    if (path === "/job/" + ${JSON.stringify(pickupReference)}) {
      return window.resultFetch(path,...args).then(response => { window.pickupRefreshes++; return response; });
    }
    if (typeof path === "string" && path.startsWith("/result/") && window.failResult.length) {
      if (window.failResult.length === 2) {
        return new Promise(resolve => {
          window.releaseTransfer = () => resolve(Response.json(window.failResult.shift(), {status:502}));
        });
      }
      return Promise.resolve(Response.json(window.failResult.shift(), {status:502}));
    }
    return window.resultFetch(path, ...args);
  };
  const pickup = [...document.querySelectorAll('#detail button')].find(item=>item.textContent==='Download result for task 2');
  window.livePickup = pickup;
  pickup.focus(); pickup.click();`);
await check("typeof window.releaseTransfer === 'function' && livePickup.getAttribute('aria-disabled') === 'true'");
await clickText('Refresh tasks','#detail');
await check("pickupRefreshes === 1 && livePickup.isConnected && livePickup.getAttribute('aria-disabled') === 'true' && document.activeElement === livePickup && window.failResult.length === 2");
await evaluate("releaseTransfer()");
await check("document.querySelector('#detail .result-notice').textContent.includes('saved chunks')");
assert.equal(await evaluate("document.activeElement.textContent"), "Resume download for task 2");
await clickText('Refresh tasks','#detail');
await check("pickupRefreshes === 2 && livePickup.isConnected && document.activeElement === livePickup && document.querySelector('#detail .result-notice').textContent.includes('saved chunks')");
assert.equal(await evaluate("document.querySelector('#detail .result-notice').closest('article').textContent.includes('Result verified')"),false);
await shot('client-result-interrupted');
await clickText('Resume download for task 2','#detail');
await check("document.querySelector('#detail .result-notice').textContent.includes('Delivery could not be confirmed')");
assert.equal(await evaluate("window.testDownloads.some(file=>file.name.startsWith('result-task-'))"),false);
assert.equal(await evaluate("document.querySelector('#output').checkVisibility()"),false);
await evaluate(`window.peerPickupPosts = 0;
  window.savedResultGets = 0;
  window.hideSavedCopy = false;
  window.fetch = async (path, ...args) => {
    if (typeof path === "string" && path.startsWith("/result/")) {
      window.peerPickupPosts++;
      const response = await window.resultFetch(path,...args);
      if (response.ok) {
        await response.arrayBuffer();
        throw new TypeError("Synthetic drop after result receipt");
      }
      return response;
    }
    if (path === "/job/" + ${JSON.stringify(pickupReference)} + "/saved-result/2") {
      window.savedResultGets++;
      if (window.hideSavedCopy) return Response.json({
        code:"result_no_saved_copy",error:"There is no verified copy saved by this client for this task."
      },{status:404});
    }
    const response = await window.resultFetch(path,...args);
    if (path !== "/job/" + ${JSON.stringify(pickupReference)} || !response.ok) return response;
    const data = await response.json();
    const task = data.tasks.find(row => row.shard === 1 && row.state === "accepted");
    if (task) {
      task.can_download = false;
      task.download_until = "2020-01-01T00:00:00Z";
    }
    return Response.json(data);
  };`);
await clickText('Download result for task 2','#detail');
await check("document.querySelector('#detail').textContent.includes('Result verified') && livePickup.textContent === 'Check for saved copy for task 2'");
await check("document.querySelector('#detail .result-notice').textContent.includes('response didn’t reach the browser')");
assert.equal(await evaluate("window.testDownloads.some(file=>file.name.startsWith('result-task-'))"),false);
await evaluate(`showJob(${JSON.stringify(pickupReference)})`);
await check("document.querySelector('#detail').textContent.includes('The provider pickup window closed')");
await evaluate("window.hideSavedCopy = true");
await clickText('Check for saved copy for task 2','#detail');
await check("document.querySelector('#detail .result-notice').textContent.includes('no verified copy saved by this client')");
assert.equal(await evaluate("window.peerPickupPosts"),1);
await evaluate("document.querySelector('#detail .result-notice').scrollIntoView({block:'center'})");
await shot('client-saved-output-unavailable');
await evaluate("window.hideSavedCopy = false");
await clickText('Check for saved copy for task 2','#detail');
await check("document.querySelector('#output').checkVisibility()");
await check("document.querySelector('#detail').textContent.includes('Result verified')");
assert.equal(await evaluate("window.peerPickupPosts"),1);
assert.equal(await evaluate("window.savedResultGets"),2);
await evaluate("window.fetch = window.resultFetch");
console.log('Firefox verified the saved copy after a lost response and closed pickup, with no second peer transfer.');
const resultBytes = await evaluate("window.testDownloads.find(file=>file.name==='result-task-2.json').text");
assert.equal(resultBytes, '{"lines":3,"words":12,"input_bytes":83}\n');
assert.equal(await evaluate("document.querySelector('#output code').textContent"),createHash('sha256').update(resultBytes).digest('hex'));
await clickText('Save file again','#output');
assert.equal(await evaluate('window.testDownloads.at(-1).text'),resultBytes);
await evaluate("document.querySelector('#output').scrollIntoView({block:'center'})");
await shot('client-verified-output');
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
assert.equal(await evaluate("document.documentElement.scrollWidth <= 390"),true);
await evaluate("document.querySelector('#output').scrollIntoView({block:'center'})");
await shot('client-verified-output-mobile');
await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
  await clickText('Request cancellation','#detail');
  await check("document.querySelector('#detail').textContent.includes('1 awaiting provider stop confirmation')");
  await check("document.querySelector('#jobs .job-progress').textContent.includes('3 of 4 tasks closed')");
assert.equal(await evaluate("[...document.querySelectorAll('#detail button')].some(button=>button.checkVisibility() && button.textContent==='Request cancellation')"), false);
  assert.equal(await evaluate("document.querySelector('#detail').textContent.includes('Result verified')"), true);
  await evaluate("document.querySelector('#detail .job-stop-status').scrollIntoView({block:'center'})");
  await shot('client-cancellation-awaiting-stop');
  await evaluate("fetch('/demo/unconfirm-stop',{method:'POST'}).then(response=>{if (!response.ok) throw Error('Could not advance demo');})");
  await clickText('Refresh tasks','#detail');
  await check("document.querySelector('#detail').textContent.includes('Stop unconfirmed for 2 attempts.') && !document.querySelector('#detail').textContent.includes('awaiting provider stop confirmation')");
  await check("document.querySelector('#jobs .job-progress').textContent.includes('4 of 4 tasks closed') && !document.querySelector('#jobs .job-progress').textContent.includes('queued')");
  await evaluate("document.querySelector('#detail .job-stop-status').scrollIntoView({block:'center'})");
  await shot('client-cancellation-stop-unconfirmed');
await evaluate(`window.verifiedJobFetch=window.fetch; window.fetch=(path,...args)=>path === "/job/" + ${JSON.stringify(pickupReference)}
  ? Promise.resolve(Response.json({error:"Job access removed"},{status:403})) : window.verifiedJobFetch(path,...args)`);
await clickText('Refresh tasks','#detail');
await check("document.querySelector('#detail').textContent.includes('Job unavailable') && !document.querySelector('#detail .task-list') && !document.querySelector('#output').checkVisibility()");
await evaluate("window.fetch=window.verifiedJobFetch");
  await click('[data-view=batch-workspace]');
  await check("document.querySelector('#batch-example').textContent.includes('request_id')");
const sampleTen = await evaluate(`(async () => {
  const original = URL.createObjectURL;
  const oldClick = HTMLAnchorElement.prototype.click;
  let sample;
  try {
    URL.createObjectURL = blob => { sample = blob.text(); return original.call(URL, blob); };
    HTMLAnchorElement.prototype.click = function() {};
    document.querySelector('#batch-example-ten').click();
    return await sample;
  } finally {
    HTMLAnchorElement.prototype.click = oldClick;
    URL.createObjectURL = original;
  }
})()`);
assert.equal(new Set(JSON.parse(sampleTen).requests.map(job => job.request_id)).size, 10);
await evaluate(String.raw`(() => {
  const picker = document.querySelector('#batch-input-files');
  picker.closest('details').open = true;
  const files = new DataTransfer();
  files.items.add(new File(['one\n'], 'first.txt'));
  files.items.add(new File(['two three\n'], 'second.txt'));
  picker.files = files.files;
})()`);
await click('#batch-input-form button[type=submit]');
await check("document.querySelector('#batch-input-status').textContent === '2 of 2 files registered.'");
assert.equal(await evaluate("document.querySelectorAll('#batch-input-results code').length"), 2);
{
  await evaluate(`window.batchInputFetch = window.fetch;
    window.fetch = (path, options) => path === '/input' && options.body.name === 'second.txt'
      ? Promise.resolve(Response.json({sha256:'invalid-digest'})) : window.batchInputFetch(path, options);`);
  try {
    await click('#batch-input-form button[type=submit]');
    await check("document.querySelector('#batch-input-status').textContent === '1 of 2 files registered.'");
    assert.equal(await evaluate("document.querySelectorAll('#batch-input-results code').length"), 1);
    assert.match(await evaluate("document.querySelector('#batch-input-results').textContent"), /invalid input hash/);
  } finally {
    await evaluate("window.fetch = window.batchInputFetch; delete window.batchInputFetch;");
  }
}
  await check("document.querySelector('a[href=\"/examples/job-batch.schema.json\"]').checkVisibility()");
  assert.equal(await evaluate("(async () => (await (await fetch('/examples/job-batch.schema.json')).json()).properties.requests.maxItems)()"),200);
  await evaluate(`(async () => {
    const example = await (await fetch('/examples/job-batch.json')).json();
    example.requests[0].job.retries = 4;
    example.requests[1].job.pool = 'private-pool';
    Object.assign(example.requests[1].job.quote, {asset:'contribution',cpu_rate:100000,budget:1000000});
    const funded = structuredClone(example.requests[1]);
    funded.request_id = crypto.randomUUID();
    funded.job.pool = 'quiet-cpu';
    funded.job.quote.budget = 25000000;
    const matching = structuredClone(example.requests[0]);
    matching.request_id = crypto.randomUUID();
    matching.job.retries = 0;
    example.requests.push(funded, matching);
    const files = new DataTransfer();
    files.items.add(new File([JSON.stringify(example)], 'partial-batch.json'));
    const picker = document.querySelector('#batch-file');
    picker.files = files.files;
    picker.dispatchEvent(new Event('input'));
  })()`);
  await check("document.querySelector('#batch-invalid')?.checkVisibility() && document.querySelector('#batch-invalid-rows').textContent.includes('retries must be between 0 and 3') && document.querySelector('#batch-submit').textContent === 'Submit 3 valid requests'");
  await check("document.querySelector('#batch-pool-fit').textContent.includes('matched 1 of 3 definitions') && document.querySelector('#batch-warning-rows').textContent.includes('No recent provider report')");
  await check("document.querySelector('#batch-warnings').checkVisibility() && document.querySelector('#batch-warning-rows').textContent.includes('private-pool') && document.querySelector('#batch-warning-rows').textContent.includes('job.quote.budget to at least 18200000') && document.querySelector('#batch-funding-checks').textContent.includes('11 credits available · 7.2 credits short')");
  await click('#batch-view-balances');
await check("document.querySelector('#account-usage').checkVisibility() && document.querySelector('#balances-freshness').textContent.startsWith('Checked ') && document.querySelector('.credit-activity summary')?.checkVisibility()");
await click('.credit-activity summary');
await check("[...document.querySelectorAll('.credit-activity dd')].map(item=>item.textContent).join('|') === '0 credits|15 credits|1.25 credits|1.75 credits|14.5 credits'");
await check("document.querySelector('#spending-allowances').textContent.includes('14.375 credits') && document.querySelector('#spending-allowances').textContent.includes('69.375 credits') && document.querySelector('#spending-allowances').textContent.includes('75 USD')");
await evaluate(`{
  const live = window.fetch;
  window.fetch = (...args) => {
    if (String(args[0]) !== "/balances") return live(...args);
    window.fetch = live;
    return Promise.resolve(Response.json({error:"Demo retry"},{status:503}));
  };
}`);
await click('#balances-refresh');
await check("document.querySelector('#balances-freshness').textContent.startsWith('Could not refresh') && document.querySelector('#spending-allowances').textContent.includes('14.375 credits')");
await click('#balances-refresh');
await check("document.querySelector('#balances-freshness').textContent.startsWith('Checked ') && document.querySelector('#spending-periods').textContent.includes('each UTC period')");
await check("document.querySelector('.credit-activity')?.open");
await click('.credit-activity summary');
await shot('client-spending-allowances');
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
assert.equal(await evaluate("[...document.querySelectorAll('#balances,#spending-allowances')].every(region=>region.scrollWidth===region.clientWidth) && document.documentElement.scrollWidth===390"),true);
await evaluate("document.querySelector('#spending-allowances').scrollIntoView({block:'center'})");
await shot('client-spending-allowances-mobile');
assert.equal(await evaluate("document.querySelector('#usage').scrollWidth === document.querySelector('#usage').clientWidth"),true);
await evaluate("document.querySelector('#usage').scrollIntoView({block:'center'})");
await shot('client-usage-statement-mobile');
await check("document.querySelector('#usage-statement-status').textContent.startsWith('Checked ') && ['0.125 credits charged','0.1 USD earned','Funds reserved','Hold released','Own machines'].every(text=>document.querySelector('#usage').textContent.includes(text))");
await click('#usage tbody tr:nth-child(3) button');
await check("document.querySelector('#usage-breakdown').textContent.includes('Currently reserved') && !document.querySelector('#usage-breakdown').textContent.includes('Final charge')");
await click('#usage tbody tr:nth-child(4) button');
await check("document.querySelector('#usage-breakdown').textContent.includes('Hold released') && document.querySelector('#usage-breakdown').textContent.includes('0.8 credits')");
await click('#usage tbody tr:nth-child(2) button');
await check("document.querySelector('#usage-breakdown').textContent.includes('Provider payable (USD)') && [...document.querySelectorAll('#usage-detail-actions > button')].every(button=>button.textContent !== 'View job')");
await click('#close-usage-detail');
assert.equal(await evaluate("document.activeElement === document.querySelector('#usage tbody tr:nth-child(2) button')"),true);
await click('#usage tbody tr:nth-child(5) button');
await check("['GPU ran out of memory on a 16 GiB GPU','retry deadline','No covered telemetry','Overflow attempt charge','No charge'].every(text=>document.querySelector('#usage-breakdown').textContent.includes(text))");
await evaluate("document.querySelector('#usage-detail').scrollIntoView({block:'start'})");
await shot('client-gpu-memory-overflow');
await click('#usage tbody tr:first-child button');
await check("document.activeElement.id === 'usage-detail-title' && ['2.5 s','0.05 credits','0.675 credits'].every(text=>document.querySelector('#usage-breakdown').textContent.includes(text))");
await check("['cpu-v2','Fraction from earlier jobs','Fraction carried forward','0.5 microcredits'].every(text=>document.querySelector('#usage-breakdown').textContent.includes(text))");
await check("['CPU quota used (estimate)','50%','From start to output availability'].every(text=>document.querySelector('#usage-breakdown').textContent.includes(text))");
await evaluate("document.querySelector('#usage-detail').scrollIntoView({block:'start'})");
await shot('client-cpu-quota-usage');
await shot('client-usage-settlement-mobile');
await click('#usage-detail-actions summary');
await click('#usage-detail-actions .attempt-evidence > button');
await check("document.querySelector('#usage-detail-actions .attempt-evidence-page')?.textContent.includes('0.125 credits')");
await check(`document.querySelector('#usage-detail-actions [data-milestone="result.received"] small')?.textContent === '7.5 s after availability'`);
await evaluate("document.querySelector('#usage-detail-actions .attempt-milestones').scrollIntoView({block:'center'})");
await shot('client-attempt-activity-mobile');
await click('#usage-detail-actions > button');
await check("document.querySelector('#job-history').checkVisibility() && document.querySelector('#jobs-inspector .record-id')?.textContent === 'ed6b44f9-8217-44a2-acf1-f1259a75c1b2'");
  await clickText("View job usage","#detail");
  await check("document.querySelector('#usage-statement [name=job]')?.value === 'ed6b44f9-8217-44a2-acf1-f1259a75c1b2' && document.querySelectorAll('#usage tbody tr').length === 4");
  await checkUsageFilters("#usage-statement","#usage","client-usage-search-mobile");
  console.log("Firefox verified usage searches by job name and ID, all-page CSV exports, limit recovery, date validation and narrow layouts.");
await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
  await click('[data-view=batch-workspace]');
  await check("document.querySelector('#batch-warning-rows').checkVisibility() && document.querySelector('#batch-file').files[0].name === 'partial-batch.json'");
  await evaluate("document.querySelector('#batch-form').scrollIntoView({block:'center'})");
  await shot('client-batch-preflight');
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await evaluate("document.querySelector('#batch-summary').scrollIntoView({block:'center'})");
  assert.equal(await evaluate("document.documentElement.scrollWidth <= 390"),true);
  assert.equal(await evaluate("document.querySelector('#batch-invalid-rows').scrollWidth === document.querySelector('#batch-invalid-rows').clientWidth"),true);
  await shot('client-batch-preflight-mobile');
  await evaluate("document.querySelector('#batch-warnings').scrollIntoView({block:'center'})");
  await shot('client-batch-account-checks-mobile');
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await evaluate(`{
    const liveFetch = window.fetch;
    window.fetch = async (path, ...args) => {
      if (path !== '/review-batch') return liveFetch(path, ...args);
      window.fetch = liveFetch;
      const report = await (await liveFetch(path, ...args)).json();
      report.pool_fit = null;
      report.warnings = report.warnings.filter(row => row.code !== 'pool_fit');
      return Response.json(report);
    };
    document.querySelector('#batch-file').dispatchEvent(new Event('input'));
  }`);
  await check("document.querySelector('#batch-pool-fit')?.textContent.includes('compatibility check unavailable') && !document.querySelector('#batch-submit').disabled");
  await evaluate(`(async () => {
    const batch = await (await fetch('/examples/job-batch.json')).json();
    batch.requests = Array.from({ length: 3 }, () => structuredClone(batch.requests[0]));
    for (const entry of batch.requests) {
      entry.request_id = crypto.randomUUID();
      Object.assign(entry.job.quote, {asset: 'purchased-usd', cpu_rate: 60000, budget: 25000000});
    }
    batch.requests[2].timing = { kind: 'cron', expression: '0 9 * * *', timezone: 'America/Vancouver' };
    const files = new DataTransfer();
    files.items.add(new File([JSON.stringify(batch)], 'shared-allowance.json'));
    const picker = document.querySelector('#batch-file');
    picker.files = files.files;
    picker.dispatchEvent(new Event('input'));
  })()`);
  await check("document.querySelector('#batch-funding-checks')?.textContent.includes('2 first attempts may need 21.84 USD together.') && !document.querySelector('#batch-submit').disabled");
  assert.deepEqual(JSON.parse(await evaluate("JSON.stringify([...document.querySelectorAll('#batch-funding-checks .quote-funding-warning strong')].map(el => el.textContent))")), ["Daily allowance"]);
  await check("document.querySelector('#batch-funding-checks').textContent.includes('25 USD available') && document.querySelector('#batch-funding-checks').textContent.includes('75 USD left') && document.querySelector('#batch-funding-checks').textContent.includes('3.84 USD short') && document.querySelector('#batch-funding-checks').textContent.includes('Allowances checked')");
  await evaluate("document.querySelector('#batch-spending-check').scrollIntoView({block:'center'})");
  await shot('client-batch-spending-check');
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await evaluate("document.querySelector('#batch-spending-check').scrollIntoView({block:'center'})");
  assert.equal(await evaluate("document.documentElement.scrollWidth"), 390);
  await shot('client-batch-spending-check-mobile');
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await evaluate(`{
    const liveFetch = window.fetch;
    window.fetch = async (path, ...args) => {
      if (path !== '/review-batch') return liveFetch(path, ...args);
      window.fetch = liveFetch;
      const report = await (await liveFetch(path, ...args)).json();
      for (const row of report.funding) row.spending_allowances = null;
      return Response.json(report);
    };
    document.querySelector('#batch-file').dispatchEvent(new Event('input'));
  }`);
  await check("document.querySelector('#batch-funding-checks')?.textContent.includes('Daily allowance · Could not check') && document.querySelector('#batch-funding-checks').textContent.includes('Monthly allowance · Could not check') && document.querySelector('#batch-funding-checks').textContent.includes('25 USD available')");
  await evaluate(`(() => {
    const original = window.fetch;
    window.reviewedBatch = {};
    window.fetch = async (path, options) => {
      if (path === '/review-batch' || path === '/submit-batch') {
        window.reviewedBatch[path] = {body: await options.body.text(), type: options.headers["content-type"]};
        if (path === '/submit-batch') window.fetch = original;
      }
      return original.call(window, path, options);
    };
  })()`);
  await evaluate("(async () => { const example=await (await fetch('/examples/job-batch.json')).text(); const chosen=new DataTransfer(); chosen.items.add(new File([example],'batch.json')); const picker=document.querySelector('#batch-file'); picker.files=chosen.files; picker.dispatchEvent(new Event('input')); })()");
  await check("document.querySelector('#batch-summary').textContent.includes('2 requests')");
  await click('#batch-submit');
  await check("document.querySelector('#message').textContent.includes('2 of 2 accepted')");
  await check("window.reviewedBatch['/review-batch'].type === 'application/json' && window.reviewedBatch['/submit-batch'].body === window.reviewedBatch['/review-batch'].body && window.reviewedBatch['/review-batch'].body.includes(String.fromCharCode(10))");
  await shot('client-batch');
await evaluate(`(async()=>{
 const example = await (await fetch('/examples/job-batch.json')).json();
 const files = new DataTransfer();
  example.requests = Array.from({length:10}, (_,index) => ({...example.requests[0], request_id:crypto.randomUUID(), label:index === 2 ? 'Baseline <b>v1</b>' : 'Input group ' + String(index + 1).padStart(2,'0')}));
 files.items.add(new File([JSON.stringify(example)], '10-demo-jobs.json'));
 const picker = document.querySelector('#batch-file');
 picker.files = files.files;
 picker.dispatchEvent(new Event('input'));
})()`);
await check("document.querySelector('#batch-summary').textContent.includes('10 requests')");
await check("document.querySelector('#batch-request-names-summary')?.textContent === '10 named requests'");
await click('#batch-request-names-summary');
await check("document.querySelector('#batch-request-names-list').textContent.includes('Baseline <b>v1</b>') && !document.querySelector('#batch-request-names-list b')");
await evaluate("document.querySelector('#batch-request-names').scrollIntoView({block:'center'})");
await shot('client-named-batch-review');
await click('#batch-submit');
await check("document.querySelector('#message').textContent.includes('10 of 10 accepted')");
await click('#batch-track-jobs');
await check("document.querySelector('[data-batch-state=queued] strong').textContent === '10'");
await evaluate("fetch('/demo/seed-batch-progress', {method:'POST'}).then(response => response.ok)");
const trackedBatch = await evaluate("fetch('/latest-batch').then(response => response.json()).then(receipt => receipt.id)");
const blockedJob = await evaluate("fetch('/latest-batch').then(response => response.json()).then(receipt => receipt.records[2].result.job)");
const blockedDeadline = await evaluate(`fetch('/job/'+${JSON.stringify(blockedJob)}).then(response=>response.json()).then(job=>job.tasks[0].start_deadline)`);
assert.ok(Date.parse(blockedDeadline) > Date.now());
await evaluate("document.querySelector('#batch-progress-rows tbody button').focus()");
await click('#batch-progress-refresh');
await check("document.querySelector('[data-batch-state=running] strong').textContent === '2'");
assert.equal(await evaluate("document.activeElement === document.querySelector('#batch-progress-rows tbody button')"), true);
assert.deepEqual(JSON.parse(await evaluate("JSON.stringify([...document.querySelectorAll('[data-batch-state] strong')].map(node=>node.textContent))")),["5","2","2","2"]);
await shot('client-10-job-progress');
await check("document.querySelector('#batch-progress-rows').textContent.includes('Input group 08')");
await evaluate("{ const input=document.querySelector('#batch-progress-search'); input.focus(); input.value='input group 08'; input.dispatchEvent(new Event('input')); }");
await check("document.querySelectorAll('#batch-progress-rows tbody tr').length === 1 && document.querySelector('#batch-progress-rows tbody tr').textContent.includes('Input group 08')");
await click('#batch-progress-clear');
await evaluate("document.querySelector('[data-batch-state=running]').focus()");
assert.equal(await evaluate("document.querySelectorAll('.batch-states button[tabindex=\"0\"]').length"),1);
await pressKey("\uE011");
await check("document.activeElement.dataset.batchState === 'queued'");
await pressKey("\uE012");
await check("document.activeElement.dataset.batchState === 'pickup'");
await pressKey("\uE007");
await check("document.activeElement.getAttribute('aria-pressed') === 'true'");
await pressKey("\uE007");
await check("document.activeElement.getAttribute('aria-pressed') === 'false' && document.querySelectorAll('#batch-progress-rows tbody tr').length === 10");
await pressKey("\uE013");
await check("document.activeElement.dataset.batchState === 'attention'");
await pressKey("\uE010");
await check("document.activeElement.dataset.batchState === 'pickup'");
await pressKey("\uE015");
await check("document.activeElement.dataset.batchState === 'queued'");
await pressKey("\uE014");
await check("document.activeElement.dataset.batchState === 'running'");
await pressKey("\uE014");
await check("document.activeElement.dataset.batchState === 'attention' && document.activeElement.getAttribute('aria-pressed') === 'false'");
await pressKey(" ");
await check("document.activeElement.dataset.batchState === 'attention' && document.activeElement.getAttribute('aria-pressed') === 'true'");
await check("document.querySelector('#batch-progress-rows').textContent.includes('Last dispatch finding: The available balance')");
await check("document.querySelector('#batch-progress-rows').textContent.includes('Required reservation 12.5 USD · Available balance 4.25 USD')");
assert.equal(await evaluate("document.querySelectorAll('#batch-progress-rows tbody tr').length"),2);
await evaluate(`(async () => {
  const receipt = await (await fetch('/latest-batch')).json();
  const search = document.querySelector('#batch-progress-search');
  search.value = receipt.records[2].request_id;
  search.dispatchEvent(new Event('input'));
})()`);
assert.equal(await evaluate("document.querySelectorAll('#batch-progress-rows tbody tr').length"),1);
await click('#batch-progress-rows tbody button');
await check("document.querySelector('#batch-job-inspector .queue-finding')?.textContent.includes('Last dispatch finding')");
await check("document.querySelector('#batch-job-inspector .queue-finding')?.textContent.includes('Observed')");
await runtimeQueueNotice(`/job/${blockedJob}`, '#batch-job-inspector', 'client-owned-runtime-queue');
await check(`document.querySelector('#batch-job-inspector .queue-deadline')?.dateTime === ${JSON.stringify(blockedDeadline)}`);
await check("document.querySelector('#batch-job-inspector .task-list')?.textContent.includes('Start by')");
assert.deepEqual(JSON.parse(await evaluate("JSON.stringify([...document.querySelectorAll('#batch-job-inspector .queue-funding dd')].map(node=>node.textContent))")),["12.5 USD","4.25 USD"]);
assert.equal(await evaluate("document.querySelector('#batch-job-inspector .queue-finding button').textContent"), "View balances");
await evaluate("document.querySelector('#batch-job-inspector .queue-finding').scrollIntoView({block:'center'})");
await shot('client-batch-dispatch-finding');
const setBlockedFinding = async finding => assert.equal(await evaluate(`
  fetch('/demo/blocked-batch-job', {method:'POST', headers:{'content-type':'application/json'},
    body:JSON.stringify({job:${JSON.stringify(blockedJob)},finding:${JSON.stringify(finding)}})}).then(response=>response.ok)
`), true);
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await click('#batch-job-inspector .queue-finding button');
await check("document.querySelector('#queue-return button')?.textContent === 'Back to job in batch' && document.activeElement.id === 'usage-title'");
await check(`document.querySelector('#queue-return code')?.textContent === ${JSON.stringify(blockedJob.slice(0,8))}`);
await shot('client-queue-return-mobile');
await setBlockedFinding("capacity");
await evaluate("document.querySelector('#queue-return button').focus()");
await send('input.performActions',{context,actions:[{type:'key',id:'batch-queue-return',
  actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
await check("document.querySelector('#batch-job-inspector .queue-finding button')?.textContent === 'Find compute' && document.activeElement.id === 'detail'");
assert.equal(await evaluate("document.querySelectorAll('#batch-progress-rows tbody tr').length"),1);
await click('#batch-job-inspector .queue-finding button');
await check("document.querySelector('#capacity-workspace #queue-return button')?.checkVisibility() && document.activeElement.id === 'capacity-title'");
await setBlockedFinding("funds");
await click('#queue-return button');
await check("document.querySelector('#batch-job-inspector .queue-finding button')?.textContent === 'View balances' && !document.querySelector('#queue-return')");
await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
await click('#batch-job-close');
await click('#batch-progress-clear');
await click('[data-batch-state=pickup]');
await check("document.querySelector('#batch-progress-rows').textContent.includes('Collect by') && document.querySelector('#batch-progress-rows .badge').textContent === 'Ready to collect'");
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await evaluate("document.querySelector('#batch-progress').scrollIntoView({block:'start'})");
assert.equal(await evaluate("document.documentElement.scrollWidth"),390);
await shot('client-batch-progress-mobile');
await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
await click('#batch-progress-rows tbody button');
await check("document.querySelector('#batch-job-inspector #detail').textContent.includes('Download by')");
await evaluate(`(() => {
  const original = window.fetch;
  window.fetch = (path, ...args) => {
    if (path.startsWith('/result/')) {
      window.fetch = original;
      return Promise.resolve(Response.json({code:"result_transfer_interrupted", error:"Transfer interrupted. Saved chunks can be reused."}, {status:502}));
    }
    return original(path, ...args);
  };
})()`);
await clickText('Download result for task 1','#batch-job-inspector');
await check("document.querySelector('#batch-job-inspector .result-notice').textContent.includes('Saved chunks')");
await clickText('Resume download for task 1','#batch-job-inspector');
await check("document.querySelector('#batch-job-inspector #output').checkVisibility() && document.querySelector('[data-batch-state=pickup] strong').textContent === '1'");
assert.equal(await evaluate("window.testDownloads.at(-1).text"),resultBytes);
assert.match(await evaluate("window.testDownloads.at(-1).name"), /^result-[0-9a-f-]{36}-task-1\.json$/);
await click('#batch-job-close');
await check("document.querySelector('#batch-job-inspector').hidden");
await navigate('/client/');
await click('[data-view=batch-workspace]');
await check("document.querySelector('#batch-progress-page').textContent.includes('of 10 jobs') && document.querySelector('[data-batch-state=pickup] strong').textContent === '1'");
await click('[data-view=job-history]');
await check("document.querySelector('#jobs tbody button')?.checkVisibility()");
await evaluate(`(() => {
  const button = document.querySelector('#jobs tbody button');
  button.focus();
  const original = window.fetch;
  window.fetch = async (...args) => {
    const response = await original(...args);
    if (args[0] !== '/job-progress') return response;
    window.fetch = original;
    const rows = await response.json();
    const first = JSON.parse(args[1].body).jobs[0];
    Object.assign(rows.find(row => row.job === first), {task_states:{awaiting_delivery: 1},ready_to_collect:0});
    return Response.json(rows);
  };
})()`);
await sleep(15000);
await check("document.querySelector('#jobs tbody tr').textContent.includes('1 with pickup unavailable')");
assert.equal(await evaluate("document.activeElement === document.querySelector('#jobs tbody button')"), true);
await click(`#jobs button[aria-label="View job ${blockedJob}"]`);
await check("document.querySelector('#jobs-inspector .queue-finding button')?.textContent === 'View balances'");
await click('#jobs-inspector .queue-finding button');
await check("document.querySelector('#queue-return button')?.textContent === 'Back to job'");
await click('#queue-return button');
await check(`document.querySelector('#jobs-inspector .record-id')?.textContent === ${JSON.stringify(blockedJob)} && document.activeElement.id === 'detail'`);
await click('[data-view=batch-workspace]');
  await evaluate(`(async()=>{
    const example=await (await fetch("/examples/job-batch.json")).json();
    example.requests=Array.from({length:200},()=>({...example.requests[0],request_id:crypto.randomUUID()}));
    const selected=new DataTransfer();
    selected.items.add(new File([JSON.stringify(example)],"200-demo-jobs.json"));
    const picker=document.querySelector("#batch-file");
    picker.files=selected.files;
    picker.dispatchEvent(new Event("input"));
  })()`);
  await check("document.querySelector('#batch-summary').textContent.includes('200 requests')");
  await click('#batch-submit');
  await check("document.querySelector('#message').textContent.includes('200 of 200 accepted')");
  await check("document.querySelector('#batch-progress-page').textContent.includes('of 200 jobs') && document.querySelector('[data-batch-state=queued] strong').textContent === '200'");
  await check("document.querySelector('#batch-download').checkVisibility() && document.querySelector('#batch-page-summary').textContent.includes('of 200 records')");
  await shot('client-batch-200');
  await click('#batch-receipt-link');
  await shot('client-batch-receipt');
  await click('#batch-next');
  await check("document.querySelector('#batch-page-summary').textContent.startsWith('Showing 26')");
  await evaluate("const filter=document.querySelector('#batch-status-filter'); filter.value='not_confirmed'; filter.dispatchEvent(new Event('input'))");
  await check("document.querySelector('#batch-page-summary').textContent.includes('No requests match')");

  await evaluate(`(async () => {
    await fetch('/demo/lose-batch-confirmation', {method:'POST'});
    const batch = await (await fetch('/examples/job-batch.json')).json();
    batch.requests = Array.from({length:7}, () => ({...structuredClone(batch.requests[0]), request_id:crypto.randomUUID()}));
    batch.requests[2].job.retries = 4;
    batch.requests[3].timing = {kind:'cron', expression:'0 9 * * *', timezone:'America/Vancouver'};
  batch.requests[4].label = 'Runtime denied example';
    batch.requests[5].label = 'ID conflict example';
    batch.requests[6].label = 'Withdrawn example';
    const files = new DataTransfer();
    files.items.add(new File([JSON.stringify(batch)], 'interrupted-batch.json'));
    const picker = document.querySelector('#batch-file');
    picker.files = files.files;
    picker.dispatchEvent(new Event('input'));
  })()`);
await check("document.querySelector('#batch-submit').textContent === 'Submit 6 valid requests'");
  await evaluate("document.querySelector('#batch-name').value = 'Vancouver · evening'");
  await click('#batch-submit');
await check("document.querySelector('#batch-receipt-summary').textContent === '1 of 7 accepted · 2 unconfirmed · 1 rejected · 1 ID conflict · 1 withdrawn · 1 needs changes'");
  const beforeRecovery = JSON.parse(await evaluate("fetch('/latest-batch').then(r=>r.text())"));
  assert.equal(beforeRecovery.name, 'Vancouver · evening');
  await evaluate(`(async () => {
    const batch = await (await fetch('/examples/job-batch.json')).json();
    batch.requests.forEach(row => row.request_id = crypto.randomUUID());
    const files = new DataTransfer();
    files.items.add(new File([JSON.stringify(batch)], 'Morning run.json'));
    const picker = document.querySelector('#batch-file');
    picker.files = files.files;
    picker.dispatchEvent(new Event('input'));
  })()`);
  await check("document.querySelector('#batch-name').value === 'Morning run' && !document.querySelector('#batch-submit').disabled");
  await evaluate(`(() => {
    const live = window.fetch;
    window.batchReceiptPaths = [];
    window.fetch = async (path, options) => {
      if (path === '/submit-batch') {
        window.morningReceiptId = options.headers['x-batch-receipt-id'];
        const result = await live(path, options);
        if (!result.ok) throw Error('Fixture did not accept the upload');
        throw new TypeError('New batch response was lost');
      }
      if (path === '/latest-batch' || path === '/batch-receipts/' + window.morningReceiptId) {
        window.batchReceiptPaths.push(path);
        if (window.batchReceiptPaths.length === 1) {
          return live('/batch-receipts/${beforeRecovery.id}', options);
        }
      }
      return live(path, options);
    };
    window.restoreBatchFetch = () => { window.fetch = live; };
  })()`);
  await click('#batch-submit');
  await check("document.activeElement.id === 'batch-restore-status' && document.querySelector('#batch-restore-status').textContent.includes('receipt below is from an earlier batch') && document.querySelector('#batch-receipt-name').textContent.includes('Vancouver') && document.querySelector('#batch-reconcile').disabled && document.querySelector('#batch-submit').disabled");
  const morningReceiptId = await evaluate("window.morningReceiptId");
  assert.match(morningReceiptId,/^[a-f0-9-]{36}$/);
  await shot('client-batch-receipt-mismatch');
  await click('#batch-restore-retry');
  await check("document.querySelector('#batch-receipt-name').textContent.includes('Morning run') && document.querySelector('#batch-receipt-summary').textContent === '2 of 2 accepted'");
  assert.equal(await evaluate("window.batchReceiptPaths.length === 2 && window.batchReceiptPaths.every(path => path === '/batch-receipts/' + window.morningReceiptId)"), true);
  await evaluate("window.restoreBatchFetch()");
  const latestBeforeRecovery = JSON.parse(await evaluate("fetch('/latest-batch').then(r=>r.text())"));
  assert.equal(latestBeforeRecovery.id, morningReceiptId);
  await send('browsingContext.reload',{context,wait:'complete'});
  await evaluate(`{
    const live = window.fetch;
    window.fetch = async (path, ...args) => {
      if (path !== '/latest-batch') return live(path, ...args);
      window.fetch = live;
      return Response.json({error:"Pool unavailable"}, {status:503});
    };
  }`);
  await click('[data-view=batch-workspace]');
  await check("document.querySelector('#batch-restore-status').textContent.includes('Could not load a saved batch receipt') && document.querySelector('#batch-restore-retry').checkVisibility() && document.querySelector('#batch-receipt').hidden");
  await shot('client-batch-receipt-unavailable');
  await click('#batch-restore-retry');
  await check("document.querySelector('#batch-receipt-name').textContent.includes('Morning run')");
  await click('#batch-history-toggle');
  await check("document.querySelector('#batch-history-rows').textContent.includes('Morning run') && document.querySelector('#batch-history-rows').textContent.includes('Vancouver · evening')");
  await evaluate("document.querySelector('#batch-history').scrollIntoView({block:'center'})");
  await shot('client-batch-history');
  await evaluate("{ const field=document.querySelector('#batch-history-search'); field.value='no matching batch'; field.dispatchEvent(new Event('input', {bubbles:true})); }");
  await check("document.querySelector('#batch-history-rows').textContent.includes('No batches match these filters')");
  await evaluate(`{ const field=document.querySelector('#batch-history-search'); field.value=${JSON.stringify(beforeRecovery.records[0].result.job)}; field.dispatchEvent(new Event('input', {bubbles:true})); }`);
  await check("document.querySelectorAll('#batch-history-rows tbody tr').length === 1 && document.querySelector('#batch-history-rows').textContent.includes('Vancouver · evening')");
  await evaluate("{ const status=document.querySelector('#batch-history-status'); status.value='unconfirmed'; status.dispatchEvent(new Event('change', {bubbles:true})); }");
  await check("document.querySelector('#batch-history-rows tbody tr')?.textContent.includes('2 unconfirmed')");
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await evaluate("document.querySelector('#batch-history').scrollIntoView({block:'center'})");
  assert.equal(await evaluate("document.querySelector('#batch-history-rows').scrollWidth === document.querySelector('#batch-history-rows').clientWidth"),true);
  await shot('client-batch-history-mobile');
  await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
  await click('#batch-history-rows tbody button');
  await check("document.activeElement === document.querySelector('#batch-receipt-title') && document.querySelector('#batch-receipt-name').textContent.includes('Vancouver · evening')");
  await check("document.querySelector('#batch-reconcile').textContent === 'Retry 2 unconfirmed' && !document.querySelector('#batch-reconcile').disabled && document.querySelector('#batch-file').files.length === 0");
  await evaluate("document.querySelector('#batch-recovery').scrollIntoView({block:'center'})");
  await shot('client-batch-recovery');
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await evaluate("document.querySelector('#batch-recovery').scrollIntoView({block:'center'})");
  assert.equal(await evaluate("document.documentElement.scrollWidth"),390);
  assert.equal(await evaluate("document.querySelector('#batch-result').scrollWidth === document.querySelector('#batch-result').clientWidth"),true);
  await shot('client-batch-recovery-mobile');
  await evaluate("document.querySelector('#batch-reconcile').focus()");
  await send('input.performActions',{context,actions:[{type:'key',id:'keyboard',actions:[
    {type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}
  ]}]});
await check("document.querySelector('#batch-receipt-summary').textContent === '3 of 7 accepted · 1 rejected · 1 ID conflict · 1 withdrawn · 1 needs changes' && document.querySelector('#batch-recovery').hidden");
  const afterRecovery = JSON.parse(await evaluate(`fetch('/batch-receipts/${beforeRecovery.id}').then(r=>r.text())`));
  assert.equal(afterRecovery.id,beforeRecovery.id);
  assert.equal(afterRecovery.revision,beforeRecovery.revision+1);
  assert.deepEqual(afterRecovery.records[0],beforeRecovery.records[0]);
  assert.deepEqual(afterRecovery.records[2],beforeRecovery.records[2]);
assert.deepEqual(afterRecovery.records[4],beforeRecovery.records[4]);
assert.deepEqual(afterRecovery.records.slice(5),beforeRecovery.records.slice(5));
await evaluate("{const filter=document.querySelector('#batch-status-filter');filter.value='rejected';filter.dispatchEvent(new Event('input'));}");
await check("document.querySelectorAll('#batch-result tbody tr').length === 1 && document.querySelector('#batch-result tbody').textContent.includes('Rejected by pool') && document.querySelector('#batch-result tbody').textContent.includes('cannot dispatch the required runtime profile')");
await shot('client-batch-admission-rejected-mobile');
await evaluate("{const filter=document.querySelector('#batch-status-filter');filter.value='withdrawn';filter.dispatchEvent(new Event('input'));}");
await check("document.querySelectorAll('#batch-result tbody tr').length === 1 && document.querySelector('#batch-result tbody').textContent.includes('Withdrawn')");
await shot('client-batch-withdrawn-mobile');
  assert.ok(afterRecovery.records[1].result.job);
  assert.ok(afterRecovery.records[3].result.schedule);
  assert.equal(await evaluate("fetch('/latest-batch').then(r=>r.json()).then(row=>row.id)"),latestBeforeRecovery.id);
  await evaluate(`(async () => {
    const batch = await (await fetch('/examples/job-batch.json')).json();
    batch.requests.forEach(row => row.request_id = crypto.randomUUID());
    const bytes = JSON.stringify(batch);
    sessionStorage.setItem('fixture-resume-batch', bytes);
    const picker = document.querySelector('#batch-file');
    const files = new DataTransfer();
    files.items.add(new File([bytes], 'Resume morning.json'));
    picker.files = files.files;
    picker.dispatchEvent(new Event('input'));
    const live = window.fetch;
    window.fetch = (path, options) => {
      if (path === '/submit-batch') {
        window.fetch = live;
        return Promise.reject(new TypeError('Upload never reached the client'));
      }
      return live(path, options);
    };
  })()`);
  await check("!document.querySelector('#batch-submit').disabled && document.querySelector('#batch-name').value === 'Resume morning'");
  await click('#batch-submit');
  await check("document.querySelector('#batch-restore-status').textContent.includes('has not saved a receipt for this upload yet')");
  const resumedReceiptId = await evaluate("JSON.parse(sessionStorage.getItem('pool-batch-upload')).id");
  await send('browsingContext.reload',{context,wait:'complete'});
  await click('[data-view=batch-workspace]');
  await check("document.querySelector('#batch-restore-status').textContent.includes('has not saved a receipt for this upload yet')");
  const chooseResumeFile = async change => evaluate(`(() => {
    let bytes = sessionStorage.getItem('fixture-resume-batch');
    if (${change}) bytes += ' ';
    const files = new DataTransfer();
    files.items.add(new File([bytes], 'Resume morning.json'));
    const picker = document.querySelector('#batch-file');
    picker.files = files.files;
    picker.dispatchEvent(new Event('input'));
  })()`);
  await chooseResumeFile(true);
  await check("!document.querySelector('#batch-review').hidden && document.querySelector('#batch-submit').disabled && document.querySelector('#batch-submit').textContent === 'Select original batch file'");
  await chooseResumeFile(false);
  await check("!document.querySelector('#batch-submit').disabled && document.querySelector('#batch-submit').textContent === 'Resume same upload'");
  await click('#batch-submit');
  await check("document.querySelector('#batch-receipt-name').textContent.includes('Resume morning') && document.querySelector('#batch-receipt-summary').textContent === '2 of 2 accepted'");
  assert.equal(await evaluate("fetch('/latest-batch').then(r=>r.json()).then(row=>row.id)"),resumedReceiptId);
  await evaluate("sessionStorage.removeItem('fixture-resume-batch')");
  console.log('Firefox verified exact batch receipt recovery after a lost reply and original-file resume after reload.');
  await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
  await click('[data-view=new-job]');
  await click('#registered-input-library summary');
  await check("document.querySelector('#registered-input-status').textContent.includes('25 registered inputs')");
  const firstInput = await evaluate("document.querySelector('#registered-input-list code').textContent");
  await evaluate("document.querySelector('#registered-input-list input').focus()");
  await send('input.performActions',{context,actions:[{type:'key',id:'keyboard',actions:[
    {type:'keyDown',value:' '},{type:'keyUp',value:' '},
  ]}]});
  await check("document.querySelector('#registered-input-list input').checked");
  await click('#registered-input-next');
  await check("document.querySelector('#registered-input-status').textContent.includes('Page 2 · 1 registered input')");
  const secondInput = await evaluate("document.querySelector('#registered-input-list code').textContent");
  assert.notEqual(secondInput, firstInput);
  await click('#registered-input-list input');
  await click('#registered-input-back');
  await check("document.querySelector('#registered-input-list input').checked && document.querySelector('#input-summary').textContent.includes('2 registered')");
  await click('#selected-task-inputs summary');
  assert.deepEqual(JSON.parse(await evaluate("JSON.stringify([...document.querySelectorAll('#selected-task-input-list code')].map(input=>input.textContent))")), [firstInput, secondInput]);
  await evaluate("document.querySelector('#selected-task-inputs').scrollIntoView({block:'center'})");
  await shot('client-registered-inputs');
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  assert.equal(await evaluate("document.documentElement.scrollWidth <= 390"),true);
  await shot('client-registered-inputs-mobile');
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await evaluate(`window.inputRequests=[]; const originalInputFetch=window.fetch; window.fetch=(path, ...args)=>{
    if (path === '/input' || path === '/submit') window.inputRequests.push({path,body:args[0].body});
    return originalInputFetch(path,...args);
  };`);
  await click('#submit');
  await check("document.querySelector('#confirmation').textContent === 'Job submitted.'");
  const submittedInputs = JSON.parse(await evaluate("JSON.stringify(window.inputRequests)"));
  assert.deepEqual(submittedInputs.map(({path}) => path), ['/submit']);
  assert.deepEqual(JSON.parse(submittedInputs[0].body).job.tasks.map(task => task.input_sha256), [firstInput, secondInput]);
  await navigate('/client/');
  await check("document.querySelector('#client-home').checkVisibility()");
  await click('[data-view=new-job]');
  await check("document.querySelector('#sample-input').checkVisibility() && !document.querySelector('#job-asset').disabled && document.querySelector('#job').value.includes('line-stats')");
  await click('#sample-input');
  await evaluate(`window.exactMoneyRequests=[]; window.quoteStageCalls=0; const originalMoneyFetch=window.fetch;
    window.fetch=async (path, ...args)=>{
      if (path === '/input') window.quoteStageCalls++;
      if (path === '/quote' || path === '/submit' || args[0]?.method === 'PUT') window.exactMoneyRequests.push({path,body:args[0].body});
      const response=await originalMoneyFetch(path,...args);
    if (path === '/quote' && response.ok) {
      const quote = await response.json();
      quote.available_wallet_base_units = "9223372036854775790";
      quote.spending_allowances.daily.remaining_base_units = "9223372036854775762";
      return Response.json(quote);
    }
      if (path === '/submit' && window.loseSubmissionResponse) {
        window.loseSubmissionResponse=false;
        await response.text();
        throw new Error('Connection lost before the submission receipt arrived.');
      }
      return response;
    };
    const change = (id,value) => {
      const field=document.getElementById(id); field.value=value; field.dispatchEvent(new Event(['job-rate','job-budget'].includes(id)?'input':'change'));
    };
    change('job-asset','contribution');
    change('job-rate','0.00003');
    change('job-budget','9223372036854.775805');`);
  await check("JSON.parse(document.querySelector('#job').value).quote.asset==='contribution' && !document.querySelector('#job-pool').disabled");
  await click('#estimate');
  await check("['9,223,372,036,854.775805 credits','9,223,372,036,854.77579 credits','9,223,372,036,854.775762 credits'].every(amount=>document.querySelector('#estimate-result').textContent.includes(amount))");
  assert.equal(await evaluate("JSON.parse(window.exactMoneyRequests[0].body,(key,value,context)=>key==='budget'?context.source:value).quote.budget"), "9223372036854775805");
  await evaluate("document.querySelector('#estimate-result').scrollIntoView({block:'center'})");
  await shot('client-exact-quote');
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await evaluate("document.querySelector('#estimate-result').scrollIntoView({block:'center'})");
  assert.equal(await evaluate("document.documentElement.scrollWidth <= 390"),true);
  await shot('client-exact-quote-mobile');
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await evaluate("change('job-budget','9223372036854.775808')");
  await click('#submit');
  await check("document.querySelector('#job-budget-error').textContent.includes('six decimal places') && document.activeElement.id === 'job-budget'");
  assert.equal(await evaluate("window.exactMoneyRequests.length"), 1);
  await evaluate("change('job-budget','9223372036854.775805')");
  await evaluate(`{ const draft = document.querySelector('#job'); draft.value=draft.value.replace('9223372036854775805','1.00000000000000001'); }`);
  await click('#estimate');
  await check("document.querySelector('#message').textContent.includes('whole numbers')");
  assert.equal(await evaluate("window.exactMoneyRequests.length"), 1);
  await evaluate(`{ const draft = document.querySelector('#job'); draft.value=draft.value.replace('1.00000000000000001','9223372036854775805'); }`);
  await click('#submit');
  await check("document.querySelector('#submit').textContent === 'Confirm & submit job' && document.activeElement.id === 'paid-review'");
  assert.equal(await evaluate("window.exactMoneyRequests.filter(request => request.path === '/submit').length"),0);
  await evaluate("window.reviewNow=Date.now; Date.now=()=>window.reviewNow()+120001");
  await click('#submit');
  await check("window.exactMoneyRequests.filter(request => request.path === '/quote').length === 3 && document.querySelector('#submit').textContent === 'Confirm & submit job'");
  assert.equal(await evaluate("window.exactMoneyRequests.filter(request => request.path === '/submit').length"),0);
  await evaluate("{const input=document.querySelector('#job-name'); input.value='Quarterly cost report'; input.dispatchEvent(new Event('input'));}");
  await click('#submit');
  await check("document.querySelector('#submit').textContent === 'Confirm & submit job' && document.querySelector('#paid-review .review-job-name')?.textContent === 'Quarterly cost report'");
  const exactClientReview = (width) => `{
    const panel=document.querySelector('#paid-review');
    const amounts=[...panel.querySelectorAll('.exact-amount-number')].filter(span=>span.textContent.startsWith('9,223,372,036,854.'));
    amounts.length===3 && amounts.every(span=>span.getClientRects().length===1 && span.getBoundingClientRect().right<=span.closest('dd').getBoundingClientRect().right) && document.documentElement.scrollWidth<=${width};
  }`;
  await check(exactClientReview(1280));
  await check("document.querySelector('.job-review').getBoundingClientRect().bottom <= document.querySelector('#paid-review').getBoundingClientRect().top");
  await shot('client-named-job-review');
  await send('browsingContext.setViewport',{context,viewport:{width:320,height:844}});
  await evaluate("document.querySelector('#paid-review').scrollIntoView({block:'start'})");
  await shot('client-exact-spending-review-320');
  if (!await evaluate(exactClientReview(320))) {
    console.error(await evaluate(`JSON.stringify({width:document.documentElement.scrollWidth,
      amounts:[...document.querySelectorAll('#paid-review .exact-amount-number')].map(span=>[span.textContent,span.getBoundingClientRect().right,span.closest('dd').getBoundingClientRect().right,span.getClientRects().length]),
      overflow:[...document.querySelectorAll('main *')].filter(node=>node.getBoundingClientRect().right>320).slice(0,12).map(node=>[node.id,node.className,node.getBoundingClientRect().right])
    })`));
  }
  await check(exactClientReview(320));
  await click("#edit-reviewed-spending");
  await check("document.activeElement.id === 'job-budget' && document.querySelector('#job-budget').value === '9223372036854.775805'");
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await evaluate("window.loseSubmissionResponse=true");
  await click('#submit');
  await check("document.querySelector('#submission-recovery-status').textContent.includes('Connection lost') && document.querySelector('#submission-fields').inert && document.activeElement.id === 'submission-recovery-title'");
  await check("document.querySelector('#job-name').value === 'Quarterly cost report'");
  await shot('client-submission-unconfirmed');
  await click('#submission-resend');
  await check("document.querySelector('#confirmation').textContent === 'Job submitted.'");
  await check("document.querySelector('#detail h2')?.textContent === 'Quarterly cost report'");
  assert.equal(await evaluate("JSON.parse(window.exactMoneyRequests.at(-1).body).label"),"Quarterly cost report");
  assert.equal(await evaluate("JSON.parse(window.exactMoneyRequests.at(-1).body,(key,value,context)=>key==='budget'?context.source:value).job.quote.budget"), "9223372036854775805");
  assert.equal(await evaluate("JSON.stringify(JSON.parse(window.exactMoneyRequests.at(-1).body).job) === JSON.stringify(JSON.parse(window.exactMoneyRequests.findLast(request=>request.path === '/quote').body))"),true);
  assert.equal(await evaluate("window.exactMoneyRequests.at(-1).body === window.exactMoneyRequests.at(-2).body && window.quoteStageCalls === 4"),true);
  await click('[data-view=client-home]');
  await check("document.querySelector('#home-jobs').textContent.includes('Quarterly cost report')");
  await evaluate("Date.now=window.reviewNow");
  await click('[data-view=new-job]');
  await click('#another');
  await evaluate(`{
    const name=document.querySelector('#job-name'); name.value='After client relaunch';
    name.dispatchEvent(new Event('input'));
  }`);
  await click('#submit');
  await check("document.querySelector('#submit').textContent === 'Confirm & submit job'");
  await evaluate("window.loseSubmissionResponse=true");
  await click('#submit');
  await check("document.querySelector('#submission-recovery-status').textContent.includes('Connection lost')");
  const relaunchReference = await evaluate("document.querySelector('#submission-reference-id').textContent");
  await evaluate("sessionStorage.clear()");
  await navigate('/client/');
  await check("document.querySelector('[data-view=new-job]').textContent === 'Resolve submission'");
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await click('[data-view=new-job]');
  await check("document.querySelector('#run-title').textContent === 'Resolve submission' && document.querySelector('#submission-resend').hidden && document.querySelector('#submission-fields').hidden && document.querySelector('#submission-fields').inert && document.querySelector('#submission-reference-id').textContent === " + JSON.stringify(relaunchReference));
  await evaluate("document.querySelector('#submission-recovery').scrollIntoView({block:'center'})");
  await check("document.querySelector('#submission-recovery').getBoundingClientRect().right <= innerWidth");
  await shot('client-saved-submission-mobile');
  await evaluate("document.querySelector('#submission-check').focus()");
  await send('input.performActions',{context,actions:[{type:'key',id:'recovery-keyboard',actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
  await check("document.querySelector('#detail h2')?.textContent === 'After client relaunch' && document.querySelector('[data-view=new-job]').textContent === 'New job'");
  await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
  await evaluate(`{
    window.exactMoneyRequests=[];
    window.fetch=((original)=> (path,...args)=>{
      if (path === '/preview' || args[0]?.method === 'PUT') window.exactMoneyRequests.push({path,body:args[0].body});
      return original(path,...args);
    })(window.fetch);
  }`);
  await click('[data-view=schedule-workspace]');
  await check("Boolean(document.querySelector('#schedules button[data-schedule=\"1421d5ad-1074-4c15-9abc-75bc785fd38c\"]'))");
  await click('#schedules button[data-schedule="1421d5ad-1074-4c15-9abc-75bc785fd38c"]');
  await check("document.querySelector('#schedule-edit').checkVisibility() && !document.querySelector('#schedule-edit').disabled");
  await click('#schedule-edit');
  await check("document.querySelector('#edit-job').value.includes('9223372036854775805')");
  await check("document.querySelector('#edit-repeat').value === 'weekly' && document.querySelector('#edit-day').value === 'SUN'");
  await evaluate(`{
    const zone = document.querySelector('#edit-zone');
    zone.value = 'America/Toronto';
    zone.dispatchEvent(new Event('input',{bubbles:true}));
  }`);
  await click('#edit-submit');
  await check("document.querySelector('#edit-submit').textContent === 'Save changes'");
  assert.deepEqual(JSON.parse(await evaluate("window.exactMoneyRequests.at(-1).body")),
    {kind:"cron",expression:"0 9 * * 1",timezone:"America/Toronto"});
  await evaluate(`{
    for (const [id,value] of [["edit-repeat","weekly"],["edit-day","WED"],["edit-clock","16:45"],["edit-zone","America/Toronto"]]) {
      const field = document.getElementById(id);
      field.value = value;
      field.dispatchEvent(new Event("input",{bubbles:true}));
    }
    document.querySelector('#edit-repeat').scrollIntoView({block:'center'});
  }`);
  await check("document.querySelector('#edit-day').checkVisibility() && !document.querySelector('#edit-cron').checkVisibility()");
  await shot('client-guided-schedule-edit');
  await click('#edit-submit');
  await check("document.querySelector('#edit-submit').textContent === 'Save changes'");
  await click('#edit-submit');
  await check("document.querySelector('#schedule-status').textContent.includes('America/Toronto') && document.querySelector('#message').textContent.includes('Schedule updated')");
  await check("document.querySelector('#schedule-status').textContent.includes('9,223,372,036,854.775805 credits')");
  assert.equal(await evaluate("JSON.parse(window.exactMoneyRequests.at(-1).body,(key,value,context)=>key==='budget'?context.source:value).definition.job.quote.budget"), "9223372036854775805");
  assert.deepEqual(JSON.parse(await evaluate("JSON.stringify(JSON.parse(window.exactMoneyRequests.at(-1).body).definition.timing)")),
    {kind:"cron",expression:"45 16 * * WED",timezone:"America/Toronto"});
  await check("document.querySelector('#schedule-status').textContent.includes('Every Wednesday at 16:45')");
  await navigate('/?view=jobs&job=ed6b44f9-8217-44a2-acf1-f1259a75c1b2');
  await check("document.querySelector('#member-data .job-stop-status')?.textContent.includes('Stop unconfirmed for 2 attempts.')");
  assert.equal(await evaluate("[...document.querySelectorAll('#member-data button')].some(button=>button.checkVisibility() && button.textContent==='Request cancellation')"), false);
  await shot('server-cancellation-stop-unconfirmed');
  await click('[data-page=schedules]');
  await clickText('View schedule');
  await check("[...document.querySelectorAll('#member-data tr')].some(row=>row.textContent.includes('America/Toronto') && row.querySelector('button'))");
  await evaluate("[...document.querySelectorAll('#member-data tr')].find(row=>row.textContent.includes('America/Toronto')).querySelector('button').click()");
  await check("document.querySelector('#member-data').textContent.includes('9,223,372,036,854.775805 credits')");
  await click('[data-page=batches]');
  await check("document.querySelector('#member-title').textContent === 'Batch history' && document.querySelector('#member-data').textContent.includes('Vancouver · evening')");
  await evaluate(`{ const search=document.querySelector('#member-data input[type=search]'); search.value=${JSON.stringify(afterRecovery.records[1].result.job)}; search.form.requestSubmit(); }`);
  await check("document.querySelectorAll('#member-data tbody tr').length === 1 && document.querySelector('#member-data').textContent.includes('Vancouver · evening')");
  await shot('server-account-batch-history');
  await click('#member-data tbody button');
  await check("document.querySelector('#member-title').textContent === 'Batch receipt' && document.querySelector('#member-data').textContent.includes('Skipped by submitting client') && [...document.querySelectorAll('#member-data button')].some(node=>node.textContent==='View schedule')");
  assert.equal(await evaluate("new URL(location.href).searchParams.get('batch')"),afterRecovery.id);
  await check("document.querySelector('#member-data').textContent.includes('Rejected by pool') && document.querySelector('#member-data').textContent.includes('cannot dispatch the required runtime profile')");
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  assert.equal(await evaluate("document.querySelector('#member-data .table-wrap').scrollWidth === document.querySelector('#member-data .table-wrap').clientWidth"),true);
  await check("document.querySelector('#member-data').textContent.includes('Request ID has different content') && document.querySelector('#member-data').textContent.includes('Withdrawn')");
  await shot('server-account-batch-receipt-mobile');
  await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
  await clickText('View schedule');
  await check("document.querySelector('#member-title').textContent === 'Schedule details' && document.querySelector('#member-data').textContent.includes('America/Vancouver')");
  await navigate('/?view=batches&q=Input+group+08');
  await check("document.querySelector('.batch-execution')?.textContent.includes('1 ready to collect') && document.querySelector('.batch-execution').textContent.includes('2 need attention') && document.querySelector('.batch-execution').textContent.includes('7 in progress')");
  for (const width of [1440,1280,768,390]) {
    await send('browsingContext.setViewport',{context,viewport:{width,height:900}});
    assert.equal(await evaluate("{ const region=document.querySelector('.batch-history-table .table-wrap'); region.scrollWidth === region.clientWidth; }"),true,'Batch history overflows at ' + width);
  }
  await shot('server-batch-history-triage-mobile');
  await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
  await evaluate("{ window.historyFetch = window.fetch; window.fetch = (path,...args) => path.startsWith('/v1/batches?') ? Promise.resolve(new Response(null,{status:503})) : historyFetch(path,...args); [...document.querySelectorAll('#member-data button')].find(button=>button.textContent==='Refresh history').click(); }");
  await check("document.querySelector('#member-data [role=status]').textContent.includes('Showing last known job execution') && document.querySelector('.batch-execution').textContent.includes('1 ready to collect')");
  await evaluate("{ window.fetch = window.historyFetch; [...document.querySelectorAll('#member-data button')].find(button=>button.textContent==='Refresh history').click(); }");
  await check("document.querySelector('#member-data [role=status]').textContent.startsWith('Job execution checked')");
  await shot('server-batch-history-triage');
  await evaluate("document.querySelector('.batch-execution a[href$=pickup]').focus()");
  await send('input.performActions',{context,actions:[{type:'key',id:'batch-history-keyboard',actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
  await check("document.querySelector('[data-batch-filter=pickup]')?.getAttribute('aria-pressed') === 'true' && document.querySelector('.batch-progress-table tbody tr:not([hidden])')?.textContent.includes('Collect by')");
  assert.equal(await evaluate("new URL(location.href).searchParams.get('batch')"),trackedBatch);
  await evaluate("{ history.back(); true; }");
  await check("document.querySelector('#member-title').textContent === 'Batch history' && document.querySelector('#member-data input[type=search]')?.value === 'Input group 08' && document.querySelector('.batch-execution a[href$=attention]')?.checkVisibility()");
  await click('.batch-execution a[href$=attention]');
  await check("document.querySelector('[data-batch-filter=attention]')?.getAttribute('aria-pressed') === 'true' && document.querySelectorAll('.batch-progress-table tbody tr:not([hidden])').length === 2");
  await evaluate("{ const input=document.querySelector('.batch-request-search input'); input.value='baseline'; input.dispatchEvent(new Event('input')); }");
  await check("document.querySelectorAll('.batch-progress-table tbody tr:not([hidden])').length === 1 && document.querySelector('.batch-progress-table tbody tr:not([hidden]) .batch-request-title').textContent === 'Baseline <b>v1</b>' && !document.querySelector('.batch-progress-table .batch-request-title b')");
  await shot('server-named-batch-search');
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  assert.equal(await evaluate("document.documentElement.scrollWidth"),390);
  await evaluate("document.querySelector('.batch-request-search').scrollIntoView({block:'center'})");
  await shot('server-named-batch-search-mobile');
  await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
  await evaluate("{ const input=document.querySelector('.batch-request-search input'); input.value=''; input.dispatchEvent(new Event('input')); }");
  await check("document.querySelector('.batch-freshness')?.textContent.startsWith('Checked ') && document.querySelectorAll('.batch-progress-table tbody tr').length === 10");
  await check("document.querySelector('[data-batch-filter=active]').textContent === 'In progress (7)' && document.querySelector('[data-batch-filter=attention]').textContent === 'Needs attention (2)' && document.querySelector('[data-batch-filter=pickup]').textContent === 'Ready to collect (1)'");
  await click('[data-batch-filter=attention]');
  await check("document.querySelectorAll('.batch-progress-table tbody tr:not([hidden])').length === 2 && document.querySelector('.batch-progress-table tr:not([hidden]) strong') && [...document.querySelectorAll('.batch-progress-table tr:not([hidden])')].some(row=>row.textContent.includes('payment method'))");
  for (const width of [1440,1280,768]) {
    await send('browsingContext.setViewport',{context,viewport:{width,height:900}});
    assert.equal(await evaluate("{ const region=document.querySelector('.batch-progress-table .table-wrap'); region.scrollWidth === region.clientWidth; }"),true,'Batch table overflows at ' + width);
  }
  await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
  await shot('server-batch-attention');
  await click('[data-batch-filter=pickup]');
  await check("document.querySelectorAll('.batch-progress-table tbody tr:not([hidden])').length === 1 && document.querySelector('.batch-progress-table tbody tr:not([hidden])').textContent.includes('Collect by')");
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  assert.equal(await evaluate("document.documentElement.scrollWidth"),390);
  await shot('server-batch-pickup-mobile');
  await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
  await evaluate("{ window.realBatchFetch = window.fetch; window.fetch = (path,...args) => path === '/v1/jobs/progress' ? Promise.resolve(new Response(null,{status:503})) : realBatchFetch(path,...args); document.querySelector('.batch-progress-table tbody tr:not([hidden]) button').focus(); [...document.querySelectorAll('#member-data button')].find(button=>button.textContent==='Refresh batch').click(); }");
  await check("document.querySelector('.batch-freshness').textContent.includes('Showing last known job states') && document.activeElement.closest('.batch-progress-table tbody tr:not([hidden])')?.textContent.includes('Collect by')");
  await evaluate("{ window.fetch = window.realBatchFetch; [...document.querySelectorAll('#member-data button')].find(button=>button.textContent==='Refresh batch').click(); }");
  await check("document.querySelector('.batch-freshness').textContent.startsWith('Checked ') && document.activeElement.closest('.batch-progress-table tbody tr:not([hidden])')?.textContent.includes('Collect by')");
  const inheritedName = await evaluate("document.querySelector('.batch-progress-table tbody tr:not([hidden]) .batch-request-title').textContent");
  await click('.batch-progress-table tbody tr:not([hidden]) button');
  await check("document.querySelector('#member-title').textContent === 'Job details' && document.querySelector('.job-monitor h3')?.textContent === " + JSON.stringify(inheritedName));
  await click('.job-name-editor summary');
  await evaluate("{ const input=document.querySelector('.job-name-editor input'); input.value='Provider handoff'; input.form.requestSubmit(); }");
  await check("document.querySelector('.job-monitor h3')?.textContent === 'Provider handoff' && !document.querySelector('.job-name-editor').open");
  const namedUrl = await evaluate("location.pathname + location.search");
  await navigate('/?view=jobs&q=Provider+handoff');
  await check("document.querySelectorAll('#member-data tbody tr').length === 1 && document.querySelector('#member-data tbody .job-display-name')?.textContent === 'Provider handoff'");
  await navigate(namedUrl);
  await check("document.querySelector('.job-monitor h3')?.textContent === 'Provider handoff' && document.querySelector('.job-name-workload')?.textContent === 'Text statistics'");
  await click('.job-name-editor summary');
  await check("document.querySelector('.job-name-editor input')?.value === 'Provider handoff'");
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  assert.equal(await evaluate("document.documentElement.scrollWidth"),390);
  await evaluate("document.querySelector('.job-name-editor').scrollIntoView({block:'center'})");
  await shot('server-edit-job-name-mobile');
  await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
  await evaluate("{ const input=document.querySelector('.job-name-editor input'); input.value=''; input.form.requestSubmit(); }");
  await check("document.querySelector('.job-monitor h3')?.textContent === " + JSON.stringify(inheritedName));
  await navigate('/client/empty/');
  await check("document.querySelector('#client-home').checkVisibility()");
  await click('[data-view=new-job]');
  await check("document.querySelector('#sample-input').checkVisibility() && !document.querySelector('#job-asset').disabled && document.querySelector('#job').value.includes('line-stats')");
  await click('#sample-input');
  await evaluate(`window.reviewRequests=[]; const sendReview=window.fetch; window.fetch=(path,...args)=>{
    if (['/preview','/quote','/submit'].includes(path)) window.reviewRequests.push({path, body:args[0].body});
    return sendReview(path,...args);
  }; const change = (id, value, type='change')=>{
    const field=document.getElementById(id); field.value=value; field.dispatchEvent(new Event(type));
  };
  change('job-asset','contribution');`);
  await check("JSON.parse(document.querySelector('#job').value).quote.asset==='contribution' && !document.querySelector('#job-pool').disabled && document.querySelector('#job-pool option[value=demo]')");
  await evaluate(`change('job-pool','demo');
  change('job-rate','0.0025','input'); change('job-budget','0.0001','input');
  change('timing','cron');
  change('repeat','weekday','input'); change('clock','10:20','input');`);
  await click('#submit');
  await check("document.querySelector('#job-budget-error').textContent.includes('1 credit') && document.querySelector('#submit').textContent === 'Review schedule & costs'");
  assert.equal(await evaluate("window.reviewRequests.some(request=>['/quote','/submit'].includes(request.path))"),false);
  await check("document.activeElement.id === 'job-budget'");
  await evaluate("change('job-budget','2.50','input')");
  await click('#submit');
  await check("document.querySelector('#paid-review').textContent.includes('available balance is below') && document.querySelector('#submit').textContent === 'Confirm & save schedule'");
  await click('#paid-review button');
  await check("document.querySelector('#account-usage').checkVisibility()");
  await click('[data-view=new-job]');
  await check("document.querySelector('#job-budget').value === '2.50' && document.querySelector('#submit').textContent === 'Confirm & save schedule'");
  await evaluate("change('zone','America/Toronto','input')");
  await check("document.querySelector('#paid-review').hidden && document.querySelector('#dates').hidden && document.querySelector('#submit').textContent === 'Review schedule & costs'");
  await evaluate(`{
    const live = window.fetch;
    window.restoreClientFundingQuote = () => { window.fetch = live; };
    window.fetch = async (path, ...args) => {
      const response = await live(path, ...args);
      if (path !== "/quote") return response;
      const quote = await response.json();
      quote.affordable_first_attempt = false;
      quote.funding_blockers = ["dispatch_funding_unavailable"];
      return Response.json(quote);
    };
  }`);
  await click('#submit');
  await check("document.querySelector('#paid-review').textContent.includes('Choose an enabled payment method') && document.querySelector('#submit').disabled");
  assert.equal(await evaluate("window.reviewRequests.some(request=>request.path === '/submit')"),false);
  await evaluate("window.restoreClientFundingQuote();change('zone','America/Toronto','input')");
  await check("document.querySelector('#paid-review').hidden && !document.querySelector('#submit').disabled");
  await evaluate(`{
    const live = window.fetch;
    window.fetch = async (path, ...args) => {
      const response = await live(path, ...args);
      if (path !== "/quote") return response;
      const quote = await response.json();
      quote.available_wallet_base_units = "25000000";
      quote.spending_allowances = {daily:{remaining_base_units:"110"},monthly:{remaining_base_units:"0"}};
      quote.funding_blockers = ["daily_spending_cap", "monthly_spending_cap"];
      return Response.json(quote);
    };
  }`);
  await click('#submit');
  await check("document.querySelector('#submit').textContent === 'Confirm & save schedule' && document.activeElement.id === 'paid-review' && document.querySelector('#paid-review .quote-funding-review')?.textContent.includes('0.00011 credits') && document.querySelector('#paid-review').textContent.includes('remaining monthly allowance is below')");
  assert.equal(await evaluate("window.reviewRequests.some(request=>request.path === '/submit')"),false);
  await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
  await evaluate("document.querySelector('#submit').scrollIntoView({block:'end'})");
  assert.equal(await evaluate("document.documentElement.scrollWidth <= 390"),true);
  await evaluate(`{
  const input = document.querySelector('#job-name');
  input.value='Toronto monthly digest';
  input.dispatchEvent(new Event('input'));
}`);
await click('#submit');
await check("document.querySelector('#paid-review .review-job-name')?.textContent === 'Toronto monthly digest'");
await shot('client-paid-schedule-review-mobile');
  await send('input.performActions',{context,actions:[{type:'key',id:'paid-review-keyboard',actions:[
    {type:'keyDown',value:'\uE004'},{type:'keyUp',value:'\uE004'}
  ]}]});
  await check("document.activeElement.textContent === 'View spending allowances'");
  await send('input.performActions',{context,actions:[{type:'key',id:'paid-review-keyboard',actions:[
    {type:'keyDown',value:'\uE004'},{type:'keyUp',value:'\uE004'}
  ]}]});
  await check("document.activeElement.id === 'submit'");
  await send('input.performActions',{context,actions:[{type:'key',id:'paid-review-keyboard',actions:[
    {type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}
  ]}]});
  await check("document.querySelector('#confirmation').textContent === 'Schedule saved.'");
  assert.equal(await evaluate("window.reviewRequests.filter(request=>request.path === '/submit').length"),1);
  assert.deepEqual(JSON.parse(await evaluate("JSON.stringify(JSON.parse(window.reviewRequests.at(-1).body).timing)")),
    {kind:"cron",expression:"20 10 * * MON-FRI",timezone:"America/Toronto"});
await check("document.querySelector('#schedule-title').textContent === 'Toronto monthly digest'");
assert.equal(await evaluate("JSON.parse(window.reviewRequests.at(-1).body).label"),"Toronto monthly digest");
assert.equal(await evaluate("JSON.parse(window.reviewRequests.at(-1).body).job.quote.meter"),"cpu-v3");
await navigate('/?view=jobs&job='+blockedJob);
await check("document.querySelector('#member-data .queue-finding')?.textContent.includes('Last dispatch finding')");
await check("document.querySelector('#member-data .queue-finding')?.textContent.includes('Observed')");
await check(`document.querySelector('#member-data .queue-deadline')?.dateTime === ${JSON.stringify(blockedDeadline)}`);
await check(`document.querySelector('#member-data .job-task-table time.task-pickup')?.dateTime === ${JSON.stringify(blockedDeadline)}`);
assert.deepEqual(JSON.parse(await evaluate("JSON.stringify([...document.querySelectorAll('#member-data .queue-funding dd')].map(node=>node.textContent))")),["12.5 USD","4.25 USD"]);
assert.equal(await evaluate("document.documentElement.scrollWidth"),390);
assert.equal(await evaluate("document.querySelector('.job-task-table .table-wrap').scrollWidth <= document.querySelector('.job-task-table .table-wrap').clientWidth"),true);
await evaluate("document.querySelector('#member-data .queue-finding').scrollIntoView({block:'center'})");
await shot('server-dispatch-finding-mobile');
await click('#member-data .queue-finding button');
await check("document.querySelector('#member-title').textContent === 'Usage & billing'");
await check(`document.querySelector('#member-queue-return code')?.textContent === ${JSON.stringify(blockedJob.slice(0,8))}`);
await send('browsingContext.reload',{context,wait:'complete'});
await check("document.querySelector('#member-queue-return button')?.checkVisibility() && !!document.querySelector('#member-data .wallet-balances')");
await shot('server-queue-return-mobile');
await setBlockedFinding("capacity");
await evaluate("document.querySelector('#member-queue-return button').focus()");
await send('input.performActions',{context,actions:[{type:'key',id:'web-queue-return',
  actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
await check(`new URL(location.href).searchParams.get('job') === ${JSON.stringify(blockedJob)} && document.activeElement.id === 'member-title' && document.querySelector('#member-data .queue-finding button')?.textContent === 'Find compute'`);
await click('#member-data .queue-finding button');
await check("document.querySelector('#member-queue-return button')?.checkVisibility() && document.querySelector('#member-title').textContent === 'Compute & pools'");
await setBlockedFinding("funds");
await click('#member-queue-return button');
await check("document.querySelector('#member-data .queue-finding button')?.textContent === 'View balances' && document.querySelector('#member-queue-return').hidden");
  // A request that never reached the pool can be fenced before the draft is edited.
await navigate('/?view=new');
await check("document.querySelector('.builder-task select')?.options.length > 1");
await evaluate(`{
  const picker=document.querySelector('.builder-task select');
  picker.selectedIndex=1;
  picker.dispatchEvent(new Event('change',{bubbles:true}));
  const name=document.querySelector('#web-job-name');
  name.value='Before withdrawal';
  name.dispatchEvent(new Event('input',{bubbles:true}));
  const live=window.fetch;
  window.withdrawTestKeys=[];
  window.fetch=(path,options)=>{
    if (path === '/v1/jobs' && new Headers(options?.headers).get('X-Pool-Submission-Recovery') === 'commit') {
      window.withdrawTestKeys.push(new Headers(options.headers).get('Idempotency-Key'));
      if (window.withdrawTestKeys.length === 1) return Promise.reject(Error('Offline before submit'));
    }
    return live(path,options);
  };
}`);
await clickText('Review submission');
await check("[...document.querySelectorAll('#member-data button')].some(button=>button.textContent==='Submit job' && button.checkVisibility())");
await clickText('Submit job');
await check("document.querySelector('.submission-recovery').textContent.includes('Offline before submit')");
await clickText('Check pool status');
await check("document.querySelector('.submission-recovery [role=status]').textContent.includes('no committed result yet') && document.querySelector('.builder-layout form').inert");
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await evaluate("document.querySelector('.submission-recovery').scrollIntoView({block:'center'})");
await check("document.documentElement.scrollWidth <= 390 && document.querySelector('.submission-recovery h3').getBoundingClientRect().top > 32 && document.querySelector('.submission-recovery button:last-child').getBoundingClientRect().right <= 390");
await shot('web-submission-withdraw-mobile');
await clickText('Withdraw unconfirmed request');
await check("document.querySelector('.submission-recovery').hidden && !document.querySelector('.builder-layout form').inert && document.querySelector('#web-job-name').value === 'Before withdrawal'");
await evaluate(`{
  const name=document.querySelector('#web-job-name');
  name.value='After withdrawal';
  name.dispatchEvent(new Event('input',{bubbles:true}));
}`);
await clickText('Review submission');
await check("[...document.querySelectorAll('#member-data button')].some(button=>button.textContent==='Submit job' && button.checkVisibility())");
await clickText('Submit job');
await check("document.querySelector('#member-title').textContent === 'Job details' && document.querySelector('#member-data h3')?.textContent === 'After withdrawal'");
assert.equal(await evaluate("window.withdrawTestKeys.length === 2 && new Set(window.withdrawTestKeys).size === 2"),true);
await navigate('/?view=new');
await check("document.querySelector('.builder-task select')?.options.length > 1");
await evaluate(`{
  const picker=document.querySelector('.builder-task select');
  picker.selectedIndex=1; picker.dispatchEvent(new Event('change',{bubbles:true}));
  const name=document.querySelector('#web-job-name');
  name.value='Demo declined input'; name.dispatchEvent(new Event('input',{bubbles:true}));
}`);
await clickText('Review submission');
await check("[...document.querySelectorAll('#member-data button')].some(button=>button.textContent==='Submit job' && button.checkVisibility())");
await clickText('Submit job');
await check("document.querySelector('.submission-rejection')?.checkVisibility() && document.querySelector('.submission-rejection [role=status]').textContent.includes('Select or register the input again') && document.querySelector('#web-job-name').value === 'Demo declined input' && document.querySelector('.builder-layout form').inert === false && document.querySelector('.submission-rejection h3') === document.activeElement");
await check("document.querySelector('#member-title').textContent === 'Create a job' && ![...document.querySelectorAll('#member-data button')].some(button=>button.textContent==='Submit job' && button.checkVisibility())");
await shot('web-submission-declined-mobile');

await navigate('/client/');
await check("document.querySelector('#client-home').checkVisibility()");
await click('[data-view=new-job]');
await check("[...document.querySelector('#catalog').options].some(option=>option.value==='line-stats/1')");
await changeControl('catalog','line-stats/1');
await click('#sample-input');
await check("document.querySelector('#input-summary').textContent.includes('sample.txt')");
await evaluate(`{
  const name=document.querySelector('#job-name');
  name.value='Demo declined input'; name.dispatchEvent(new Event('input'));
}`);
await click('#submit');
await check("document.querySelector('#submission-rejection').checkVisibility() && document.querySelector('#submission-rejection-status').textContent.includes('Select or register the input again') && document.querySelector('#job-name').value === 'Demo declined input' && !document.querySelector('#submission-fields').inert && document.activeElement.id === 'submission-rejection-title'");
await check("document.querySelector('#run-title').textContent === 'Submit a pool job' && document.querySelector('#submission-recovery').hidden");
await shot('client-submission-declined-mobile');
await navigate('/?view=schedules');
await check("document.querySelector('#member-title').textContent === 'Schedules'");
await clickText('List');
await click('[data-schedule="1421d5ad-1074-4c15-9abc-75bc785fd38c"]');
await clickText('Edit schedule timing');
await check("document.activeElement.textContent === 'Edit schedule timing' && document.querySelector('#schedule-edit-kind').value === 'cron'");
await evaluate(`(async () => {
  const base = '/v1/schedules/1421d5ad-1074-4c15-9abc-75bc785fd38c';
  const send = window.fetch;
  const initial = await (await send(base + '/definition')).json();
  const options = {method:'PATCH',headers:{'Content-Type':'application/json','X-Compute-Console':'1'}};
  const competingTiming = {kind:'cron',expression:'25 11 * * FRI',timezone:'America/Vancouver'};
  const otherTab = await send(base + '/timing',{...options,body:JSON.stringify({revision:initial.revision,timing:competingTiming})});
  window.savedScheduleBefore = initial;
  window.competingEditStatus = otherTab.status;
  window.timingEdits = [];
  window.fetch = (path,...args) => {
    if (path === base + '/timing') {
      if (window.expireTimingOnce) {
        window.expireTimingOnce = false;
        return Promise.resolve(Response.json({code:'schedule_deadline_elapsed'},{status:409}));
      }
      window.timingEdits.push(JSON.parse(args[0].body));
    }
    return send(path,...args);
  };
  for (const [id,value] of [['repeat','weekly'],['clock','16:35'],['day','THU'],['zone','America/Toronto']]) {
    const field = document.getElementById('schedule-edit-' + id);
    field.value = value;
    field.dispatchEvent(new Event('input',{bubbles:true}));
  }
})()`);
assert.equal(await evaluate("window.competingEditStatus"),200);
await clickText('Preview changes');
await check("document.activeElement.textContent === 'Review timing before saving'");
assert.equal(await evaluate("window.timingEdits.length"),0);
await evaluate("window.expireTimingOnce = true");
await clickText('Save timing');
await check("document.querySelector('.schedule-edit-feedback').textContent.includes('first eligible time passed') && document.querySelector('#schedule-edit-clock').value === '16:35'");
await clickText('Preview changes');
await check("document.activeElement.textContent === 'Review timing before saving'");
await clickText('Save timing');
await check("document.activeElement.textContent === 'Review latest revision' && document.querySelector('.schedule-edit-feedback').textContent.includes('changed while you were editing')");
assert.equal(await evaluate("document.querySelector('#schedule-edit-clock').value"),"16:35");
await clickText('Review latest revision');
await check("document.activeElement.textContent.startsWith('Saved revision ') && document.querySelector('.schedule-edit-latest').textContent.includes('Every Friday at 11:25')");
assert.equal(await evaluate("document.querySelector('#schedule-edit-day').value"),"THU");
await shot('web-edit-schedule-conflict');
await clickText('Preview changes');
await check("document.activeElement.textContent === 'Review timing before saving'");
assert.equal(await evaluate("document.querySelectorAll('.schedule-edit-preview li').length"),10);
assert.equal(await evaluate("document.querySelector('.schedule-edit-preview li time').textContent.includes('16:35') && document.querySelector('.schedule-preview-zone').textContent === 'America/Toronto'"),true);
await send('browsingContext.setViewport',{context,viewport:{width:320,height:800}});
assert.equal(await evaluate("document.documentElement.scrollWidth"),320);
await evaluate("document.querySelector('.schedule-edit-preview').scrollIntoView({block:'start'})");
await shot('web-edit-schedule-preview-320');
await clickText('Save timing');
await check("document.querySelector('#member-feedback').textContent === 'Schedule timing saved.' && document.querySelector('#member-data').textContent.includes('Every Thursday at 16:35')");
assert.deepEqual(JSON.parse(await evaluate("JSON.stringify(window.timingEdits.at(-1))")),{
  revision:await evaluate("window.savedScheduleBefore.revision + 1"),
  timing:{kind:"cron",expression:"35 16 * * THU",timezone:"America/Toronto"},
});
await evaluate(`(async () => {
  const saved = await (await fetch('/v1/schedules/1421d5ad-1074-4c15-9abc-75bc785fd38c/definition')).json();
  window.scheduleBillingPreserved = saved.budget_base_units === savedScheduleBefore.budget_base_units &&
    saved.paused === savedScheduleBefore.paused && JSON.stringify(saved.options) === JSON.stringify(savedScheduleBefore.options);
})()`);
assert.equal(await evaluate("window.scheduleBillingPreserved"),true);
await clickText('Edit schedule timing');
await clickText('Discard changes');
await check("document.activeElement.textContent === 'Edit schedule timing' && !document.querySelector('.schedule-timing-editor')");
await navigate('/client/');
await check("document.querySelector('#client-home').checkVisibility()");
await click('[data-view=new-job]');
await click('#sample-input');
await evaluate(`{
  const original = window.fetch;
  window.namedStartTraffic = [];
  window.fetch = (path, ...args) => {
    if (['/resolve-schedule-time','/preview','/submit'].includes(path)) {
      window.namedStartTraffic.push({path,body:JSON.parse(args[0].body)});
    }
    return original(path,...args);
  };
  for (const [id,value,event] of [['timing','once','change'],['date','2030-01-10','input'],
    ['time','13:15','input'],['onceZone','America/Los_Angeles','input']]) {
    const field = document.getElementById(id);
    field.value = value;
    field.dispatchEvent(new Event(event,{bubbles:true}));
  }
}`);
await check("document.querySelector('#onceMode').value === 'zone' && !document.querySelector('#offset').checkVisibility()");
await click('#submit');
await check("document.querySelector('#dates').checkVisibility() && document.querySelector('#dates').textContent.includes('20') && document.querySelector('#dates').textContent.includes('America/Los_Angeles (UTC−08:00)')");
await check("document.activeElement === document.querySelector('#dates h3')");
await evaluate("document.querySelector('#job-timing-fields').scrollIntoView({block:'center'})");
await shot('client-one-time-named-zone');
await click('#submit');
await check("document.querySelector('#confirmation').textContent === 'Schedule saved.'");
const startTraffic = JSON.parse(await evaluate("JSON.stringify(window.namedStartTraffic)"));
assert.deepEqual(startTraffic.map(({path}) => path), ['/resolve-schedule-time','/preview','/submit']);
assert.deepEqual(startTraffic[0].body,{date:"2030-01-10",time:"13:15",timezone:"America/Los_Angeles"});
assert.deepEqual(startTraffic[2].body.timing,{kind:"once",at:"2030-01-10T13:15:00-08:00"});
console.log('Firefox demo journeys passed: tab-bound sessions, named-zone schedules and clock changes, revision-safe schedule timing edits, first-job sample, draft preservation, input refresh retry, payment-scoped pools, decimal currency entry and wide, exact spending reviews, web submission, saved client and fresh-tab web submission recovery, editable admission refusals, job duplication in both UIs, schedule timeline and pause, lossless evidence export, interrupted and unconfirmed result pickup, verified download and checksum, usage detail, administration, local stop, sharing deadlines and overnight windows, GPU inventory, CPU slot validation and reload, and a 200-request batch. Verified keyboard activation and 1440, 1280, 768 and 390 widths.');
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await navigate('/client/?demo=saved');
await check("document.querySelector('#home-saved-pickup').checkVisibility() && document.querySelector('#home-saved-pickup-status').textContent.includes('1 verified output')");
await evaluate("document.querySelector('#home-saved-pickup').scrollIntoView({block:'center'})");
await shot('client-saved-pickup-after-reload-mobile');
await click('#open-saved-pickup');
await check("document.querySelector('#detail .result-batch')?.checkVisibility()");
await evaluate(`{
  const original = window.fetch;
  window.restoreTraffic = [];
  window.fetch = (url,...args) => {
    window.restoreTraffic.push([url,args[0]?.method]);
    return original(url,...args);
  };
  HTMLAnchorElement.prototype.click = function() {
    window.recoveredZip = original(this.href).then(response=>response.arrayBuffer())
      .then(buffer => btoa(String.fromCharCode(...new Uint8Array(buffer))));
  };
}`);
await clickText('Save verified ZIP','#detail .result-batch');
await check("document.querySelector('#detail .result-batch-status').textContent.includes('ZIP sent')");
const restoredTraffic = JSON.parse(await evaluate("JSON.stringify(window.restoreTraffic)"));
assert.equal(restoredTraffic.filter(([url,method])=>url.includes('/files/') && method === 'GET').length,1);
assert.equal(restoredTraffic.some(([url])=>url.startsWith('/result/')),false);
await fs.writeFile(`${output}/restored-pickup.zip`,Buffer.from(await evaluate("window.recoveredZip"),'base64'));
console.log("Firefox recovered a prior verified ZIP from the local pickup endpoint after reload.");

await navigate('/client/?demo=batch-pickup');
await click('[data-view=batch-workspace]');
await check("document.querySelector('#batch-pickup').textContent.includes('3 jobs have outputs ready')");
await evaluate(`window.batchProgressTest = {mode:"hang", calls:0, aborted:0}; {
  const fetchOriginal = window.fetch;
  window.fetch = (url,...args) => {
    if (url !== '/job-progress') return fetchOriginal(url,...args);
    const test = window.batchProgressTest;
    test.calls++;
    if (test.mode === "deny") return Promise.resolve(Response.json({error:"Access denied."}, {status:403}));
    if (test.mode === "pass") return fetchOriginal(url,...args);
    return new Promise((resolve,reject) => args[0].signal.addEventListener("abort",() => {
      test.aborted++;
      reject(args[0].signal.reason);
    },{once:true}));
  };
}`);
await click('#batch-progress-refresh');
await check("window.batchProgressTest.calls === 1 && document.querySelector('#batch-progress-refresh').getAttribute('aria-busy') === 'true'");
await click('#batch-progress-refresh');
await click('#batch-progress-refresh');
assert.equal(await evaluate("window.batchProgressTest.calls"),1);
await check("window.batchProgressTest.aborted === 1 && document.querySelector('#batch-progress-freshness').textContent.includes('Last checked') && !document.querySelector('#batch-progress-refresh').hasAttribute('aria-busy')",11000);
assert.equal(await evaluate("document.querySelector('[data-batch-state=pickup] strong').textContent"),"3");
assert.equal(await evaluate("[...document.querySelectorAll('#batch-pickup button')].some(button=>button.textContent==='Collect batch outputs' && button.checkVisibility())"),false);
await evaluate("document.querySelector('#batch-progress-title').scrollIntoView({block:'start'})");
await shot('client-batch-progress-stale');
await evaluate("window.batchProgressTest.mode = 'deny'");
await click('#batch-progress-refresh');
await check("document.querySelector('#batch-progress-freshness').textContent.includes('cannot read batch progress')");
assert.equal(await evaluate("document.querySelector('[data-batch-state=pickup] strong').textContent"),"…");
await evaluate("window.batchProgressTest.mode = 'pass'");
await click('#batch-progress-refresh');
await check("document.querySelector('[data-batch-state=pickup] strong').textContent === '3' && !document.querySelector('#batch-progress-refresh').hasAttribute('aria-busy')");
await evaluate("window.batchProgressTest.mode = 'hang'");
await click('#batch-progress-refresh');
await check("document.querySelector('#batch-progress-refresh').hasAttribute('aria-busy')");
await click('[data-view=client-home]');
await check("window.batchProgressTest.aborted === 2 && document.querySelector('#batch-workspace').hidden");
console.log("Firefox verified batch refresh timeout, deduplication, stale pickup protection, access denial and cancellation on navigation.");

await navigate('/client/?demo=batch-pickup');
await click('[data-view=batch-workspace]');
await check("document.querySelector('#batch-pickup').textContent.includes('3 jobs have outputs ready')");
const storageTestOutput = JSON.stringify({sample:1});
const storageTestDigest = createHash('sha256').update(storageTestOutput).digest('hex');
await evaluate(`window.storageTestTransfers=0; {
  const fetchOriginal = window.fetch;
  window.fetch = (url,...args) => {
    if (!url.startsWith('/result/')) return fetchOriginal(url,...args);
    if (++window.storageTestTransfers === 1) {
      return Promise.resolve(new Response(${JSON.stringify(storageTestOutput)}, {
        headers:{"Content-Type":"application/octet-stream","X-Pool-Plaintext-SHA256":${JSON.stringify(storageTestDigest)}}
      }));
    }
    return Promise.resolve(Response.json({
      code:"result_storage_full", error:"Local storage is full. Free space, then retry while pickup is open."
    }, {status:507}));
  };
}`);
await clickText('Collect batch outputs','#batch-pickup');
await check("document.querySelector('#batch-pickup .result-batch-status').textContent.includes('1 output verified.') && document.querySelector('#batch-pickup .result-batch-status').textContent.includes('Free space')");
assert.equal(await evaluate("window.storageTestTransfers"),2);
assert.equal(await evaluate("[...document.querySelectorAll('#batch-pickup button')].some(button=>button.textContent==='Save verified ZIP' && button.checkVisibility())"),true);
await evaluate("document.querySelector('#batch-pickup').scrollIntoView({block:'center'})");
await shot('client-pickup-storage-full');
console.log("Firefox low-storage pickup kept its verified ZIP and stopped before the third transfer.");

await navigate('/client/?demo=batch-pickup');
await click('[data-view=batch-workspace]');
await check("document.querySelector('#batch-pickup').textContent.includes('3 jobs have outputs ready')");
await click('#batch-track-jobs');
await check("document.activeElement.textContent === 'Batch results'");
await evaluate(`window.pickupOrder=[]; {
  const original=window.fetch;
  window.fetch=(url,...args)=>{
    if (url.startsWith('/result/')) pickupOrder.push(new URL(url,location.origin).searchParams.get('job'));
    return original(url,...args);
  };
}`);
await send('browsingContext.activate',{context});
for (const value of ['\uE004','\uE007']) {
  await send('input.performActions',{context,actions:[{type:'key',id:'batch-pickup',actions:[{type:'keyDown',value},{type:'keyUp',value}]}]});
}
await check("document.querySelector('#batch-pickup .result-batch-status').textContent.includes('2 outputs verified.') && document.querySelector('#batch-pickup .result-batch-errors').textContent.includes('Sample 3')");
assert.deepEqual(JSON.parse(await evaluate("JSON.stringify(pickupOrder.map(job=>job.at(-1)))")),["1","2","0"]);
assert.equal(await evaluate("document.activeElement.textContent"),"Save verified ZIP");
assert.equal(await evaluate("document.documentElement.scrollWidth"),390);
await evaluate("document.querySelector('#batch-pickup').scrollIntoView({block:'center'})");
await shot('client-cross-job-pickup-mobile');

await navigate('/client/?demo=batch-pickup');
await check("document.querySelector('#home-saved-pickup').checkVisibility() && document.querySelector('#home-saved-pickup-status').textContent.includes('2 verified outputs')");
await click('#open-saved-pickup');
await check("document.querySelector('#batch-pickup').textContent.includes('Overnight samples') && document.activeElement.textContent === 'Batch results'");
await evaluate(`(async () => {
  const original=window.fetch;
  const record=await (await original('/result-pickup')).json();
  const missing=record.files.find(file=>file.job==='5e58414d-c638-4070-ba40-e99bfd000001');
  if (!missing) throw Error('Expected a stored output for Sample 2');
  const missingFile='/result-pickup/'+record.id+'/files/'+missing.attempt;
  window.batchRestoreTraffic=[];
  window.missOnePickupFile=true;
  window.fetch=(url,...args)=>{
    batchRestoreTraffic.push([url,args[0]?.method,args[0]?.body]);
    if (missOnePickupFile && url === missingFile) {
      return Promise.resolve(Response.json({error:"A saved file is unavailable."},{status:409}));
    }
    return original(url,...args);
  };
  HTMLAnchorElement.prototype.click=function(){
    window.recoveredBatchZip=original(this.href).then(response=>response.arrayBuffer())
      .then(buffer=>btoa(String.fromCharCode(...new Uint8Array(buffer))));
  };
})()`);
await clickText('Save verified ZIP','#batch-pickup');
await check("document.querySelector('#batch-pickup .result-batch-status').textContent.includes('Partial ZIP sent')");
assert.equal(await evaluate("document.querySelector('#home-saved-pickup').hidden"),false);
assert.match(await evaluate("document.querySelector('#batch-pickup .result-batch-errors').textContent"),
  /Sample 2 · Task 1\. A saved file is unavailable/);
const partialTraffic=JSON.parse(await evaluate("JSON.stringify(batchRestoreTraffic)"));
assert.equal(JSON.parse(partialTraffic.find(([url])=>url.endsWith('/exported'))[2]).attempts.length,1);
await fs.writeFile(`${output}/partial-saved-pickup.zip`,Buffer.from(await evaluate("window.recoveredBatchZip"),'base64'));
await evaluate("document.querySelector('#batch-pickup').scrollIntoView({block:'center'})");
await shot('client-partial-saved-pickup-mobile');
await evaluate("window.missOnePickupFile=false; window.batchRestoreTraffic=[]");
await clickText('Save verified ZIP','#batch-pickup');
await check("document.querySelector('#batch-pickup .result-batch-status').textContent.includes('ZIP sent') && [...document.querySelectorAll('#batch-pickup button')].some(button=>button.checkVisibility() && button.textContent==='Save ZIP again')");
const batchRestoreTraffic=JSON.parse(await evaluate("JSON.stringify(batchRestoreTraffic)"));
assert.equal(batchRestoreTraffic.filter(([url,method])=>url.includes('/files/') && method === 'GET').length,2);
assert.equal(batchRestoreTraffic.some(([url])=>url.startsWith('/result/')),false);
assert.equal(JSON.parse(batchRestoreTraffic.find(([url])=>url.endsWith('/exported'))[2]).attempts.length,2);
await check("!document.querySelector('#batch-pickup .result-batch-errors').checkVisibility()");
await fs.writeFile(`${output}/restored-cross-job-pickup.zip`,Buffer.from(await evaluate("window.recoveredBatchZip"),'base64'));
await clickText('Collect next ZIP','#batch-pickup');
await check("document.querySelector('#batch-pickup .result-batch-status').textContent.includes('1 output verified.') && !document.querySelector('#batch-pickup .result-batch-errors').checkVisibility()");
const retryTransfers=JSON.parse(await evaluate("JSON.stringify(batchRestoreTraffic.filter(([url])=>url.startsWith('/result/')))"));
assert.equal(retryTransfers.length,1);
assert.match(retryTransfers[0][0],/[?&]job=5e58414d-c638-4070-ba40-e99bfd000002$/);
console.log("Firefox multi-job pickup prioritized deadlines, recovered two verified files after reload and retried only the interrupted job.");
const lookupJob = await evaluate("fetch('/demo/seed-task-lookup',{method:'POST'}).then(response=>response.json()).then(result=>result.job)");
const lookupJobUrl = '/session-demo/?view=jobs&job=' + lookupJob;
const taskAttempts = JSON.parse(await evaluate(`fetch('/v1/jobs/${lookupJob}?task_number=128',{headers:{"X-Compute-Console":"1"}}).then(r=>r.json()).then(data=>JSON.stringify(data.tasks[0].attempt_history))`));
assert.equal(taskAttempts.length,2);
async function exerciseAttemptSelection({installed,choices,results,status,focus}) {
  const prefix = installed ? "/trace/" : "/console/attempts/";
  await evaluate(`{
    const original = window.fetch.bind(window);
    const ids = ${JSON.stringify(taskAttempts)};
    const prefix = ${JSON.stringify(prefix)};
    const calls = [];
    window.attemptProbe = {calls, restore() {window.fetch=original}, reply(index,status=200,attemptIndex=calls[index].attempt) {
      const record = {
        attempt:ids[attemptIndex],node:"982319f8-e24e-4ab2-a963-8198bacc7035",
        status:"terminated",state:"terminated",resources:{cpu_millis:1000,gpus:0},
        assigned_at:"2026-12-05T23:05:50Z",started_at:"2026-12-05T23:06:01Z",
        started:"2026-12-05T23:06:01Z",activity:{"attempt.fenced":"2026-12-05T23:08:50Z",
          "attempt.termination_confirmed":"2026-12-05T23:08:52Z"},
      };
      const body = ${installed} ? {summary:record,transfers:[]} : record;
      calls[index].resolve(Response.json(body,{status}));
    }};
    window.fetch = (url, options) => {
      const attempt = ids.findIndex(id=>prefix+id===url);
      if (attempt < 0) return original(url,options);
      return new Promise(resolve=>calls.push({attempt,signal:options.signal,resolve}));
    };
    true;
  }`);
  const choose = number => evaluate(`{
    const control = [...document.querySelectorAll(${JSON.stringify(choices)})]
      .find(node=>node.textContent === "View attempt " + ${number});
    control.focus(); control.click(); true;
  }`);
  const has = (selector, text) => `document.querySelector(${JSON.stringify(selector)})?.textContent.includes(${JSON.stringify(text)})`;
  await choose(1);
  await check("attemptProbe.calls.length===1");
  await choose(2);
  await check("attemptProbe.calls.length===2 && attemptProbe.calls[0].signal.aborted");
  await check(has(status,installed ? "attempt 2" : "task 128, attempt 2"));
  await evaluate("attemptProbe.reply(1)");
  await check(has(results,taskAttempts[1]));
  assert.equal(await evaluate(`document.querySelector(${JSON.stringify(focus)})===document.activeElement`),true);
  await evaluate("attemptProbe.reply(0)");
  await sleep(100);
  await check(has(results,taskAttempts[1]));
  assert.equal(await evaluate(has(results,taskAttempts[0])),false);
  await choose(1);
  await check("attemptProbe.calls.length===3");
  assert.equal(await evaluate(has(results,taskAttempts[1])),false);
  await evaluate("attemptProbe.reply(2,503)");
  await check(has(status,"retry"));
  assert.equal(await evaluate(has(results,taskAttempts[1])),false);
  await choose(1);
  await check("attemptProbe.calls.length===4");
  await evaluate("attemptProbe.reply(3,200,1)");
  await check(has(status,"retry"));
  assert.equal(await evaluate(has(results,taskAttempts[1])),false);
  await choose(1);
  await check("attemptProbe.calls.length===5");
  await evaluate("attemptProbe.reply(4)");
  await check(has(results,taskAttempts[0]));
  await choose(1);
  await check("attemptProbe.calls.length===6");
  await evaluate("attemptProbe.reply(5,403)");
  await check(has(status,"unavailable to your account"));
  assert.equal(await evaluate(has(results,taskAttempts[0])),false);
  await choose(2);
  await check("attemptProbe.calls.length===7");
  await evaluate("attemptProbe.reply(6)");
  await check(has(results,taskAttempts[1]));
  return async () => {
    await choose(2);
    await check("attemptProbe.calls.length===8");
  };
}
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await navigate(lookupJobUrl);
await check("document.querySelectorAll('.job-task-table tbody tr').length===100");
await evaluate("{const input=document.querySelector('.task-lookup input'); input.value='128'; input.focus(); true}");
await send('input.performActions',{context,actions:[{type:'key',id:'find-web-task',actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
await check("location.search.includes('task=128') && document.querySelector('.job-task-table h3')?.textContent==='Task 128' && document.querySelectorAll('.job-task-table tbody tr').length===1 && document.querySelector('.job-task-table tbody tr')?.textContent.includes('Failed')");
await check("document.querySelector('.task-diagnosis')?.textContent.includes('The provider assignment expired') && document.querySelector('.task-diagnosis')?.textContent.includes('Choose Run failed or missed tasks')");
assert.equal(await evaluate("document.querySelector('.task-diagnosis').clientWidth > 290 && !document.querySelector('.job-task-table tbody tr').textContent.includes('provider assignment expired')"),true);
assert.equal(await evaluate("document.activeElement === document.querySelector('.job-task-table h3')"),true);
await evaluate("document.querySelector('.task-lookup').scrollIntoView({block:'center'});true");
await shot('web-exact-task-mobile');
await navigate(lookupJobUrl + '&task=128');
await check("document.querySelector('.job-task-table tbody td')?.textContent==='128' && document.querySelector('.task-lookup input').value==='128'");
await click('.task-attempt-details summary');
const openPendingWebAttempt = await exerciseAttemptSelection({installed:false,choices:".task-attempt-details button",results:".console-attempt-results",status:".console-attempt-status",focus:".console-attempt-header h3"});
assert.equal(await evaluate("document.documentElement.scrollWidth <= 390"),true);
await evaluate("document.querySelector('.console-attempt-panel').scrollIntoView({block:'start'})");
await shot('web-attempt-selection-mobile');
await openPendingWebAttempt();
await click('.console-attempt-panel button[aria-label="Close attempt details"]');
assert.equal(await evaluate("attemptProbe.calls[7].signal.aborted && document.activeElement.textContent==='View attempt 2' && document.querySelector('.console-attempt-panel').hidden"),true);
await evaluate("attemptProbe.reply(7)");
await evaluate("attemptProbe.restore()");
await evaluate(`{
  const original = window.fetch.bind(window);
  window.lookupInterrupted = true;
  window.fetch = (url, options) => window.lookupInterrupted && String(url).includes('task_number=129')
    ? Promise.resolve(new Response('{}',{status:503})) : original(url,options);
  true
}`);
await evaluate("document.querySelector('.task-lookup input').value='129';document.querySelector('.task-lookup').requestSubmit();true");
await check("document.querySelector('.task-lookup-status')?.textContent.includes('Try again.') && document.querySelector('.job-task-table tbody td')?.textContent==='128' && location.search.includes('task=128')");
await evaluate("window.lookupInterrupted=false;document.querySelector('.task-lookup').requestSubmit();true");
await check("document.querySelector('.job-task-table')?.textContent.includes('This job has no task with that number.')");
await clickText('All tasks','.task-filters');
await check("document.querySelectorAll('.job-task-table tbody tr').length===100 && !new URLSearchParams(location.search).has('task')");
await navigate(lookupJobUrl + '&task=127');
await check("document.querySelector('.task-diagnosis')?.textContent.includes('The provider reported it could not recover the output')");
await navigate(lookupJobUrl + '&task=1');
await check("document.querySelector('.task-diagnosis')?.textContent.includes('The provider reported losing its copy') && document.querySelector('.job-task-table tbody tr')?.textContent.includes('Result verified')");
assert.equal(await evaluate("document.querySelector('.task-diagnosis').textContent.includes('Choose Run failed or missed tasks')"),false);
await navigate('/client/');
await click('[data-view=job-history]');
await check(`!!document.querySelector('#jobs button[aria-label="View job ${lookupJob}"]')`);
await click(`#jobs button[aria-label="View job ${lookupJob}"]`);
await check("document.querySelector('#detail .task-lookup')?.checkVisibility()");
await send('browsingContext.setViewport',{context,viewport:{width:320,height:800}});
await evaluate("{const input=document.querySelector('#detail .task-lookup input'); input.value='128'; input.focus(); true}");
await send('input.performActions',{context,actions:[{type:'key',id:'find-local-task',actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
await check("document.querySelector('#detail .task-list article h3')?.textContent==='Task 128' && document.querySelectorAll('#detail .task-list article').length===1 && document.querySelector('#detail .task-list article')?.textContent.includes('Failed')");
await check("document.querySelector('#detail .task-list article')?.textContent.includes('The provider assignment expired') && document.querySelector('#detail .task-list article')?.textContent.includes('Issue recorded')");
assert.equal(await evaluate("document.activeElement === document.querySelector('#detail .task-list article h3') && document.querySelector('#detail .local-task-heading').hidden"),true);
assert.equal(await evaluate("Math.abs(document.querySelector('#detail .task-lookup input').getBoundingClientRect().bottom - document.querySelector('#detail .task-lookup button').getBoundingClientRect().bottom) <= 1"),true);
assert.equal(await evaluate('document.documentElement.scrollWidth <= 320'),true);
await evaluate("document.querySelector('#detail .task-lookup').scrollIntoView({block:'center'});true");
await shot('client-exact-task-mobile');
await click('#detail .attempt-evidence summary');
const openPendingInstalledAttempt = await exerciseAttemptSelection({installed:true,choices:"#detail .attempt-evidence > button",results:"#detail .attempt-evidence-page",status:"#detail .attempt-notice",focus:"#detail .attempt-evidence-page h4"});
assert.equal(await evaluate("document.documentElement.scrollWidth <= 320"),true);
await evaluate("window.scrollBy(0,document.querySelector('#detail .attempt-evidence-page').getBoundingClientRect().top - 72)");
await shot('client-attempt-selection-mobile');
await openPendingInstalledAttempt();
await evaluate("document.querySelector('#detail .task-lookup input').value='127';document.querySelector('#detail .task-lookup').requestSubmit();true");
await check("document.querySelector('#detail .task-list article h3')?.textContent==='Task 127' && document.querySelector('#detail .task-list article')?.textContent.includes('no automatic retries left')");
assert.equal(await evaluate("attemptProbe.calls[7].signal.aborted"),true);
await evaluate("attemptProbe.reply(7);attemptProbe.restore()");
await evaluate("document.querySelector('#detail .task-lookup input').value='1';document.querySelector('#detail .task-lookup').requestSubmit();true");
await check("document.querySelector('#detail .task-list article h3')?.textContent==='Task 1' && document.querySelector('#detail .task-list article')?.textContent.includes('The provider reported losing its copy')");
assert.equal(await evaluate("[...document.querySelectorAll('#detail .task-list article p')].some(p=>p.checkVisibility() && p.textContent.includes('The pickup window closed'))"),false);
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
console.log("Firefox verified task lookup, recorded failure causes, and attempt evidence that stays scoped through late replies, mismatched replies, errors, and access denial.");

const missedSource = await evaluate("fetch('/demo/seed-missed-task-job',{method:'POST'}).then(response=>response.json()).then(result=>result.job)");
assert.match(missedSource,/^[a-f0-9-]{36}$/);
await navigate('/?view=jobs&job='+missedSource);
await check("[...document.querySelectorAll('#member-data button')].some(button=>button.checkVisibility() && button.textContent==='Run failed or missed tasks')");
assert.equal(await evaluate("document.querySelector('#member-data .job-copy-history').checkVisibility()"),false);
await clickText('Needs attention','#member-data .task-filters');
await check("document.querySelector('.job-task-table h3').textContent==='Tasks needing attention' && [...document.querySelectorAll('.job-task-table tbody tr td:first-child')].map(cell=>cell.textContent).join(',')==='2,3,4' && document.querySelector('.job-task-table').textContent.includes('Missed the start deadline of') && document.querySelector('.job-task-table').textContent.includes('Pickup closed without a verified result')");
assert.equal(await evaluate("document.querySelector('.job-task-table').textContent.includes('[object')"),false);
await evaluate("const filters=document.querySelector('#member-data .task-filters'); window.scrollBy(0,filters.getBoundingClientRect().top-48);true");
await shot('web-tasks-needing-attention-mobile');
const attentionLink = await evaluate("location.pathname + location.search");
assert.match(attentionLink,/tasks=attention/);
await navigate(attentionLink);
await check("document.querySelector('.job-task-table h3')?.textContent==='Tasks needing attention' && document.querySelector('.task-filters button[aria-pressed=true]').textContent==='Needs attention'");
await clickText('Run failed or missed tasks');
await check("document.querySelector('#member-data').textContent.includes('Review failed or missed tasks') && document.querySelector('#member-data').textContent.includes('2, 3, 4')");
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await evaluate("[...document.querySelectorAll('#member-data h3')].find(el=>el.textContent==='Review failed or missed tasks').scrollIntoView({block:'start'})");
await shot('web-missed-tasks-review-mobile');
await evaluate(`(() => {
  const original = window.fetch;
  window.fetch = async (path, options) => {
    if (!path.endsWith('/copy?selection=missed') || options?.method !== 'POST') return original(path, options);
    window.fetch = original;
    const response = await original(path, options);
    return new Promise(resolve => { window.deliverCopy = () => resolve(response); });
  };
})()`);
await clickText('Submit new job');
await check("typeof window.deliverCopy === 'function'");
await clickText('Overview','#member-navigation');
await check("document.querySelector('#member-title').textContent === 'Overview'");
await evaluate("window.deliverCopy()");
await check("document.querySelector('#member-title').textContent === 'Overview' && document.querySelector('#member-feedback').textContent.includes('New job submitted')");
await clickText('View job','#member-feedback');
await check(`new URL(location.href).searchParams.get('job') !== ${JSON.stringify(missedSource)} && document.querySelector('#member-data').textContent.includes('3 queued')`);
const webRerun = await evaluate("new URL(location.href).searchParams.get('job')");
await navigate('/?view=jobs&job='+webRerun);
await check("document.querySelector('#member-data .job-copy-source')?.checkVisibility() && document.querySelector('#member-data .job-task-table')?.textContent.includes('Original task 2')");
await evaluate("document.querySelector('#member-data .job-copy-source').scrollIntoView({block:'center'});true");
await shot('web-rerun-source-mobile');
await click('#member-data .job-copy-source button');
await check(`new URL(location.href).searchParams.get('job') === ${JSON.stringify(missedSource)} && !document.querySelector('#member-data .job-copy-source')?.checkVisibility()`);
await check("document.querySelector('#member-data .job-copy-history li strong')?.textContent==='Queued' && document.querySelector('#member-data .job-copy-history li button').textContent==='Rerun of missed tasks' && document.querySelector('#member-data .job-copy-history li span').textContent==='3 tasks'");
await evaluate("document.querySelector('.job-copy-history button').focus();document.querySelector('.job-copy-history').scrollIntoView({block:'center'});true");
assert.equal(await evaluate("document.documentElement.scrollWidth <= 390"),true);
await shot('web-rerun-history-mobile');
await send('input.performActions',{context,actions:[{type:'key',id:'open-recent-rerun',actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
await check(`new URL(location.href).searchParams.get('job') === ${JSON.stringify(webRerun)}`);
await navigate('/client/');
await click('[data-view=job-history]');
await check(`!!document.querySelector('#jobs button[aria-label="View job ${missedSource}"]')`);
await click(`#jobs button[aria-label="View job ${missedSource}"]`);
await check("!![...document.querySelectorAll('#detail button')].find(button=>button.checkVisibility() && button.textContent==='Run failed or missed tasks')");
await clickText('Needs attention','#detail .task-filters');
await check("document.querySelector('#detail .local-task-heading').textContent==='Tasks needing attention' && [...document.querySelectorAll('#detail .task-list h3')].map(title=>title.textContent).join(',')==='Task 2,Task 3,Task 4' && document.querySelector('#detail').textContent.includes('No attempt history is available')");
assert.equal(await evaluate("document.querySelector('#detail .task-list').textContent.includes('[object')"),false);
await evaluate("const filters=document.querySelector('#detail .task-filters'); window.scrollBy(0,filters.getBoundingClientRect().top-48);true");
await shot('client-tasks-needing-attention-mobile');
await clickText('Run failed or missed tasks','#detail');
await check("document.querySelector('#detail').textContent.includes('Review failed or missed tasks') && document.querySelector('#detail').textContent.includes('2, 3, 4')");
await evaluate("[...document.querySelectorAll('#detail h3')].find(el=>el.textContent==='Review failed or missed tasks').scrollIntoView({block:'start'})");
await shot('client-missed-tasks-review-mobile');
await clickText('Submit new job','#detail');
await check(`document.querySelector('#detail .record-id')?.textContent && document.querySelector('#detail .record-id').textContent !== ${JSON.stringify(missedSource)} && document.querySelector('#detail .local-job-progress').textContent.includes('3 queued')`);
const retryInputs = JSON.parse(await evaluate(`(async()=> {
  const active = document.querySelector('#detail .record-id').textContent;
  const [source, result] = await Promise.all([${JSON.stringify(missedSource)}, active]
    .map(id => fetch('/job/'+id).then(response=>response.json())));
  return JSON.stringify({sourceId:source.tasks[0].task,
    sourceStates:source.tasks.map(task=>task.state),
    sourceInputs:source.tasks.map(task=>task.input.input_sha256),
    resultInputs:result.tasks.map(task=>task.input.input_sha256)});
})()`));
assert.deepEqual(retryInputs.sourceStates,["accepted","expired","failed","completed_uncollected"]);
assert.deepEqual(retryInputs.resultInputs,retryInputs.sourceInputs.slice(1));
await check("document.querySelector('#detail .job-copy-source')?.checkVisibility() && [...document.querySelectorAll('#detail .task-facts')].map(task=>task.textContent.match(/Original task [0-9]+/)?.[0]).join(',')==='Original task 2,Original task 3,Original task 4'");
await evaluate("document.querySelector('#detail .job-copy-source').scrollIntoView({block:'center'});true");
await shot('client-rerun-source-mobile');
await click('#detail .job-copy-source button');
await check(`document.querySelector('#detail .record-id')?.textContent === ${JSON.stringify(missedSource)} && !document.querySelector('#detail .job-copy-source')?.checkVisibility()`);
await check("document.querySelectorAll('#detail .job-copy-history li').length===2 && document.querySelector('#detail .job-copy-history li strong').textContent==='Queued'");
await evaluate("document.querySelector('#detail .job-copy-history').scrollIntoView({block:'center'});true");
assert.equal(await evaluate("document.documentElement.scrollWidth <= 390"),true);
await shot('client-rerun-history-mobile');
await click('#detail .job-copy-history li:last-child button');
await check(`document.querySelector('#detail .record-id')?.textContent === ${JSON.stringify(webRerun)}`);

console.log("Firefox selected only failed or missed inputs and left the original job intact.");

const provenance = JSON.parse(await evaluate("fetch('/demo/seed-schedule-provenance',{method:'POST'}).then(response=>response.text())"));
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await navigate('/?view=jobs&job='+provenance.job);
await check("document.querySelector('#member-data .job-schedule-origin time')?.textContent.includes('09:00 America/Vancouver') && document.querySelector('#member-data .job-schedule-origin').textContent.includes('Revision 1')");
await evaluate("document.querySelector('.job-schedule-origin').scrollIntoView({block:'center'});true");
assert.equal(await evaluate("document.documentElement.scrollWidth <= 390"),true);
await shot('web-job-source-schedule-mobile');
await clickText('View source schedule','#member-data');
await check(`new URL(location.href).searchParams.get('schedule') === ${JSON.stringify(provenance.schedule)} && document.querySelector('.schedule-detail')?.textContent.includes('America/Toronto') && document.querySelector('.schedule-detail').textContent.includes('Paused') && document.querySelector('.schedule-run-history tbody tr time')?.textContent.includes('09:00 America/Vancouver')`);
await check("document.querySelector('.schedule-run-history tbody tr:nth-child(2)')?.textContent.includes('Required runtime unavailable')");
assert.equal(await evaluate("const box = document.querySelector('.schedule-run-history .table-wrap');box.scrollWidth <= box.clientWidth"),true);
await evaluate("document.querySelector('.schedule-run-history').scrollIntoView({block:'start'});true");
await shot('web-schedule-history-mobile');
await clickText('Older runs','.schedule-run-history');
await check("document.querySelectorAll('.schedule-run-history tbody tr').length === 1 && document.querySelector('.schedule-run-history tbody tr time').textContent.endsWith(' UTC') && !document.querySelector('.schedule-run-history tbody tr time').textContent.includes('America/')");
await clickText('Newer runs','.schedule-run-history');
await check("document.querySelectorAll('.schedule-run-history tbody tr').length === 100");
await clickText('View job','.schedule-run-history');
await check(`new URL(location.href).searchParams.get('job') === ${JSON.stringify(provenance.job)}`);

await navigate('/client/');
await click('[data-view=job-history]');
await check(`!!document.querySelector('#jobs button[aria-label="View job ${provenance.job}"]')`);
await click(`#jobs button[aria-label="View job ${provenance.job}"]`);
await check("document.querySelector('#detail .job-schedule-origin time')?.textContent.includes('09:00 America/Vancouver')");
await evaluate("document.querySelector('#detail .job-schedule-origin').scrollIntoView({block:'center'});true");
assert.equal(await evaluate("document.documentElement.scrollWidth <= 390"),true);
await shot('client-job-source-schedule-mobile');
await clickText('View source schedule','#detail');
await check("document.activeElement.id === 'schedule-title' && document.querySelector('#schedule-status').textContent.includes('America/Toronto') && document.querySelector('#schedule-status').textContent.includes('Paused') && document.querySelector('#occurrences tbody tr time')?.textContent.includes('09:00 America/Vancouver')");
await check("document.querySelector('#occurrences tbody tr:nth-child(2)')?.textContent.includes('Required runtime unavailable')");
assert.equal(await evaluate("const box = document.querySelector('#occurrences');box.scrollWidth <= box.clientWidth"),true);
await clickText('View run','#occurrences tbody tr:first-child');
await check("document.activeElement.id === 'occurrence-snapshot' && document.querySelector('#occurrence-snapshot').textContent.includes('Job created · Revision 1') && !document.querySelector('#occurrence-snapshot details').open");
await evaluate("document.querySelector('#occurrence-snapshot').scrollIntoView({block:'center'});true");
await shot('client-scheduled-run-details-mobile');
await clickText('Close run details','#occurrence-snapshot');
await check("document.querySelector('#occurrence-snapshot').hidden && document.activeElement.textContent==='View run'");
await clickText('View job','#occurrences tbody tr:first-child');
await check(`document.querySelector('#detail .record-id')?.textContent === ${JSON.stringify(provenance.job)}`);
console.log("Firefox traced scheduled jobs through a changed rule and verified paged history.");

const directory = JSON.parse(await evaluate("fetch('/demo/seed-schedule-directory',{method:'POST'}).then(response=>response.text())"));
const activeSchedule = `button[data-schedule="${directory.active}"]`;
const pausedSchedule = `button[data-schedule="${directory.paused}"]`;
const endedSchedule = `button[data-schedule="${directory.ended}"]`;
async function scheduleListFits(wrapper, width = 320) {
  const expression = `(() => { const box=document.querySelector(${JSON.stringify(wrapper)}); return box && box.scrollWidth <= box.clientWidth && document.documentElement.scrollWidth <= ${width}; })()`;
  assert.equal(await evaluate(expression),true);
}
await navigate('/?view=schedules');
await send('browsingContext.setViewport',{context,viewport:{width:320,height:800}});
await check(`!!document.querySelector('.schedule-list-table ${activeSchedule}')`);
await scheduleListFits('#member-data .table-wrap');
assert.equal(await evaluate(`document.querySelector(${JSON.stringify(activeSchedule)}).closest('tr').querySelector('time').dateTime.length > 10`),true);
assert.equal(await evaluate(`(() => { const row=document.querySelector(${JSON.stringify(pausedSchedule)}).closest('tr'); return row.textContent.includes('Paused') && !row.querySelector('time'); })()`),true);
assert.equal(await evaluate(`(() => { const row=document.querySelector(${JSON.stringify(endedSchedule)}).closest('tr'); return row.textContent.includes('No future runs') && !row.querySelector('time'); })()`),true);
await evaluate("document.querySelector('.schedule-list-table').scrollIntoView({block:'start'});true");
await shot('web-schedule-list-320');
await send('browsingContext.setViewport',{context,viewport:{width:768,height:800}});
await scheduleListFits('#member-data .table-wrap',768);
await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
await scheduleListFits('#member-data .table-wrap',1280);
assert.equal(await evaluate("getComputedStyle(document.querySelector('.schedule-list-table tbody tr')).display"),"table-row");
await shot('web-schedule-list-desktop');
await evaluate(`document.querySelector(${JSON.stringify(activeSchedule)}).focus();true`);
await send('input.performActions',{context,actions:[{type:'key',id:'schedule-list-enter',actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
await check("document.activeElement.classList.contains('schedule-detail') && document.activeElement.querySelector('h3').textContent==='Morning reports'");
await clickText('Pause future runs','.schedule-detail');
await check(`document.querySelector('.schedule-detail').textContent.includes('Resume schedule') && document.querySelector('#member-feedback').textContent==='Future occurrences paused.' && !document.querySelector(${JSON.stringify(activeSchedule)}).closest('tr').querySelector('time')`);
await clickText('Back to schedules','.schedule-detail');
await check(`!document.querySelector('.schedule-detail') && document.activeElement.dataset.schedule === ${JSON.stringify(directory.active)}`);

await navigate('/client/');
await send('browsingContext.setViewport',{context,viewport:{width:320,height:800}});
await click('[data-view=schedule-workspace]');
await check(`!!document.querySelector('#schedules ${pausedSchedule}')`);
await scheduleListFits('#schedules');
await evaluate("document.querySelector('.schedule-list-table').scrollIntoView({block:'start'});true");
await shot('client-schedule-list-320');
await send('browsingContext.setViewport',{context,viewport:{width:768,height:800}});
await scheduleListFits('#schedules',768);
await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
await scheduleListFits('#schedules',1280);
assert.equal(await evaluate("getComputedStyle(document.querySelector('.schedule-list-table tbody tr')).display"),"table-row");
await shot('client-schedule-list-desktop');
await evaluate("(() => { const state=document.querySelector('#schedule-state');state.value='paused';state.dispatchEvent(new Event('change'));return true; })()");
await check("!document.querySelector('#schedules').hasAttribute('aria-busy')");
await click('#schedules ' + pausedSchedule);
await check("document.activeElement.id === 'schedule-title' && document.querySelector('#schedule-title').textContent==='Partner validation and weekly reconciliation'");
// Keep the paused list stale until Back has restored focus using the confirmed status.
await evaluate(`{
  const fetchPage = window.fetch;
  window.fetch = async (...args) => {
    const response = await fetchPage(...args);
    if (String(args[0]).split('?')[0] !== '/schedules/search') return response;
    await new Promise(resolve => { window.releaseSchedulePage = resolve; });
    return response;
  };
  window.restoreScheduleFetch = () => { window.fetch = fetchPage; window.releaseSchedulePage(); };
}`);
await click('#schedule-control');
await check("document.activeElement.id === 'schedule-title' && document.querySelector('#schedule-control').textContent==='Pause future runs' && document.querySelector('#schedule-status').textContent.includes('Scheduled')");
await check("typeof window.releaseSchedulePage === 'function'");
await click('#schedule-back');
await check("document.querySelector('#schedule-detail').hidden && document.querySelector('#schedule-state').value==='paused' && document.activeElement.id==='schedule-filter'");
await evaluate("window.restoreScheduleFetch()");
await check(`!document.querySelector('#schedules ' + ${JSON.stringify(pausedSchedule)}) && document.activeElement.id==='schedule-filter'`);
await evaluate("(() => { const state=document.querySelector('#schedule-state');state.value='';state.dispatchEvent(new Event('change'));return true; })()");
await check(`document.querySelector(${JSON.stringify(pausedSchedule)})?.closest('tr').querySelector('time')?.dateTime.length > 10`);
console.log("Firefox verified responsive schedule lists, pause and resume, filters, and keyboard return.");

const remoteSearch = JSON.parse(await evaluate("fetch('/demo/seed-search-schedules',{method:'POST'}).then(response=>response.text())"));
const findSchedule = `button[data-schedule="${remoteSearch.target}"]`;
await navigate('/?view=schedules');
await check("document.querySelectorAll('.schedule-list-table tbody tr').length===100");
assert.equal(await evaluate(`Boolean(document.querySelector(${JSON.stringify(findSchedule)}))`),false);
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await evaluate("document.querySelector('.schedule-search input').value='OFF-PAGE monthly';document.querySelector('.schedule-search').requestSubmit();true");
await check(`document.querySelectorAll('.schedule-list-table tbody tr').length===1 && Boolean(document.querySelector(${JSON.stringify(findSchedule)})) && new URL(location.href).searchParams.get('q')==='OFF-PAGE monthly'`);
await evaluate("document.querySelector('.schedule-search').scrollIntoView({block:'center'});true");
await shot('web-account-wide-schedule-search');
const savedScheduleSearch = await evaluate("location.pathname+location.search");
await navigate(savedScheduleSearch);
await check(`Boolean(document.querySelector(${JSON.stringify(findSchedule)})) && document.querySelector('.schedule-search input').value==='OFF-PAGE monthly'`);
await evaluate("document.querySelector('.schedule-search input').value='Meter review';document.querySelector('.schedule-search select').value='paused';document.querySelector('.schedule-search').requestSubmit();true");
await check("document.querySelectorAll('.schedule-list-table tbody tr').length===100 && new URL(location.href).searchParams.get('status')==='paused'");
await clickText('Next schedules','#member-data nav[aria-label="Schedule pages"]');
await check("document.querySelectorAll('.schedule-list-table tbody tr').length===3 && document.querySelector('.schedule-list-table').textContent.includes('Meter review 103')");
await clickText('Previous schedules','#member-data nav[aria-label="Schedule pages"]');
await check("document.querySelectorAll('.schedule-list-table tbody tr').length===100");

await navigate('/client/');
await click('[data-view=schedule-workspace]');
await check("document.querySelectorAll('#schedules tbody tr').length===100");
assert.equal(await evaluate(`Boolean(document.querySelector(${JSON.stringify(findSchedule)}))`),false);
await evaluate("document.querySelector('#schedule-filter').value='off-page monthly';document.querySelector('#schedule-search').requestSubmit();true");
await check(`document.querySelectorAll('#schedules tbody tr').length===1 && Boolean(document.querySelector(${JSON.stringify(findSchedule)}))`);
await evaluate("document.querySelector('#schedule-search').scrollIntoView({block:'center'});true");
await shot('client-account-wide-schedule-search');
await evaluate(`{
  const fetchSchedule=window.fetch;
  window.fetch=(path,...args) => path.startsWith('/schedules/search?q=unavailable')
    ? Promise.resolve(Response.json({error:"Schedule search is unavailable."},{status:503}))
    : fetchSchedule(path,...args);
  document.querySelector('#schedule-filter').value='unavailable';
  document.querySelector('#schedule-search').requestSubmit();
}`);
await check(`document.querySelector('#schedule-search-feedback').textContent.includes('Showing the previous results') && Boolean(document.querySelector(${JSON.stringify(findSchedule)}))`);
await evaluate("document.querySelector('#schedule-filter').value='no matching record';document.querySelector('#schedule-search').requestSubmit();true");
await check("document.querySelector('#schedules').textContent.includes('No schedules match these filters.') && !document.querySelector('#schedules tbody tr')");
await evaluate("document.querySelector('#schedule-filter').value='Meter review';document.querySelector('#schedule-state').value='paused';document.querySelector('#schedule-search').requestSubmit();true");
await check("document.querySelectorAll('#schedules tbody tr').length===100");
await clickText('Next schedules','#schedules-pages');
await check("document.querySelectorAll('#schedules tbody tr').length===3 && document.querySelector('#schedules').textContent.includes('Meter review 103')");
await click('#schedule-clear');
await check("document.querySelectorAll('#schedules tbody tr').length===100 && document.querySelector('#schedule-filter').value==='' && document.querySelector('#schedule-state').value===''");
console.log("Firefox found an off-page schedule in both apps and verified filtered paging, web reload, and query-error recovery.");

await navigate('/?view=machines');
await check("document.querySelector('#member-title')?.textContent==='My machines' && document.querySelector('.machine-list')?.textContent.includes('North render desk')");
await check("document.querySelectorAll('.machine-list .machine-row').length===2 && document.querySelectorAll('.machine-list .machine-row button[aria-label^=Rename]').length===1");
await click('.machine-row button[aria-label^=Rename]');
await evaluate(`{document.querySelector('#machine-label').value='North CPU workbench'; document.querySelector('.machine-editor form').requestSubmit();}`);
await check("document.querySelector('.machine-list')?.textContent.includes('North CPU workbench') && document.querySelector('#machine-directory-status').textContent.includes('Machine name saved')");
await evaluate(`{document.querySelector('#machine-search-query').value='CPU work'; document.querySelector('.machine-search').requestSubmit();}`);
await check("document.querySelectorAll('.machine-list .machine-row').length===1 && new URL(location.href).searchParams.get('q')==='CPU work'");
await navigate('/?view=machines&q=CPU%20work');
await check("document.querySelectorAll('.machine-list .machine-row').length===1 && document.querySelector('#machine-search-query').value==='CPU work'");
await shot('web-owned-machine-directory');
await click('.machine-row button[aria-label^="Check connection"]');
await check("document.querySelector('.machine-watch [role=status]').textContent==='Recent check-in' && document.activeElement.id==='machine-watch-title'");
await shot('web-machine-connection-check');
await click('.machine-watch button');
await check("document.querySelector('.machine-watch').hidden && document.activeElement.textContent==='Check connection'");
await click('.machine-row a[aria-label="View usage for North CPU workbench"]');
await check("document.querySelector('.machine-usage-header h4 bdi')?.textContent==='North CPU workbench' && ['8','32 s','0.7 USD','0.04 credits'].every(value=>[...document.querySelectorAll('.machine-usage-scope .machine-usage-metrics dd')].some(metric=>metric.textContent===value))");
const machineStatementUrl = await evaluate("location.pathname + location.search");
assert.equal(new URL(machineStatementUrl,endpoint).searchParams.get("machine"), "64d7b888-9bbb-41e2-9fbb-76f66aa9913a");
await clickText("Next page","#member-usage-search");
await check("document.querySelectorAll('.usage-statement tbody tr').length===3 && document.querySelector('.machine-usage-scope .machine-usage-metrics dd').textContent==='8'");
await navigate(machineStatementUrl);
await check("document.querySelector('#member-usage-search-status')?.textContent.includes('Page 1') && document.querySelector('.machine-usage-header h4 bdi')?.textContent==='North CPU workbench'");
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await check("document.documentElement.scrollWidth===390");
await check("getComputedStyle(document.querySelector('.machine-usage-scope .machine-usage-metrics')).gridTemplateColumns.split(' ').length===2");
await evaluate("window.scrollBy(0,document.querySelector('.machine-usage-scope').getBoundingClientRect().top - 78)");
await shot('web-machine-usage-mobile');
await clickText("Clear machine filter","#member-usage-search");
await check("document.querySelector('.machine-usage-scope').hidden && !new URL(location.href).searchParams.has('machine')");
await navigate('/?view=billing&machine=11111111-1111-4111-8111-111111111111');
await check("document.querySelector('#member-usage-search-status')?.textContent.includes('unavailable to your account') && !document.querySelector('.machine-usage-scope .machine-usage-metrics')");

await navigate('/client/');
await check("document.querySelector('#client-home').checkVisibility()");
await click('[data-view=my-machines]');
await check("document.querySelector('.machine-list')?.textContent.includes('North CPU workbench')");
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await click('.machine-row button[aria-label^=Rename]');
await evaluate(`{
  const liveFetch=window.fetch;
  window.fetch=(path,...args)=>{
    if (!String(path).startsWith('/machines/') || !String(path).endsWith('/label')) return liveFetch(path,...args);
    window.fetch=liveFetch;
    return Promise.resolve(Response.json({error:"Pool connection interrupted"},{status:503}));
  };
  document.querySelector('#machine-label').value='North CPU <bench>';
  document.querySelector('.machine-editor form').requestSubmit();
}`);
await check("document.querySelector('#machine-editor-error').textContent.includes('connection interrupted') && document.querySelector('#machine-label').value==='North CPU <bench>' && document.activeElement.id==='machine-label'");
await shot('client-machine-rename-retry-mobile');
await evaluate("document.querySelector('.machine-editor form').requestSubmit()");
await check("document.querySelector('.machine-list')?.textContent.includes('North CPU <bench>') && !document.querySelector('.machine-list bench') && document.documentElement.scrollWidth===390");
await shot('client-owned-machine-directory-mobile');
await click('.machine-row button[aria-label="View usage for North CPU <bench>"]');
await check("document.querySelector('.machine-usage-header h4 bdi')?.textContent==='North CPU <bench>' && ['8','32 s','0.7 USD','0.04 credits'].every(value=>[...document.querySelectorAll('.machine-usage-scope .machine-usage-metrics dd')].some(metric=>metric.textContent===value))");
await check("document.documentElement.scrollWidth===390 && !document.querySelector('.machine-usage-scope bench')");
await check("getComputedStyle(document.querySelector('.machine-usage-scope .machine-usage-metrics')).gridTemplateColumns.split(' ').length===2");
await evaluate("window.scrollBy(0,document.querySelector('.machine-usage-scope').getBoundingClientRect().top - 78)");
await shot('client-machine-usage-mobile');
await evaluate("{const asset=document.querySelector('#usage-statement [name=asset]');asset.value='contribution';asset.dispatchEvent(new Event('input',{bubbles:true}));document.querySelector('#usage-statement form').requestSubmit();}");
await check("document.querySelector('#usage-statement-status')?.textContent.includes('1 entry') && document.querySelector('.machine-usage-scope .machine-usage-metrics dd')?.textContent==='1' && !document.querySelector('.machine-usage-scope .machine-usage-metrics').textContent.includes('0.7 USD')");
await clickText("Clear machine filter","#usage-statement");
await check("document.querySelector('.machine-usage-scope').hidden && document.querySelector('#usage-statement [name=asset]').value==='contribution'");

await navigate('/client/');
await send('browsingContext.setViewport',{context,viewport:{width:1440,height:900}});
await click('[data-view=provider-setup]');
await check("document.querySelector('#provider-title').textContent==='Connect a provider machine' && document.querySelector('.provider-prerequisite').textContent.includes('Linux host')");
await shot('provider-setup-desktop');
await evaluate("document.querySelector('.provider-steps summary').focus()");
await send('input.performActions',{context,actions:[{type:'key',id:'provider-setup-keyboard',actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
await check("document.querySelector('.provider-steps details').open && document.activeElement.tagName==='SUMMARY' && document.querySelector('.provider-steps pre').textContent.includes('POOL_TOKEN_FILE')");
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await check("document.documentElement.scrollWidth===390 && document.querySelector('.provider-steps pre').scrollWidth===document.querySelector('.provider-steps pre').clientWidth");
await evaluate("document.querySelector('.provider-steps details').scrollIntoView({block:'start'})");
await shot('provider-setup-commands-mobile');
await click('.provider-recovery summary');
await check("document.querySelector('.provider-recovery').open && document.querySelector('.provider-recovery').textContent.includes('same identity path')");
await click('#provider-setup [data-open-view=my-machines]');
await check("document.querySelector('#my-machines').checkVisibility() && document.querySelector('#my-machines .machine-list')?.textContent.includes('North CPU <bench>')");
await evaluate(`{
  const live=window.fetch;
  const row=document.querySelector('.machine-row:has(button[aria-label^="Check connection"])');
  const id=row.querySelector('code').textContent;
  window.connectionRequests=[];
  window.fetch=(path,options={})=>{
    const url=new URL(path,location.href);
    if (url.pathname!=='/machines' || !url.searchParams.has('id')) return live(path,options);
    connectionRequests.push(String(url.searchParams));
    const n=connectionRequests.length;
    if (n===4) return new Promise((resolve,reject)=>{
      options.signal.addEventListener('abort',()=>{
        window.closedConnectionRequest=true;
        reject(options.signal.reason);
      },{once:true});
    });
    if (n===2) return Promise.resolve(Response.json({error:"Fixture unavailable"},{status:503}));
    const machine={id,label:"North CPU <bench>",online:n===3,revoked:false,draining:false,last_seen:n===3?new Date().toISOString():null};
    return Promise.resolve(Response.json({machines:[machine]}));
  };
  row.querySelector('button[aria-label^="Check connection"]').focus();
}`);
await send('input.performActions',{context,actions:[{type:'key',id:'machine-connection-keyboard',actions:[{type:'keyDown',value:'\uE007'},{type:'keyUp',value:'\uE007'}]}]});
await check("document.querySelector('.machine-watch [role=status]').textContent==='Awaiting first check-in' && document.querySelector('.machine-watch').textContent.includes('Start the provider service')");
await check("document.activeElement.id==='machine-watch-title' && !document.querySelector('.machine-watch bench')");
await shot('client-machine-first-check-in-mobile');
await evaluate("document.querySelector('.machine-watch button').focus()");
await check("document.querySelector('.machine-watch [role=status]').textContent==='Connection status unavailable' && document.querySelector('.machine-watch').textContent.includes('Last checked')", 12000);
await check("document.activeElement.textContent==='Close connection check'");
await check("document.querySelector('.machine-watch [role=status]').textContent==='Recent check-in' && document.querySelector('.machine-row .machine-check-in').textContent.includes('Recent check-in')", 12000);
await check("connectionRequests.length===3 && new Set(connectionRequests).size===1 && /^id=[0-9a-f-]{36}$/.test(connectionRequests[0]) && document.activeElement.textContent==='Close connection check'");
await click('.machine-watch button');
await check("document.activeElement.textContent==='Check connection' && document.querySelector('.machine-watch').hidden");
await click('.machine-row button[aria-label^="Check connection"]');
await check("connectionRequests.length===4");
await click('[data-view=client-home]');
await check("window.closedConnectionRequest && document.querySelector('.machine-watch').hidden");
console.log('Firefox verified machine first check-in, stale status, automatic recovery, and safe exit in the server and client workspaces.');
console.log('Firefox verified provider setup guidance, mobile commands, keyboard disclosure, and the registered-machine link.');
await navigate('/client/?demo=read-only');
await check("document.querySelector('#client-home').checkVisibility()");
await click('[data-view=my-machines]');
await check(`document.querySelector('.machine-list')?.textContent.includes('North CPU <bench>') && document.querySelectorAll('.machine-list button[aria-label^=Rename]').length===0 && document.querySelectorAll('.machine-list button[aria-label^="View usage"]').length===2`);
await navigate('/operator-demo/');
await check("document.querySelector('[data-admin-page=capacity]').isConnected");
await click('[data-admin-page=capacity]');
await evaluate(`{document.querySelector('#fleet-query').value='CPU <bench>'; document.querySelector('#fleet-search').requestSubmit();}`);
await check("document.querySelectorAll('#records tbody tr').length===1 && document.querySelector('#records').textContent.includes('North CPU <bench>') && !document.querySelector('#records bench')");
console.log("Firefox verified owned-machine usage and earnings across both interfaces, including whole-result totals, filter clearing, private scopes, deep links, and read-only access.");

const upcoming = JSON.parse(await evaluate("fetch('/demo/seed-upcoming-schedules',{method:'POST'}).then(response=>response.text())"));
const legacyFirst = JSON.parse(await evaluate("fetch('/v1/schedules/search').then(response=>response.text())"));
assert.equal(legacyFirst.schedules.length, 100);
assert.equal(legacyFirst.schedules.some(row => row.id === upcoming.target), false);
await navigate('/?view=overview');
await send('browsingContext.setViewport',{context,viewport:{width:1280,height:900}});
await check(`document.querySelector('button[aria-label="View schedule for Soonest maintenance report"]')?.isConnected && document.querySelector('#member-data').textContent.includes('1 schedule is due and awaiting processing.')`);
await check("(()=>{const panel=document.querySelector('.overview-upcoming');return panel.scrollWidth===panel.clientWidth && [...panel.querySelectorAll('time,button')].every(node=>node.getBoundingClientRect().right<=panel.getBoundingClientRect().right);})()");
await evaluate(`document.querySelector('button[aria-label="View schedule for Soonest maintenance report"]').closest('section').scrollIntoView({block:'center'})`);
await shot('web-overview-upcoming-schedules');
await clickText('View schedule timeline');
await check("document.querySelectorAll('.schedule-agenda li').length===25 && document.querySelector('.schedule-agenda li').textContent.includes('Soonest maintenance report')");
await evaluate(`{
  const query = document.querySelector('input[aria-label="Search schedules"]');
  query.value = 'Maintenance report';
  query.form.requestSubmit();
}`);
await check("new URL(location.href).searchParams.get('q')==='Maintenance report' && document.querySelectorAll('.schedule-agenda li').length===25");
await clickText('Later times');
await check("document.querySelectorAll('.schedule-agenda li').length===2 && document.querySelector('.schedule-agenda li:last-child').textContent.includes('Maintenance report 26')");
await clickText('Earlier times');
await check("document.querySelector('.schedule-agenda li')?.textContent.includes('Soonest maintenance report')");
await click('button[aria-label="View schedule for Soonest maintenance report"]');
await check("document.querySelector('.schedule-detail h3')?.textContent==='Soonest maintenance report'");

await navigate('/client/');
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await check("document.querySelector('#home-upcoming-list li')?.textContent.includes('Soonest maintenance report') && document.querySelector('#home-upcoming-status').textContent.includes('awaiting processing')");
await evaluate("document.querySelector('#home-upcoming-title').scrollIntoView({block:'start'})");
await check("document.documentElement.scrollWidth===390");
await shot('client-overview-upcoming-schedules-mobile');
await evaluate(`{
  const original = window.fetch;
  window.fetch = (path,...args) => String(path).startsWith('/schedules/upcoming')
    ? Promise.resolve(new Response(null,{status:503})) : original(path,...args);
}`);
await click('#home-summary-refresh');
await check("document.querySelector('#home-upcoming-list li')?.textContent.includes('Soonest maintenance report') && document.querySelector('#home-upcoming-status').textContent.includes('Last checked')");
await click('#home-upcoming-list button[aria-label="View schedule for Soonest maintenance report"]');
await check("document.querySelector('#schedule-detail').checkVisibility() && document.querySelector('#schedule-title').textContent==='Soonest maintenance report'");
console.log("Firefox verified upcoming eligibility beyond the first schedule page, ordered timeline pagination, separate due state, and both overview links.");

// Cancellation recovery after a response is lost.
const cancellationSeed = () => evaluate("fetch('/demo/seed-cancellation-job',{method:'POST'}).then(r=>r.json()).then(record=>record.job)");
async function cancellationFault(path, beforeWrite) {
  await evaluate(`{
    const base = ${JSON.stringify(path)};
    const original = window.fetch;
    window.cancellationFixture = {posts:0, block:true};
    window.fetch = async (path, ...args) => {
      if (path === base + '/cancel') {
        window.cancellationFixture.posts++;
        if (${beforeWrite} && window.cancellationFixture.posts === 1) throw new TypeError('Synthetic request interrupted');
        const response = await original(path,...args);
        await response.arrayBuffer();
        throw new TypeError('Synthetic cancellation response lost');
      }
      if (String(path).split('?')[0] === base && window.cancellationFixture.block) {
        return Response.json({error:'Synthetic status interruption'},{status:503});
      }
      return original(path,...args);
    };
    true;
  }`);
}
async function verifyUnknownCancellation(container) {
  const cancel = `[...document.querySelectorAll('${container} button')].find(button=>button.textContent==='Request cancellation')`;
  await evaluate(`${cancel}.focus();true`);
  await clickText("Request cancellation",container);
  await check(`document.querySelector('${container} .job-cancellation-notice')?.textContent.includes('Cancellation could not be confirmed.') && ${cancel}.getAttribute('aria-disabled')==='true' && document.activeElement.textContent === 'Refresh tasks'`);
  await clickText("Request cancellation",container);
  assert.equal(await evaluate("window.cancellationFixture.posts"),1);
}
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
const webCancelId = await cancellationSeed();
await navigate('/?view=jobs&job=' + webCancelId);
await check("document.querySelector('.job-monitor-status')?.textContent.includes('assigned or running')");
await cancellationFault('/v1/jobs/' + webCancelId,true);
await verifyUnknownCancellation("#member-data");
await evaluate("document.querySelector('.job-cancellation-notice').scrollIntoView({block:'center'});true");
await shot("web-cancellation-status-unavailable-mobile");
await evaluate("window.cancellationFixture.block=false;true");
await clickText("Refresh tasks","#member-data");
await check("document.querySelector('.job-cancellation-notice').textContent.includes('no cancellation on record')");
assert.equal(await evaluate("window.cancellationFixture.posts"),1);
await clickText("Request cancellation","#member-data");
await check("document.querySelector('.job-stop-status').textContent.includes('1 awaiting provider stop confirmation.')");
assert.equal(await evaluate("window.cancellationFixture.posts"),2);

const clientCancelId = await cancellationSeed();
await navigate('/client/');
await click('[data-view=job-history]');
const localCancelRow = `#jobs button[aria-label="View job ${clientCancelId}"]`;
await check(`!!document.querySelector(${JSON.stringify(localCancelRow)})`);
await click(localCancelRow);
await check("document.querySelector('#detail .local-job-progress')?.textContent.includes('assigned or running')");
await cancellationFault('/job/' + clientCancelId,false);
await verifyUnknownCancellation("#detail");
await evaluate("document.querySelector('.job-cancellation-notice').scrollIntoView({block:'center'});true");
await shot("client-cancellation-status-unavailable-mobile");
await evaluate("window.cancellationFixture.block=false;true");
await clickText("Refresh tasks","#detail");
await check("document.querySelector('#detail .job-stop-status').textContent.includes('1 awaiting provider stop confirmation.') && document.querySelector('#detail .job-cancellation-notice').hidden");
assert.equal(await evaluate("window.cancellationFixture.posts"),1);
console.log("Firefox verified cancellation recovery before and after dispatch without automatic replay.");

// Schedule control recovery after a response is lost.
const controlSchedules = JSON.parse(await evaluate("fetch('/demo/seed-schedule-directory',{method:'POST'}).then(r=>r.text())"));
async function scheduleControlFixture(id, settings) {
  const body = JSON.stringify({id,...settings});
  return JSON.parse(await evaluate(`fetch('/demo/schedule-control-fault',{
    method:'POST',headers:{'content-type':'application/json'},body:${JSON.stringify(body)}
  }).then(r=>r.text())`));
}
async function changeScheduleFromAnotherView(id) {
  const path = JSON.stringify(`/v1/schedules/${id}`);
  const result = await evaluate(`(async () => {
    const path = ${path};
    const status = [];
    for (const action of ['pause','resume']) {
      const schedule = await fetch(path+'/definition').then(r=>r.json());
      const response = await fetch(path+'/'+action+'?'+new URLSearchParams({if_control_revision:schedule.control_revision}),
        {method:'POST',headers:{'content-type':'application/json','X-Compute-Console':'1'},body:'{}'});
      status.push(response.status);
    }
    return JSON.stringify(status);
  })()`);
  assert.deepEqual(JSON.parse(result),[200,200]);
}
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await navigate('/?view=schedules');
const webControlRow = `.schedule-list-table button[data-schedule="${controlSchedules.active}"]`;
await check(`!!document.querySelector(${JSON.stringify(webControlRow)})`);
await click(webControlRow);
await check("document.activeElement.classList.contains('schedule-detail')");
await scheduleControlFixture(controlSchedules.active,{drop:"after",historyFailures:1});
await clickText("Pause future runs",".schedule-detail");
await check("document.querySelector('#member-feedback').textContent==='Current status confirmed: Paused.' && document.querySelector('.schedule-detail')?.textContent.includes('Resume schedule') && document.querySelector('.schedule-run-history')?.textContent.includes('Run history is unavailable.')");
assert.deepEqual(await scheduleControlFixture(controlSchedules.active,{inspect:true}),{paused:true,writes:["pause"]});
await clickText("Retry run history",".schedule-run-history");
await check("document.querySelector('.schedule-run-history')?.textContent.includes('No runs recorded.')");
assert.deepEqual(await scheduleControlFixture(controlSchedules.active,{inspect:true}),{paused:true,writes:["pause"]});
await scheduleControlFixture(controlSchedules.active,{drop:"after",statusFailures:2});
await clickText("Resume schedule",".schedule-detail");
await check("document.querySelector('.schedule-detail [role=status]')?.textContent.includes('could not be confirmed') && document.activeElement.textContent==='Refresh schedule status' && document.querySelector('.schedule-detail')?.textContent.includes('Last known: Paused')");
await shot('web-schedule-status-unknown-mobile');
await clickText("Refresh schedule status",".schedule-detail");
await check("document.querySelector('.schedule-detail [role=status]')?.textContent.includes('still unavailable')");
await clickText("Refresh schedule status",".schedule-detail");
await check("document.querySelector('#member-feedback').textContent==='Schedule status refreshed.' && document.querySelector('.schedule-detail')?.textContent.includes('Pause future runs')");
assert.deepEqual(await scheduleControlFixture(controlSchedules.active,{inspect:true}),{paused:false,writes:["resume"]});
await scheduleControlFixture(controlSchedules.active,{});
await changeScheduleFromAnotherView(controlSchedules.active);
await clickText("Pause future runs",".schedule-detail");
await check("document.querySelector('.schedule-detail [role=status]')?.textContent.includes('Review its current status') && document.querySelector('.schedule-detail')?.textContent.includes('Pause future runs')");
await evaluate("document.querySelector('.schedule-detail [role=status]').scrollIntoView({block:'center'});true");
await shot('web-schedule-stale-revision-mobile');
assert.deepEqual(await scheduleControlFixture(controlSchedules.active,{inspect:true}),{paused:false,writes:["pause","resume","pause"]});
await clickText("Pause future runs",".schedule-detail");
await check("document.querySelector('#member-feedback').textContent==='Future occurrences paused.'");
assert.deepEqual(await scheduleControlFixture(controlSchedules.active,{inspect:true}),{paused:true,writes:["pause","resume","pause","pause"]});

await navigate('/client/');
await click('[data-view=schedule-workspace]');
const installedControlRow = `#schedules button[data-schedule="${controlSchedules.paused}"]`;
await check(`!!document.querySelector(${JSON.stringify(installedControlRow)})`);
await click(installedControlRow);
await check("document.activeElement.id==='schedule-title'");
await scheduleControlFixture(controlSchedules.paused,{drop:"after",statusFailures:1,historyFailures:1});
await click('#schedule-control');
await check("document.querySelector('#schedule-status').textContent.includes('Last known: Paused') && document.querySelector('#schedule-control-feedback').checkVisibility() && document.querySelector('#schedule-control-feedback').textContent.includes('could not be confirmed') && document.querySelector('#schedule-control').textContent==='Refresh schedule status' && document.activeElement.id==='schedule-control'");
assert.deepEqual(await scheduleControlFixture(controlSchedules.paused,{inspect:true}),{paused:false,writes:["resume"]});
await shot('client-schedule-status-unknown-mobile');
await click('#schedule-control');
await check("document.activeElement.id==='schedule-title' && document.querySelector('#schedule-status').textContent.includes('Scheduled') && document.querySelector('#schedule-control').textContent==='Pause future runs' && document.querySelector('#occurrences').textContent.includes('Run history is unavailable.')");
assert.deepEqual(await scheduleControlFixture(controlSchedules.paused,{inspect:true}),{paused:false,writes:["resume"]});
await clickText("Retry run history","#occurrences");
await check("document.querySelector('#occurrences').textContent.includes('No recorded runs on this page.')");

await scheduleControlFixture(controlSchedules.paused,{drop:"before"});
await click('#schedule-control');
await check("document.querySelector('#schedule-control-feedback').textContent.includes('Current status: Scheduled.') && document.querySelector('#schedule-control').textContent==='Pause future runs'");
assert.deepEqual(await scheduleControlFixture(controlSchedules.paused,{inspect:true}),{paused:false,writes:["pause"]});
await scheduleControlFixture(controlSchedules.paused,{});
await changeScheduleFromAnotherView(controlSchedules.paused);
await click('#schedule-control');
await check("document.querySelector('#schedule-control-feedback').textContent.includes('Review its current status') && document.querySelector('#schedule-control').textContent==='Pause future runs'");
await evaluate("document.querySelector('#schedule-control-feedback').scrollIntoView({block:'center'});true");
await shot('client-schedule-stale-revision-mobile');
assert.deepEqual(await scheduleControlFixture(controlSchedules.paused,{inspect:true}),{paused:false,writes:["pause","resume","pause"]});
console.log("Firefox verified lost schedule responses, stale-revision rejection, and explicit retry from refreshed state");

await evaluate("fetch('/demo/checkout-enable',{method:'POST'}).then(r=>r.json())");
await navigate('/?view=billing');
await check("document.querySelector('.checkout-flow input')?.checkVisibility()");
await evaluate(`{
  const original = window.fetch;
  window.fetch = async (path,...args) => {
    const response = await original(path,...args);
    if (path === '/v1/payments/checkout' && response.ok) {
      await response.arrayBuffer();
      throw new TypeError('Synthetic lost checkout response');
    }
    if (String(path).startsWith('/v1/payments/orders/')) {
      return Response.json({error:'Synthetic lookup unavailable'},{status:503});
    }
    return response;
  };
  document.querySelector('.checkout-flow input').value='12.34';
  document.querySelector('.checkout-flow form').requestSubmit();
}`);
await check("document.querySelector('.checkout-flow').textContent.includes('Could not verify this order')");
const checkoutOrder = JSON.parse(await evaluate("fetch('/demo/checkout-verify').then(r=>r.text())")).requests[0];
assert.equal(checkoutOrder.cents,1234);
await navigate('/?view=billing');
await check(`document.querySelector('.checkout-flow code')?.textContent === ${JSON.stringify(checkoutOrder.id)} && document.querySelector('.checkout-flow [role=status]').textContent.includes('Payment pending')`);
let checkoutAudit = JSON.parse(await evaluate("fetch('/demo/checkout-verify').then(r=>r.text())"));
assert.equal(checkoutAudit.requests.length,1);
await clickText('Reopen test checkout','.checkout-flow');
await check("document.querySelector('.checkout-flow a')?.checkVisibility() && new URL(document.querySelector('.checkout-flow a').href).hostname==='checkout.stripe.com'");
checkoutAudit = JSON.parse(await evaluate("fetch('/demo/checkout-verify').then(r=>r.text())"));
assert.deepEqual(checkoutAudit.requests,[checkoutOrder,checkoutOrder]);
assert.equal(checkoutAudit.count,1);
await shot('web-checkout-recovered');

await navigate('/client/');
await click('[data-view="payments-workspace"]');
await check("document.querySelector('.checkout-orders li')?.textContent.includes('12.34')");
await clickText('View order '+checkoutOrder.id.slice(0,8),'.checkout-flow');
await check(`document.querySelector('.checkout-flow code')?.textContent === ${JSON.stringify(checkoutOrder.id)} && document.querySelector('.checkout-flow [role=status]').textContent.includes('Payment pending')`);
checkoutAudit = JSON.parse(await evaluate("fetch('/demo/checkout-verify').then(r=>r.text())"));
assert.equal(checkoutAudit.requests.length,2);
await clickText('New test order','.checkout-flow');
await evaluate(`{
  const original = window.fetch;
  window.fetch = (path,...args) => path === '/payment-checkout'
    ? Promise.reject(new TypeError('Synthetic before dispatch')) : original(path,...args);
  document.querySelector('.checkout-flow input').value='2.75';
  document.querySelector('.checkout-flow form').requestSubmit();
}`);
await check("document.querySelector('.checkout-flow').textContent.includes('has no record for this reference yet')");
const notSentOrder = await evaluate("document.querySelector('.checkout-flow code').textContent");
await navigate('/client/');
await click('[data-view="payments-workspace"]');
await check(`document.querySelector('.checkout-flow code')?.textContent === ${JSON.stringify(notSentOrder)} && document.querySelector('.checkout-flow').textContent.includes('has no record for this reference yet')`);
await clickText('Retry original checkout','.checkout-flow');
await check("document.querySelector('.checkout-flow a')?.checkVisibility()");
checkoutAudit = JSON.parse(await evaluate("fetch('/demo/checkout-verify').then(r=>r.text())"));
assert.deepEqual(checkoutAudit.requests,[checkoutOrder,checkoutOrder,{id:notSentOrder,cents:275}]);
assert.equal(checkoutAudit.count,2);
await check("document.querySelector('.checkout-orders')?.children.length===2 && document.querySelector('.checkout-orders').previousElementSibling.textContent.includes('Showing')");
await evaluate(`(async () => {
  const original = window.fetch;
  const staleOrders = await original('/payment-orders').then(r=>r.json());
  window.orderListReads = 0;
  window.fetch = (path,...args) => {
    if (path === '/payment-orders' && ++window.orderListReads === 1) {
      return new Promise(resolve => {window.releaseOrderHistory=()=>resolve(Response.json(staleOrders));});
    }
    return original(path,...args);
  };
})()`);
await clickText('Refresh recent orders','.checkout-flow');
await check("typeof window.releaseOrderHistory === 'function'");
await evaluate(`fetch('/demo/checkout-verify',{method:'POST',headers:{'content-type':'application/json'},body:${JSON.stringify(JSON.stringify({order:checkoutOrder.id}))}}).then(r=>r.json())`);
await clickText('View order '+checkoutOrder.id.slice(0,8),'.checkout-flow');
await check("document.querySelector('.checkout-flow [role=status]').textContent === 'Credited' && !document.querySelector('.checkout-flow a').checkVisibility() && [...document.querySelectorAll('.checkout-orders li')].some(row => row.textContent.includes('12.34 · Credited'))");
await evaluate("window.releaseOrderHistory()");
await check("window.orderListReads === 2 && document.querySelector('.checkout-orders').previousElementSibling.textContent.includes('Showing') && [...document.querySelectorAll('.checkout-orders li')].some(row => row.textContent.includes('12.34 · Credited'))");
await evaluate("document.querySelector('.checkout-flow').scrollIntoView({block:'start'})");
await check("document.documentElement.scrollWidth === 390");
await shot('client-checkout-history-mobile');
await navigate('/client/?demo=different-pool');
await click('[data-view="payments-workspace"]');
await check("document.querySelector('.checkout-flow input')?.checkVisibility() && !document.querySelector('.checkout-flow code')?.checkVisibility()");
await navigate('/client/?demo=read-only');
await click('[data-view="payments-workspace"]');
await check("document.querySelector('.checkout-flow')?.textContent.includes('This credential can check orders') && !document.querySelector('.checkout-flow input').checkVisibility() && document.querySelectorAll('.checkout-orders li').length===2");
console.log("Firefox verified test checkout recovery after a lost response and before dispatch, without creating duplicate orders.");

await navigate('/session-demo/?view=jobs');
const reconnectJob = await evaluate("fetch('/demo/seed-reconnecting-job',{method:'POST'}).then(r=>r.json()).then(result=>result.job)");
await navigate('/session-demo/?view=jobs&job=' + reconnectJob);
await check("document.querySelector('.job-monitor-status')?.textContent.includes('1 waiting for provider')");
await clickText('Needs attention','.task-filters');
await check("document.querySelector('.job-task-table tbody tr')?.textContent.includes('Waiting for provider')");
await click('.task-attempt-details summary');
await check("document.querySelector('.task-attempt-details')?.textContent.includes('Last provider contact') && document.querySelector('.task-attempt-details')?.textContent.includes('Provider can reconnect until')");
await navigate('/client/');
await click('[data-view=job-history]');
await check(`!!document.querySelector('#jobs button[aria-label="View job ${reconnectJob}"]')`);
await click(`#jobs button[aria-label="View job ${reconnectJob}"]`);
await check("document.querySelector('#detail .local-job-progress')?.textContent.includes('1 waiting for provider')");
await check("document.querySelector('#detail .task-list article')?.textContent.includes('Last provider contact') && document.querySelector('#detail .task-list article')?.textContent.includes('Provider can reconnect until')");
console.log('Firefox provider reconnect status passed in both workspaces');

await navigate('/client/');
await click('[data-view=new-job]');
await check("[...document.querySelector('#catalog').options].some(option=>option.value==='wav-flac/1')");
await changeControl('catalog','wav-flac/1');
await check("document.querySelector('#input').accept.includes('.wav') && document.querySelector('#input-format').textContent.includes('16-bit PCM') && document.querySelector('#wav-profile').value==='5'");
await evaluate(`(() => {
  const beforeWav = window.fetch;
  window.wavInputRequests = [];
  window.fetch = (path, options) => {
    if (path.startsWith('/input?') || path === '/quote' || path === '/submit') window.wavInputRequests.push(path);
    return beforeWav(path, options);
  };
  const picker = document.querySelector('#input');
  const selected = new DataTransfer();
  selected.items.add(new File(['Malformed WAV browser fixture'], 'broken.wav', {type:'audio/wav'}));
  picker.files = selected.files;
  picker.dispatchEvent(new Event('change', {bubbles:true}));
})()`);
await click('#estimate');
await check("document.querySelector('#message').textContent.includes('broken.wav') && document.querySelector('#message').textContent.includes('standard RIFF WAV') && document.querySelector('#input').files[0]?.name==='broken.wav'");
assert.equal(await evaluate('JSON.stringify(window.wavInputRequests)'), '["/input?wav_pcm=true"]');
await shot('client-wav-invalid-input');
await click('#sample-input');
await check("document.querySelector('#input-summary').textContent.includes('tone.wav') && document.querySelector('#input').files[0]?.name==='tone.wav'");
await changeControl('wav-profile','8');
await evaluate(`{
  const send = window.fetch;
  window.fetch = (path,options) => {
    if (path === '/quote') window.wavQuote = JSON.parse(options.body);
    return send(path,options);
  };
}`);
await click('#estimate');
await check("!document.querySelector('#estimate-result').hidden && document.querySelector('#estimate-result').textContent.includes('FLAC codec profile')");
assert.equal(await evaluate("window.wavQuote.tasks[0].parameters.compression"),8);
assert.equal(await evaluate("window.wavQuote.tasks[0].input_sha256"),"449ef89e6afa352659f57ac49813467e5fa16ce2318eee9a988ad5a8894ed0b3");
await send('browsingContext.setViewport',{context,viewport:{width:1280,height:800}});
await evaluate("window.scrollTo(0,0)");
await shot('client-wav-builder');
await send('browsingContext.setViewport',{context,viewport:{width:390,height:844}});
await evaluate("document.querySelector('#wav-options').scrollIntoView({block:'center'})");
assert.equal(await evaluate("document.documentElement.scrollWidth <= 390"),true);
await shot('client-wav-builder-mobile');
await changeControl('wav-profile','0');
await check("document.querySelector('#estimate-result').hidden && JSON.parse(document.querySelector('#job').value).tasks[0].parameters.compression===0");
await changeControl('catalog','line-stats/1');
await check("document.querySelector('#wav-options').hidden && !document.querySelector('#input-summary').textContent.includes('tone.wav') && !document.querySelector('#input').files.length && !document.querySelector('#input').accept");
console.log('Firefox verified WAV input guidance, the bundled sample, codec selection, the quote payload and draft reset on workload change.');

}
try {
  await runSmoke();
  if (process.argv.slice(5).every(flag=>flag==="--no-screenshots")) {
    await checkBrowserSessions();
    await checkDatabase();
await checkContainment();
  }
} finally {
  await send('browsingContext.close',{context}).catch(()=>{});
  await send('session.end').catch(()=>{});
  ws.close();
}
