import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const source = readFileSync(new URL("../../web/app.js", import.meta.url), "utf8");
const section = (from, to) => {
  const start = source.indexOf("function " + from + "(");
  const end = source.indexOf("function " + to + "(", start);
  assert.ok(start >= 0 && end > start);
  return source.slice(start, end);
};

test("GPU details separate reservation, activity, unknown intervals and true idle", () => {
  const ctx = vm.createContext({inexactNumber: n => !Number.isSafeInteger(n)});
  const activitySource = readFileSync(new URL("../../shared/attempt-activity.js", import.meta.url), "utf8");
  vm.runInContext(activitySource + section("formatMillionths","formatAmount")
    + section("usageCpuTime","machineUsageButton") + "globalThis.activityView = attemptActivity;", ctx);
  const fields = usage => Object.fromEntries(ctx.activityView.gpuUsageFields(
    {resources:{gpus:1},gpu_usage:usage}, ctx.usageCpuTime));
  const sample = {uuid:"test",allocated_us:3000000,covered_us:2000000,active_pct_us:32000001};
  const activity = "Estimated GPU-active time";
  assert.equal(fields(sample)["Allocated GPU time"], "3 s");
  assert.equal(fields(sample)[activity], "0.32000001 s over measured intervals");
  assert.equal(fields(sample)["Telemetry coverage"], "2 s measured · 1 s unknown");
  assert.equal(fields({...sample,covered_us:0,active_pct_us:0})[activity], "Unknown");
  assert.equal(fields({...sample,covered_us:3000000,active_pct_us:0})[activity], "0 s");
  assert.equal(fields(null)[activity],"Not recorded");
  assert.equal(fields({...sample,active_pct_us:-1})["GPU telemetry"],"Invalid measurement");
});

test("owner jobs require credits even if their runtime is qualified", () => {
  const dispatchProfiles = {"runsc-nvidia-v1": {qualified:true}};
  const ctx = vm.createContext({templates:[],dispatchProfiles});
  vm.runInContext(section("gpuProfileIssue","showTemplateInfo").split("const wavInputHelp")[0],ctx);
  for (const gpus of [0, 1]) {
    assert.match(ctx.gpuDraftIssue({resources:{gpus},quote:{asset:"owner"}}),/credit reservation/);
  }
});

test("fixed GPU results need explicit support, an eligible workload and no time rates or retries", () => {
  const profile = {qualified:true};
  const ctx = vm.createContext({templates:[],dispatchProfiles:{"runsc-nvidia-v1":profile}});
  vm.runInContext(section("gpuProfileIssue","showTemplateInfo").split("const wavInputHelp")[0],ctx);
  const job = {template:"vector-add", template_version:1, resources:{gpus:1}, quote:{asset:"contribution", gpu_board:{}, gpu_overflow:{}}, retries:0};
  ctx.changeFunding(job);
  assert.equal(job.quote.meter,"gpu-result-v1");
  assert.equal(job.quote.budget,1_000_000);
  assert.equal(job.quote.gpu_board,undefined);
  assert.equal(job.quote.gpu_overflow,undefined);
  assert.match(ctx.gpuDraftIssue(job),/pool with fixed-price GPU results enabled/);
  profile.gpu_results = true;
  assert.equal(ctx.gpuDraftIssue(job),"");
  assert.match(ctx.gpuDraftIssue({...job,retries:1}),/zero/);
  assert.match(ctx.gpuDraftIssue({...job,template:"embeddings"}),/pool with fixed-price GPU results enabled/);
  assert.match(ctx.gpuDraftIssue({...job,template_version:2}),/pool with fixed-price GPU results enabled/);
  for (const change of [{cpu_rate:1},{gpu_rate:1},{meter:"cpu+gpu-active-v2"}]) {
    assert.match(ctx.gpuDraftIssue({...job,quote:{...job.quote,...change}}),/fixed GPU/);
  }
  assert.match(ctx.gpuDraftIssue({...job,quote:{...job.quote,asset:"purchased-usd"}}),/credit reservation/);
  assert.match(ctx.gpuDraftIssue({...job,timeout_s:181}),/180/);
});

test("credit drafts request a one-credit minimum per job", () => {
  const fields = {"job-budget":{value:"0.999999"},"job-asset":{value:"contribution"}};
  const ctx = vm.createContext({el:id => fields[id]});
  vm.runInContext(section("changeFunding","gpuDraftIssue") + section("parseDecimalPrice","parseJobJson") + section("readPriceField","priceFieldIssue"),ctx);
  const job = {resources:{gpus:0},quote:{asset:"contribution"}};
  ctx.changeFunding(job);
  assert.equal(job.quote.meter,"cpu-v3");
  assert.equal(job.quote.budget,1_000_000);
  const field = {key:"budget",id:"job-budget",maximum:9_223_372_036_854_775_807n};
  assert.match(ctx.readPriceField(field).error,/1 credit/);
  fields["job-budget"].value = "1";
  assert.equal(ctx.readPriceField(field).error,"");
});

function machineControls(bindings = {}) {
  const script = readFileSync(new URL("../../web/machine.js", import.meta.url), "utf8");
  const ctx = vm.createContext(bindings);
  vm.runInContext(script.slice(script.indexOf("function gpuTaskLimit("), script.indexOf("function sharingEditor(")), ctx);
  return ctx;
}

test("an online owner-only machine needs local credit opt-in", () => {
  const script = readFileSync(new URL("../../web/machine.js", import.meta.url), "utf8");
  const ctx = vm.createContext({
    consoleUnreachable: false,
    failed: false,
    coordinatorContact: () => ({label: "Recent contact"}),
  });
  vm.runInContext(script.slice(script.indexOf("function readiness("), script.indexOf("const readinessActions")), ctx);
  const snapshot = {
    local_mode: "enabled",
    inside_hours: true,
    tasks: [],
    runtime: {profiles: ["runsc-cpu-v1"]},
    policy: {
      pools: ["test"],
      organizations: ["buyer"],
      templates: ["line-stats"],
      profiles: ["runsc-cpu-v1"],
      concurrency: 1,
      assets: ["owner"],
    },
  };
  const [title, , tone, action] = ctx.readiness(snapshot);
  assert.equal(title, "Credit sharing disabled");
  assert.equal(tone, "warning");
  assert.equal(action, "policy");
  snapshot.policy.assets = ["contribution"];
  assert.equal(ctx.readiness(snapshot)[0], "Accepting eligible work");
  snapshot.local_mode = "paused";
  assert.equal(ctx.readiness(snapshot)[0], "Paused");
});

test("machine GPU limits respect selected devices, host ceiling and task slots", () => {
  const {gpuTaskLimit} = machineControls();
  const limit = (gpus, concurrency, selected, requested) =>
    gpuTaskLimit({limits:{gpus},concurrency}, selected, requested).limit;
  assert.equal(limit(0, 8, 2, 2), 0);
  assert.equal(limit(2, 8, 0, 2), 0);
  assert.equal(limit(2, 1, 2, 2), 1);
  assert.equal(limit(1, 8, 2, 2), 1);
  assert.equal(limit(2, 8, 1, 2), 1);
  assert.equal(limit(2, 8, 2, 2), 2);
  assert.equal(limit(64, 64, 64, 64), 32);
});

test("checking more GPUs preserves a single slot until explicitly changed", () => {
  const make = () => ({
    children: [],
    append(...nodes) { this.children.push(...nodes); },
    replaceChildren() { this.children = []; },
    setAttribute() {},
  });
  const {gpuTaskSelector} = machineControls({make, Option: class Option { constructor(text) { this.text = text; } }});
  const group = make();
  const update = gpuTaskSelector(group, {limits:{gpus:2},concurrency:2}, 1);
  const select = group.children[0].children[0];
  assert.equal(update(2), 1);
  assert.deepEqual(select.children.map(option => option.text), ["1", "2"]);
  select.value = "2";
  assert.equal(update(2), 2);
  assert.equal(update(1), 1);
  assert.equal(update(2), 1);
  assert.equal(update(0), 0);
  assert.equal(select.disabled, true);
  assert.equal(update(1), 1);
  assert.equal(select.disabled, false);
});
