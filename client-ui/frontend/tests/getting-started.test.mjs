import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { checklist, registrationStatus, tour } from "../src/getting-started.ts";

const html = name => readFileSync(new URL("../../web/" + name + ".html", import.meta.url), "utf8");

test("desktop pairing identifies the required website credential before generation", () => {
  const pairing = readFileSync(new URL("../src/pairing.tsx", import.meta.url), "utf8");
  const help = pairing.match(/<p id="token-help"[^>]*>([\s\S]*?)<\/p>/)?.[1];
  assert.ok(help);
  assert.match(help, /customer password.*Settings.*Submit and manage jobs.*Generate client token/s);
  assert.match(help, /pool operator/);
  assert.match(help, /Monitoring tokens cannot pair/);
});

function providerSetup() {
  const setup = html("index").match(/<section id="provider-setup"[^>]*>([\s\S]*?)<\/section>/)?.[1];
  assert.ok(setup);
  return setup;
}

test("provider screen shows local worker status without shell commands", () => {
  const setup = providerSetup();
  assert.match(setup, /id="local-worker-status" role="status"/);
  assert.match(setup, /id="local-worker-start" hidden/);
  assert.match(setup, /id="local-worker-refresh"/);
  assert.match(setup, /id="local-worker-enrollment" hidden/);
  assert.match(setup, /type="password" minlength="64" maxlength="64"/);
  assert.match(setup, /id="local-worker-registration" hidden/);
  assert.doesNotMatch(setup, /<pre>|sudo|compute-agent\s/);
});

test("provider setup describes the supported CPU award without promising GPU eligibility", () => {
  const setup = providerSetup();
  assert.doesNotMatch(setup, /CPU or GPU|GPU or CPU/i);
  assert.match(setup, /10 credits/);
  assert.match(setup, /approved CPU/);
  assert.match(setup, /another active pool member/);
  assert.match(setup, /sharing hours/);
  assert.match(setup, /once per account and host/);
});
function targets(page, attribute) {
  return Array.from(page.matchAll(new RegExp(attribute + '="([^"]+)"', "g")), match => match[1]).sort();
}

test("every client and machine tour action has an actual navigation destination", () => {
  const desktop = targets(html("index"), "data-view").filter(value => value !== "client-home");
  assert.deepEqual(tour.map(([view]) => view).sort(), desktop);
  assert.ok(checklist({}).every(task => desktop.includes(task[2])));
  const machine = html("machine");
  assert.deepEqual(targets(machine, "data-guide"), targets(machine, "data-machine").filter(value => value !== "overview"));
});

test("the optional bonus follows grant provenance, independent of spend or device count", () => {
  const status = (grants, bonus) => registrationStatus({granted_base_units: grants, registration_bonus_base_units: bonus});
  assert.equal(status("10000000", "10000000"), "10 credits awarded");
  assert.equal(status("12000000", "0"), "Previously funded");
  assert.equal(status("0", "0"), "No award yet");
  assert.equal(status("0", "10000000"), "Unknown");
  assert.equal(status("1234", undefined), "Unknown");
  assert.equal(registrationStatus(null), "No contribution wallet yet");
  assert.equal(registrationStatus(), "Unknown");
});

test("checklist progress uses real submitted and verified counts and keeps missing data unknown", () => {
  const done = progress => checklist(progress).map(item => item[3]);
  assert.deepEqual(done({}), [true, undefined, undefined]);
  assert.deepEqual(done({jobs:0, verified:0}), [true, false, false]);
  assert.deepEqual(done({jobs:1, verified:0}), [true, true, false]);
  assert.deepEqual(done({jobs:5, verified:2}), [true, true, true]);
  assert.deepEqual(done({jobs:-1, verified:null}), [true, undefined, undefined]);
});
