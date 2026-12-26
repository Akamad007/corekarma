import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { checklistFor, tourFor } from "../src/guide.ts";

const destinations = scope => tourFor(scope, true).map(([page]) => page);
const markup = readFileSync(new URL("../../web/index.html", import.meta.url), "utf8");

test("the tour follows the actual workspace and never offers another role’s controls", () => {
  const adminPages = [...markup.matchAll(/data-admin-page="([^"]+)"/g)].map(m => m[1]);
  assert.deepEqual(tourFor("admin", true, true).map(([page]) => page).sort(), adminPages.sort());
  assert.deepEqual(destinations("admin").sort(), adminPages.filter(page => page !== "database"));
  assert.ok(!tourFor("consumer", true, true).some(([page]) => page === "database"));
  assert.deepEqual(destinations("audit"), ["jobs", "nodes", "wallets"]);
  assert.deepEqual(destinations("consumer"), [
    "overview", "settings", "machines", "compute", "catalog", "new", "jobs", "batches", "schedules", "billing",
  ]);
  assert.deepEqual(destinations("unknown"), []);
  assert.match(tourFor("consumer", false)[1][2], /Ask the operator/);
  assert.match(tourFor("consumer", true)[1][2], /Generate a scoped token/);
  for (const scope of ["consumer", "admin", "audit"]) {
    for (const [, label, purpose] of tourFor(scope, false)) {
      assert.ok(label && purpose);
    }
  }
});

test("the checklist distinguishes registration, actually receiving a bonus, and result verification", () => {
  const fresh = { has_peer:false, has_inputs:false, hasNode:false, contribution_credits:true, registration_bonus_status:"pending" };
  const steps = checklistFor(fresh, 0, 0);
  assert.deepEqual(steps.map(step => step.done), [true,false,false,false,false,false,false]);
  assert.ok(steps.every(step => destinations("consumer").includes(step.page)));
  const enrolled = checklistFor({ ...fresh, hasNode:true, has_inputs:true, has_peer:true }, 2, 0);
  assert.deepEqual(enrolled.map(step => step.done), [true,true,true,false,true,true,false]);
  assert.equal(enrolled[2].title, "Enroll a machine");
  assert.match(enrolled[3].text, /sharing hours.*approved CPU online.*another active pool member/);
  assert.match(enrolled[3].text, /GPU inventory alone does not qualify/);
  for (const status of ["awarded","legacy_grant"]) {
    const done = checklistFor({ ...fresh, registration_bonus_status:status }, 2, 1);
    assert.equal(done[3].done, true);
    assert.equal(done.at(-1).done, true);
    assert.match(done[3].text, status === "awarded" ? /received 10 credits/ : /earlier grant/);
  }
});

test("missing evidence remains unknown and disabled pools do not promise a bonus", () => {
  assert.deepEqual(checklistFor({}).map(step => step.done), [true,...Array(6).fill(undefined)]);
  const disabled = checklistFor({contribution_credits:false,registration_bonus_status:"disabled"});
  assert.ok(disabled.every(step => step.page !== "billing"));
  assert.match(disabled.find(step => step.page === "machines").text, /disabled/);
});
