// Loopback-only demo with in-memory fixtures. No production API is contacted.
import {createServer} from "node:http";
import {readFile} from "node:fs/promises";
import {fileURLToPath} from "node:url";
import {resolve} from "node:path";
import {createHash,randomUUID} from "node:crypto";

const server = fileURLToPath(new URL("../crates/compute-server/src/console/",import.meta.url));
const clientRoot = process.argv[2] ?? fileURLToPath(new URL("../../client/",import.meta.url));
const client = resolve(clientRoot,"crates/compute-client/src/ui");
const port = Number(process.argv[3] ?? 18956);
function credentialRows(table) {
  return [true, false].map((revocable, i) => ({
    revocable, version: String(81+i),
    values: {
      account:memberships[0].values.account, management_id:randomUUID(), scope:"consumer",
      issued_at:new Date().toISOString(), expires:new Date(Date.now()+(revocable?1:-1)*600000).toISOString(),
      ...(table==="tokens" && {consumed:"false"}),
    }
  }));
}
const memberships=[{values:{account:randomUUID(),pool:"research"},version:"100"}];
const databaseEvents=[{
  sequence:"1",event:"console.membership_changed",entity:memberships[0].values.account,
  created:new Date().toISOString(),details:{
    source:"operator_cli",database_login:"demo-operator",table:"pool_members",
    pool:memberships[0].values.pool,granted:true,changed:true,
  },
}];
const credentials=new Map(["tokens","console_sessions"].map(name => [name,credentialRows(name)]));
const account="82062498-9180-4cc2-af07-65c8ad5e2d11";
const workshopAccount = randomUUID();
const worker="64d7b888-9bbb-41e2-9fbb-76f66aa9913a";
const attempt="ca90a522-b280-4dfe-b8d9-9c7690fb6cb9";
const completedAttempt="fdafe831-8b79-4821-ae5d-96841e294ea6";
const failedInvestigationAttempt="cd1dbf4e-8d56-4a33-9180-dfeffb602770";
const olderInvestigationAttempt="c5727245-23e8-4f83-ab45-5239a4b41120";
const resultBytes=Buffer.from('{"lines":3,"words":12,"input_bytes":83}\n');
const resultDigest=createHash("sha256").update(resultBytes).digest("hex");
let latestBatch = null;
const pickupReceiptId = "ee767510-75dd-46ba-8981-580a87d2cb9e";
const pickupJobs = [90,30,60].map((minutes,index) => {
  const job = `5e58414d-c638-4070-ba40-e99bfd00000${index}`;
  const bytes = Buffer.from(JSON.stringify({fixture:index + 1}));
  const sha = createHash("sha256").update(bytes).digest("hex");
  const attempt = randomUUID();
  const deadline = new Date(Date.now() + minutes * 60000).toISOString();
  return {job,bytes,sha,attempt,deadline,label:`Sample ${index + 1}`,outputReady:true};
});
const pickupReceipt = {id:pickupReceiptId,name:"Overnight samples",revision:1,total:3,accepted:3,retryable:0,
  records:pickupJobs.map(({job,label}) => ({label,request_id:randomUUID(),status:"accepted",result:{job}}))};
let pickupRecord;
let pickupInterrupt = true;
let loseNextBatchConfirmation = false;
const batchReceipts = new Map();
const batchRequests = new Map();
const batchSchedules = new Map();
const jobId="ed6b44f9-8217-44a2-acf1-f1259a75c1b2";
const queuedInvestigationJob="88c3adc7-e29d-4d94-b2af-dc55d62187e9";
const scheduleId="1421d5ad-1074-4c15-9abc-75bc785fd38c";
const enabledInput=createHash("sha256").update("synthetic test input\n").digest("hex");
const registeredInputs = Array.from({length: 26}, (_, index) => ({
  sha256: createHash("sha256").update(`Synthetic registered input ${index + 1}\n`).digest("hex"),
  bytes: Buffer.byteLength(`Synthetic registered input ${index + 1}\n`),
})).sort((a, b) => a.sha256.localeCompare(b.sha256));
const firstRunInputs = new Map();
const firstRunJobs = [];
const demoPools = [
  {name:"demo",membership:true,own_machines:true},
  {name:"quiet-cpu",membership:true,own_machines:false},
  {name:"studio-cpu",membership:true,own_machines:false},
];
const copySources = new Map();
const definitions=new Map([[jobId,{
  version:1,template:"line-stats",template_version:1,
  tasks:Array.from({length:4},()=>({input_sha256:enabledInput,parameters:{kind:"line-stats"}})),
  concurrency:2,retries:0,timeout_s:180,max_start_delay_s:120,pool:"demo",isolation:"runsc-cpu-v1",
  resources:{cpu_millis:1000,ram_mib:256,scratch_mib:8,gpus:0},max_output_bytes:2048,
  quote:{asset:"owner",meter:"cpu-v1",cpu_rate:0,gpu_rate:0,budget:0},
}]]);
const now=()=>new Date().toISOString();
const blockedBatchFinding = (funding) => ({
  pending_reason: funding
    ? "The available balance for this job’s payment method could not cover the next attempt’s reservation."
    : "The last checked provider’s local policy denied this job.",
  pending_reason_code: funding ? "insufficient_available_funds" : "provider_policy_denied",
  pending_reason_since: now(),
  pending_funding: funding ? {
    asset: "purchased-usd",
    required_base_units: "12500000",
    remaining_base_units: "4250000",
  } : null,
});
const future=()=>new Date(Date.now()+86400000).toISOString();
const dayMs = 86_400_000;
function civilClock(timezone) {
  const formatter = new Intl.DateTimeFormat("en-CA", {
    timeZone:timezone, year:"numeric", month:"numeric", day:"numeric",
    hour:"numeric", minute:"numeric", hourCycle:"h23",
  });
  return instant => {
    const parts = Object.fromEntries(formatter.formatToParts(instant).map(({type,value}) => [type,Number(value)]));
    return Date.UTC(parts.year,parts.month-1,parts.day,parts.hour,parts.minute);
  };
}
function civilCandidates(wallClock, localInstant) {
  const candidates = [-dayMs,0,dayMs].map(delta => {
    const sample = wallClock + delta;
    return wallClock - (localInstant(sample) - sample);
  }).filter(instant => localInstant(instant) === wallClock);
  return [...new Set(candidates)].sort((left,right) => left - right);
}
function resolveScheduleTime({date,time,timezone}) {
  const local = civilClock(timezone);
  const civil = `${date}T${time}:00`;
  const wallClock = Date.parse(civil + "Z");
  if (!Number.isFinite(wallClock) || new Date(wallClock).toISOString() !== civil + ".000Z") {
    throw Error("invalid local time");
  }
  return civilCandidates(wallClock,local).map(instant => {
    const minutes = (wallClock - instant) / 60_000;
    if (!minutes) return civil + "Z";
    const absolute = Math.abs(minutes);
    const pad = value => String(value).padStart(2,"0");
    return `${civil}${minutes < 0 ? "-" : "+"}${pad(Math.floor(absolute / 60))}:${pad(absolute % 60)}`;
  });
}
function previewSchedule(timing) {
  if (timing.kind === "once") {
    const instant = new Date(timing.at);
    return instant > new Date() ? [instant.toISOString()] : [];
  }
  // The demo supports the guided presets. The Rust coordinator handles arbitrary cron.
  const preset = /^(\d{1,2}) (\d{1,2}) \* \* (\*|MON-FRI|SUN|MON|TUE|WED|THU|FRI|SAT|[1-7])$/i.exec(timing.expression ?? "");
  if (!preset) return [future()];
  const now = Date.now();
  const [,minute,hour,days] = preset;
  const localInstant = civilClock(timing.timezone);
  const localToday = Math.floor(localInstant(now) / dayMs) * dayMs;
  const result = [];
  const names = ["SUN","MON","TUE","WED","THU","FRI","SAT"];
  for (let day = 0; day <= 77 && result.length < 10; day++) {
    const wallClock = localToday + day * dayMs + Number(hour) * 3_600_000 + Number(minute) * 60_000;
    const weekday = new Date(wallClock).getUTCDay();
    const matches = days === "*" || (days.toUpperCase() === "MON-FRI" && weekday >= 1 && weekday <= 5) ||
      (Number(days)-1 === weekday) || days.toUpperCase() === names[weekday];
    if (!matches) continue;
    const [first] = civilCandidates(wallClock,localInstant);
    if (first > now) result.push(new Date(first).toISOString());
  }
  return result;
}

const countTaskStates = tasks => tasks.reduce((states, {state}) => {
  states[state] = (states[state] ?? 0) + 1;
  return states;
}, {});
const limits={cpu_millis:2000,ram_mib:4096,scratch_mib:8192,gpus:0};
const templates=[
  {kind:"line-stats",version:1,publisher:"Demo publisher",license:"Apache-2.0",
    image:"registry.example.invalid/pool/text-statistics@sha256:"+"a".repeat(64),max:limits,timeout_s:180,output_bytes:2048},
  {kind:"wav-flac",version:1,publisher:"Demo publisher",license:"Apache-2.0",
    image:"registry.example.invalid/pool/wav-flac@sha256:"+"b".repeat(64),max:limits,timeout_s:180,output_bytes:4096},
  {kind:"vector-add",version:1,publisher:"Demo publisher",license:"Apache-2.0",
    image:"registry.example.invalid/pool/vector-add@sha256:"+"c".repeat(64),max:{...limits,gpus:1},timeout_s:90,output_bytes:2048},
].map(item=>({payload:JSON.stringify(item)}));
const exampleJob={job:jobId,template:"line-stats",created:now(),task_count:4,task_states:{leased:1,awaiting_delivery:1,failed:1,queued:1},
  scheduled:false,pending_reason:"Waiting for a compatible provider"};
const archivedJob = "ed6b44f9-8217-44a2-acf1-f1259a75c1b3";
const historyTime = Date.parse("2026-08-10T00:00:00Z");
const historyJobs = Array.from({length:105}, (_, index) => ({
  job: index === 104 ? archivedJob : `00000000-0000-4000-8000-${String(index + 1).padStart(12,"0")}`,
  template: index === 104 ? "embeddings" : "line-stats",
  custom_label: index === 104 ? "Archive embedding review" : index === 103 ? "Older stalled CPU job" : `Daily summary ${index + 1}`,
  created: new Date(historyTime - index*86_400_000).toISOString(),
  task_count: 1, task_states: index === 104 ? {accepted:1} : index === 103 ? {failed:1} : {queued:1}, scheduled: index === 104,
}));
const jobs=[exampleJob];
const providerStarted = Date.now() - 30_000;
const providerTime = offset => new Date(providerStarted + offset).toISOString();
const exampleResult={task:randomUUID(),shard:1,state:"awaiting_delivery",attempt:completedAttempt,receipt:{cpu_us:2500000,output_bytes:resultBytes.length},output_sha256:"d".repeat(64),download_until:future(),can_download:true};
const tasks=new Map([[jobId,[
  {task:randomUUID(),shard:0,state:"leased",attempt_state:"started",attempt,started_at:providerTime(0),reconnect_until:providerTime(120_000),attempt_history:[attempt]},
  exampleResult,
  {task:randomUUID(),shard:2,state:"failed",relocations:1,previous_attempt_state:"termination_unconfirmed",attempt_history:[randomUUID(),randomUUID()]},
  {task:randomUUID(),shard:3,state:"queued",pending_reason:"Waiting for an eligible provider"},
]]]);
for (const job of historyJobs) {
  tasks.set(job.job,[{task:randomUUID(),shard:0,state:Object.keys(job.task_states)[0]}]);
}
const wallets=[{asset:"contribution",balance_base_units:"14500000",reserved_base_units:"3500000",available_base_units:"11000000",
  credit_activity:{registration_bonus_base_units:"0",granted_base_units:"15000000",earned_base_units:"1250000",spent_base_units:"1750000"}},
  {asset:"purchased-usd",balance_base_units:"25000000",reserved_base_units:"0",available_base_units:"25000000"}]
  .map((wallet,index) => {
    const checked = new Date();
    return {...wallet, spending_allowances:{
      observed_at:checked.toISOString(),
      daily:{cap_base_units:"18000000",remaining_base_units:index ? "18000000" : "14375000",
        resets_at:new Date(Date.UTC(checked.getUTCFullYear(),checked.getUTCMonth(),checked.getUTCDate()+1)).toISOString()},
      monthly:{cap_base_units:"75000000",remaining_base_units:index ? "75000000" : "69375000",
        resets_at:new Date(Date.UTC(checked.getUTCFullYear(),checked.getUTCMonth()+1,1)).toISOString()},
    }};
  });
const usage = [
  {attempt:completedAttempt,job:jobId,workload:"line-stats",issued:new Date(Date.now() - 20_000).toISOString(),role:"consumer",
    state:"accepted",cpu_us:2500000,charge_base_units:"125000",hold_state:"settled",
    reserved_base_units:"800000",released_base_units:"675000",cpu_carry_in:"500000",cpu_carry_out:"500000",
    tariff:{asset:"contribution",meter:"cpu-v2",cpu_rate:50000},resources:limits},
  {attempt:randomUUID(),job:randomUUID(),workload:"wav-flac",issued:now(),role:"provider",
    state:"accepted",cpu_us:4000000,charge_base_units:"100000",hold_state:"settled",
    reserved_base_units:"500000",released_base_units:"400000",
    tariff:{asset:"purchased-usd",meter:"cpu-v1",cpu_rate:25000},resources:limits},
  {attempt:randomUUID(),job:jobId,workload:"line-stats",issued:now(),role:"consumer",
    state:"awaiting_delivery",cpu_us:2500000,charge_base_units:"0",hold_state:"held",
    reserved_base_units:"800000",released_base_units:null,
    tariff:{asset:"contribution",meter:"cpu-v1",cpu_rate:50000},resources:limits},
  {attempt:randomUUID(),job:jobId,workload:"line-stats",issued:now(),role:"consumer",
    state:"completed_uncollected",cpu_us:2500000,charge_base_units:"0",hold_state:"released",
    reserved_base_units:"800000",released_base_units:"800000",
    tariff:{asset:"contribution",meter:"cpu-v1",cpu_rate:50000},resources:limits},
  {attempt:randomUUID(),job:jobId,workload:"vector-add",issued:now(),role:"consumer",state:"failed",
    cpu_us:null,charge_base_units:"0",hold_state:null,tariff:{asset:"owner",meter:"cpu+gpu-active-v1"},
    resources:{...limits,gpus:1}},
];

usage[4].gpu_memory_failure = {code:"gpu_memory_exhausted",attempt:usage[4].attempt,
  vram_gib:16,usable_vram_mib:16303,gpu_coverage_us:0,gpu_active_pct_us:0,
  outcome:"retry_deadline",billing_status:"released",charge_base_units:"0",asset:"owner"};
const adminHoldBeforeMeasurement = {...usage[2],attempt:randomUUID(),state:"leased",cpu_us:null};
const adminUsage = [adminHoldBeforeMeasurement, ...usage, {...usage[2],attempt:randomUUID(),hold_state:null,reserved_base_units:null}];
const usageSearchRows = [...usage, ...Array.from({length:6}, (_, index) => ({
  ...usage[1], attempt:randomUUID(), job:randomUUID(),
  issued:new Date(Date.UTC(2026,10,index + 1)).toISOString(),
})), {
  ...usage[0], job:pickupJobs[2].job, attempt:pickupJobs[2].attempt,
  job_label:pickupJobs[2].label, issued:"2026-11-06T14:00:00Z",
}, {
  ...usage[1], job:randomUUID(), attempt:randomUUID(), issued:"2026-11-02T14:00:00Z",
  charge_base_units:"40000", tariff:{asset:"contribution",meter:"cpu-v1",cpu_rate:10000},
}];
const usageStarted = new Date(Date.parse(usage[0].issued) + 2000).toISOString();
const usageAvailable = new Date(Date.parse(usageStarted) + 2500).toISOString();
Object.assign(usage[0],{started_at:usageStarted,result_available_at:usageAvailable});
const usageActivity = {
  assigned:usage[0].issued,started:usageStarted,output_available:usageAvailable,
  transfer_observed:new Date(Date.parse(usageAvailable) + 6500).toISOString(),
  "result.received":new Date(Date.parse(usageAvailable) + 7500).toISOString(),
};


const providers=[
  {owner:"North Lab",mine:true,providers:1,online_providers:1,cpu_millis:12000,online_cpu_millis:12000,gpus:0,online_gpus:0,ram_mib:32768,online_ram_mib:32768,scratch_mib:8192,online_scratch_mib:8192},
  {owner:"Workshop",mine:false,providers:2,online_providers:0,cpu_millis:8000,online_cpu_millis:0,gpus:2,online_gpus:0,ram_mib:16384,online_ram_mib:0,scratch_mib:4096,online_scratch_mib:0},
];
const dispatchProfiles = {
  "runsc-cpu-v1":{qualified:true},
  "runsc-nvidia-v1":{qualified:false,reason:"GPU dispatch requires a qualified NVIDIA sandbox, device configuration, and usage meter."},
};
const capacity={providers,sampled_at:now(),online_window_seconds:30,next:null,dispatch_profiles:dispatchProfiles,
  totals:{providers:3,online_providers:1,cpu_millis:20000,online_cpu_millis:12000,gpus:2,online_gpus:0,ram_mib:49152,online_ram_mib:32768}};
const fleetMachines = [
  {provider:worker,owner_account:account,owner:"North Lab",online:true,advertised:true,reserved:true,
    label:"North render desk",
    fleet_state:"offering",reserved_attempts:1,offer_seen_at:now(),offer_pools:["demo"],
    cpu_millis:12000,gpus:0,ram_mib:32768,scratch_mib:8192,last_seen:now(),
    capacity_review:{review_state:"approved",reported_at:now(),
      offered:{cpu_millis:12000,ram_mib:32768,scratch_mib:8192},
      detected:{cpu_millis:16000,ram_mib:49152,scratch_mib:16384},
      approved:{cpu_millis:12000,ram_mib:32768,scratch_mib:8192},
      selected_gpus:[],detected_gpus:[]},
    allocated_cpu_millis:2000,allocated_ram_mib:4096,allocated_scratch_mib:256,allocated_gpus:0},
  {provider:randomUUID(),owner_account:account,owner:"North Lab",online:false,advertised:true,revoked:true,
    fleet_state:"revoked",reserved_attempts:0,cpu_millis:16000,gpus:1,ram_mib:32768,scratch_mib:8192,last_seen:null},
  {provider:randomUUID(),owner_account:workshopAccount,owner:"Workshop",online:true,advertised:true,
    fleet_state:"paused",reserved_attempts:0,cpu_millis:4000,gpus:1,ram_mib:8192,scratch_mib:2048,
    last_seen:now(),offer_seen_at:now(),offer_pools:[]},
  {provider:randomUUID(),owner_account:workshopAccount,owner:"Workshop",online:true,advertised:true,
    label:"Workshop build machine",fleet_state:"low_disk",reserved_attempts:0,cpu_millis:6000,gpus:0,
    ram_mib:8192,scratch_mib:1024,last_seen:now(),offer_seen_at:now(),offer_pools:[]},

  {provider:randomUUID(),owner_account:workshopAccount,owner:"Workshop",online:true,advertised:true,
    label:"Workshop recovery machine",fleet_state:"local_recovery",reserved_attempts:0,cpu_millis:2000,gpus:0,
    ram_mib:4096,scratch_mib:1024,last_seen:now(),offer_seen_at:now(),offer_pools:[]},
  {provider:randomUUID(),owner_account:workshopAccount,owner:"Workshop",online:true,advertised:true,
    label:"Workshop sandbox machine",fleet_state:"runtime_unavailable",reserved_attempts:0,
    cpu_millis:4000,gpus:0,ram_mib:8192,scratch_mib:1024,admission_block_at:now(),
    offer_seen_at:new Date(Date.now() - 300000).toISOString(),offer_pools:[]},

  ...Array.from({length:52},(_, index) => ({provider:randomUUID(),owner_account:workshopAccount,
    owner:index === 51 ? "Remote workshop" : "Workshop",online:false,advertised:true,
    label:index === 51 ? "Offline encode GPU 52" : null,
    fleet_state:index === 0 ? "never_seen" : "offline",reserved_attempts:0,cpu_millis:4000,gpus:1,
    ram_mib:8192,scratch_mib:2048,last_seen:index === 0 ? null : new Date(Date.now() - 3600000).toISOString()})),
];
function demoFleet({owner,id,state,after,q,includeRecords=true} = {}) {
  const sampledAt = now();
  const machines = fleetMachines
    .filter(node => (!owner || node.owner_account === owner) && (!id || node.provider === id))
    .map(node => node.online ? {...node,last_seen:sampledAt,
      offer_seen_at:node.fleet_state === "runtime_unavailable" ? node.offer_seen_at : sampledAt} : node);
  const matching = machines.filter(node => {
    if (q && ![node.label,node.provider,node.owner].some(value => value?.toLowerCase().includes(q.toLowerCase()))) return false;
    if (state === "offering") return node.fleet_state === state;
    if (state === "offline") return !node.revoked && !node.online;
    if (state === "restricted") return ["paused","low_disk","local_recovery","runtime_unavailable"].includes(node.fleet_state);
    if (state === "reserved") return node.reserved;
    if (state === "revoked") return node.revoked;
    return true;
  });
  const start = after ? matching.findIndex(node => node.provider === after) + 1 : 0;
  const rows = matching.slice(start, start + 50);
  const total = (nodes, prefix="") => {
    const resources = ["cpu_millis","gpus","ram_mib","scratch_mib"];
    return {providers:nodes.length,...Object.fromEntries(resources.map(key =>
      [key,nodes.reduce((sum,node) => sum + (node[prefix + key] ?? 0),0)]))};
  };
  const online = machines.filter(node => node.online);
  return {
    sampled_at:sampledAt,online_window_seconds:30,
    next:includeRecords && matching.length > start + 50 ? rows.at(-1).provider : null,
    records:includeRecords ? rows : [],
    summary:{registered:total(machines.filter(node => !node.revoked)),online:total(online),
      allocated:total(machines.filter(node => node.reserved),"allocated_"),
      unreserved:total(online.filter(node => node.fleet_state === "offering" && !node.reserved))},
  };
}

const policy={revision:1,limits,concurrency:4,pools:["demo"],organizations:[account],templates:["line-stats/1","wav-flac/1"],
  gpu_uuids:[], profiles:["runsc-cpu-v1"],assets:["owner","contribution"],paused:false,timezone:"America/Vancouver",
  finish_before_close:true,max_seconds:180,windows:[{weekdays:[1,2,3,4,5],start:"22:00:00",end:"06:00:00"}],
  date_exceptions:[{from:"2026-12-24",through:"2026-12-26"}]};
let mode="enabled";
let admissionRevision=randomUUID();
let localStopPending = false;
let selection=null;
let selectionRevision="initial";
let machineCondition = 'no-contact';
const machine=()=>{
  const slots=selection?.cpu_workers;
  const {count,cpu_millis,ram_mib,scratch_mib}=slots ?? {};
  const perSlot=slots ? {cpu_millis,ram_mib,scratch_mib,gpus:0} : selection?.limits ?? limits;
  const shared=slots ? {cpu_millis:count*cpu_millis,ram_mib:count*ram_mib,scratch_mib:count*scratch_mib,gpus:0} : perSlot;
  const restrictions = new Map(selection?.window_overrides?.map(rule => [rule.index, rule]));
  const allDates = [...policy.date_exceptions, ...(selection?.date_exceptions ?? [])];
  const snapshot = {node:worker,sampled_at:now(),local_mode:mode,admission_revision:mode==="enabled" ? null : admissionRevision,policy:selection ? {...policy,...selection,limits:perSlot,concurrency:count ?? 1,windows:selection.windows.map(index=>({...policy.windows[index],...restrictions.get(index)}))}:policy,
    ceiling:policy,policy_sha256:"f".repeat(64),selection,selection_revision:selectionRevision,invalid_selection:false,inside_hours:true,next_change:future(),last_coordinator_contact:null,
  capacity_check:{matches_offer:true,offered:shared,
    detected:{cpu_millis:16000,ram_mib:49152,scratch_mib:16384},
    usable:{cpu_millis:16000,ram_mib:32768,scratch_mib:8192}},
  runtime:{arch:"x86_64",limits:shared,profiles:["runsc-cpu-v1"],gpu_uuids:[]},
  tasks:[{job:jobId,attempt,template:"line-stats",resources:limits,gpu_uuids:[],
    state:mode==="stopped" ? (localStopPending ? "termination_unconfirmed" : "stopped") : "in_progress"}]  };
  snapshot.attempt_journals = {
    acknowledged: Number(machineCondition === "cleanup-pending"),
    unreadable: machineCondition === "unreadable-attempts" ? 2 : 0,
    unreconciled: Number(machineCondition === "reconciling-attempts"),
  };
  if (machineCondition === "reconciling-attempts") snapshot.tasks[0].state = "reconciliation_pending";
  if (machineCondition !== "no-contact") snapshot.last_coordinator_contact = snapshot.sampled_at;
  if (machineCondition === "outside-hours") {
    snapshot.inside_hours = false;
    const opens = restrictions.has(0) ? "23:30:00" : "22:00:00";
    snapshot.next_change_local = snapshot.policy.windows.length ? "2026-12-07T" + opens + "-08:00" : null;
    snapshot.next_change = snapshot.next_change_local && new Date(snapshot.next_change_local).toISOString();
  }
  if (machineCondition === "overnight-overlap") {
    snapshot.policy = {...snapshot.policy, concurrency:2, windows:[
      {weekdays:[1],start:"22:00:00",end:"08:03:00"},
      {weekdays:[2],start:"08:02:00",end:"11:00:00"},
    ]};
    snapshot.next_change = "2026-12-08T18:00:00Z";
    snapshot.next_change_local = "2026-12-08T11:00:00-07:00";
    snapshot.finish_by_local = "2026-12-08T08:03:00-07:00";
  }
  if (machineCondition === "runtime-unavailable" || machineCondition === "image-unavailable") {
    snapshot.runtime = null;
    snapshot.runtime_issue = machineCondition === "image-unavailable" ? "workload_image" : "qualification";
  }
  if (machineCondition === "ready") snapshot.policy = {...snapshot.policy,concurrency:2};
  if (machineCondition === "contact-delayed") snapshot.last_coordinator_contact = providerTime(-60_000);
  if (machineCondition === "waiting-for-report") {
    snapshot.policy = {...snapshot.policy,concurrency:1};
    snapshot.tasks[0].state = "report_pending";
  }
  if (machineCondition === "permissions") snapshot.policy = {...snapshot.policy,pools:[]};
  snapshot.policy = {...snapshot.policy,date_exceptions:allDates};
  snapshot.availability_date = "2026-12-07";
  snapshot.date_exception_limit = 24;
  snapshot.date_exception_active = allDates.some(range => range.from <= snapshot.availability_date && snapshot.availability_date <= range.through);
  if (snapshot.date_exception_active) {
    snapshot.inside_hours = false;
    snapshot.next_change_local = "2026-12-10T00:00:00-08:00";
    snapshot.next_change = new Date(snapshot.next_change_local).toISOString();
    snapshot.finish_by_local = null;
  }
  return snapshot;
};
const scheduled=[{id:scheduleId,template:"line-stats",kind:"cron",timezone:"America/Vancouver",paused:false,next_at:future(),revision:1}];
const scheduleMatches = (row, query) => {
  const workload = {"line-stats":"Text statistics","wav-flac":"WAV to FLAC conversion"}[row.template];
  return !query || [row.label,row.id,row.template,workload].some(value => value?.toLowerCase().includes(query));
};
const scheduleRuns = new Map();
const scheduleControlFaults = new Map();
const scheduleControlRevision = schedule => schedule.control_revision ?? "1";
function advanceScheduleControl(schedule) {
  schedule.control_revision = (BigInt(scheduleControlRevision(schedule)) + 1n).toString();
}
function interruptScheduleResponse(res) {
  res.writeHead(200, {"Content-Type":"application/json","Content-Length":64});
  res.write('{"updated":', () => res.destroy());
}
const jobOrigins = new Map();
const savedResultCopies = new Set();
const checkoutOrders = new Map();
const checkoutRequests = [];
let checkoutFixture = false;
const checkoutAccount = "fa949341-eee9-47c9-9e8d-8aefd1663801";
const savedSchedule = {
  job: {...definitions.get(jobId),quote:{asset:"contribution",meter:"cpu-v1",cpu_rate:30,gpu_rate:0,budget:JSON.rawJSON("9223372036854775805")}},
  timing:{kind:"cron",expression:"0 9 * * 1",timezone:"America/Vancouver"},
  options:{max_active_runs:1,catch_up_count:0,catch_up_age_s:0},
};
const exactBudget = (bytes, select) => select(JSON.parse(bytes.toString(), (key, value, context) =>
  key === "budget" && typeof value === "number" ? context.source : value));
const replays=new Map();
const savedClientSubmissions=new Map();
let savedWebSubmission;
const postRequest=(request, key, schedule=false, jobList=jobs)=> {
  if (replays.get(key)?.withdrawn) throw Error("The request was withdrawn.");
  if (replays.has(key)) return replays.get(key);
  const label = request.definition ? request.label : null;
  if (label === "Demo declined input") {
    const rejection = {state:"rejected",reason:"missing_inputs",message:"An input is unavailable. Select or register the input again."};
    replays.set(key,rejection);
    return rejection;
  }
  const payload = request.definition ?? request;
  const id=randomUUID();
  const definition=schedule ? payload.job : payload;
  if (schedule) {
    scheduled.unshift({id,label,kind:payload.timing.kind,template:definition.template,paused:false,
      next_at:future(),timezone:payload.timing.timezone,revision:1});
    batchSchedules.set(id,payload);
  } else {
    jobList.unshift({job:id,template:definition.template,task_count:definition.tasks.length,
      task_states:{queued:definition.tasks.length},scheduled:false,created:now(),custom_label:label});
    definitions.set(id,definition);
    tasks.set(id,definition.tasks.map((item,shard)=>({task:randomUUID(),shard,state:"queued",pending_reason:"Simulated in this demo"})));
  }
  const result=schedule ? {schedule:id} : {job:id};
  replays.set(key,result);
  return result;
};
const demoTokens=new Map();
const demoSessions = new Map();
function browserSessions(key, admin) {
  if (!demoSessions.has(key)) {
    const time = minutes => new Date(Date.now() + minutes * 60_000).toISOString();
    const sessions = [
      {id:randomUUID(),current:true,method:"password",issued_at:time(-1),expires:time(14)},
      {id:randomUUID(),current:false,method:"password",issued_at:time(-4),expires:time(11)},
    ];
    if (!admin) sessions.push({id:randomUUID(),current:false,method:"client_token",issued_at:null,expires:time(7)});
    demoSessions.set(key, sessions);
  }
  return demoSessions.get(key);
}
const invitations=[{id:randomUUID(),username:"invited-example",state:"pending",expires:future()}];
let pendingEnrollments=0;
const directory=[{account,username:"North Lab",role:"consumer",disabled:false},{account:workshopAccount,username:"Workshop",role:"consumer",disabled:true}];
let demoPairUnlocked = false;
let demoPairPhase = "details";
const staticFiles=new Map([
  ["/",[server,"index.html"]],["/admin/",[server,"index.html"]],["/admin",[server,"index.html"]],["/operator-demo/",[server,"index.html"]],["/intro/",[server,"index.html"]],
  ["/job-history-demo/",[server,"index.html"]],["/empty/",[server,"index.html"]],
  ["/session-demo/",[server,"index.html"]],["/session-demo/sign-in/",[server,"index.html"]],
  ["/auth-demo/",[server,"index.html"]],
  ["/token-demo/",[server,"index.html"]],["/audit-demo/",[server,"index.html"]],
  ["/console.css",[server,"app.css"]],["/console.js",[server,"app.js"]],
  ["/server-signin.js",[server,"generated/server-signin.js"]],
  ["/schedule-timing.js",[fileURLToPath(new URL("../vendor/compute-protocol/web/",import.meta.url)),"schedule-timing.js"]],
  ["/attempt-activity.js",[fileURLToPath(new URL("../vendor/compute-protocol/web/",import.meta.url)),"attempt-activity.js"]],
  ["/machine-directory.js",[fileURLToPath(new URL("../vendor/compute-protocol/web/",import.meta.url)),"machine-directory.js"]],
  ["/job-copy-history.js",[fileURLToPath(new URL("../vendor/compute-protocol/web/",import.meta.url)),"job-copy-history.js"]],
  ["/usage-history.js",[fileURLToPath(new URL("../vendor/compute-protocol/web/",import.meta.url)),"usage-history.js"]],
  ["/checkout-recovery.js",[fileURLToPath(new URL("../vendor/compute-protocol/web/",import.meta.url)),"checkout-recovery.js"]],
  ["/workspace.js",[server,"workspace.js"]],["/client/",[client,"index.html"]],["/client/setup/",[client,"setup.html"]],
  ["/client/job-history-demo/",[client,"index.html"]],["/client/empty/",[client,"index.html"]],
  ["/client/unlock-demo/",[client,"index.html"]],
  ["/app.css",[client,"app.css"]],["/app.js",[client,"app.js"]],
  ["/client-unlock.js",[client,"generated/client-unlock.js"]],
  ["/fflate-0.8.2.js",[client,"vendor/fflate-0.8.2.js"]],
  ["/machine",[client,"machine.html"]],["/machine/app.css",[client,"app.css"]],["/machine/app.js",[client,"machine.js"]],
  ["/examples/job-batch.json",[resolve(clientRoot,"examples"),"job-batch.json"]],
  ["/examples/tone.wav",[resolve(clientRoot,"examples"),"tone.wav"]],
  ["/examples/job.schema.json",[resolve(clientRoot,"examples"),"job.schema.json"]],
  ["/examples/job-batch.schema.json",[resolve(clientRoot,"examples"),"job-batch.schema.json"]],
]);
const media={"css":"text/css","html":"text/html","js":"application/javascript","json":"application/json","wav":"audio/wav"};
function jobNames(job) {
  const batches = [...batchReceipts.values()];
  const inherited = batches.flatMap(batch => batch.records).find(row => row.result?.job === job.job && row.label);
  return {label:job.custom_label ?? inherited?.label ?? null, custom_label:job.custom_label ?? null};
}

function readyToCollect(job,task) {
  return !job.cancelled && task.state === "awaiting_delivery" && task.can_download && Date.parse(task.download_until) > Date.now();
}
function jobProgressSnapshot(job) {
  const phases = (tasks.get(job.job) ?? []).map(task => task.state === "leased" && task.attempt_state ? {...task,state:task.stage ?? task.attempt_state} : task);
  const deadlines = phases.filter(task => readyToCollect(job,task)).map(task => task.download_until).sort();
  const startDeadlines = job.cancelled ? [] : phases.filter(task => task.state === "queued" && task.start_deadline).map(task => task.start_deadline).sort();
 return {...job,...jobNames(job),task_states:phases.length ? countTaskStates(phases) : job.task_states,ready_to_collect:deadlines.length,first_pickup_deadline:deadlines[0],first_start_deadline:startDeadlines[0]};
}
function jobTriage(job) {
  const s = job.task_states ?? {};
  const running = !job.cancelled && Boolean(s.leased || s.started || s.recovering);
  const queued = !job.cancelled && Boolean(s.queued);
  return {
    active:queued || running, running, queued,
    attention:Boolean((queued && job.pending_reason) || s.failed || s.expired || s.completed_uncollected ||
      s.recovering || s.termination_unconfirmed || s.awaiting_delivery > job.ready_to_collect),
    ready:job.ready_to_collect > 0, verified:Boolean(s.accepted),
  };
}
function jobOverview(jobs) {
  const sections = Object.fromEntries(["recent","active","attention","running","queued","ready","verified"]
    .map(key => [key,{count:0,jobs:[]}]));
  for (const job of [...jobs].sort((a,b) => b.created.localeCompare(a.created) || b.job.localeCompare(a.job)).map(jobProgressSnapshot)) {
    const flags = {recent:true,...jobTriage(job)};
    for (const [key,section] of Object.entries(sections)) {
      if (!flags[key]) continue;
      section.count++;
      if (key === "ready" || section.jobs.length < 6) section.jobs.push(job);
    }
  }
  sections.ready.jobs.sort((a,b) => a.first_pickup_deadline.localeCompare(b.first_pickup_deadline));
  sections.ready.jobs = sections.ready.jobs.slice(0,6);
  return {sampled_at:now(),sections};
}

function batchExecutionSnapshot(row, allJobs) {
  const ids = new Set(row.records.flatMap(entry => entry.status === "accepted" && entry.result?.job ? [entry.result.job] : []));
  const execution = {jobs:ids.size,in_progress:0,needs_attention:0,ready_to_collect:0,unavailable:0};
  for (const job of allJobs.filter(job => ids.has(job.job)).map(jobProgressSnapshot)) {
    ids.delete(job.job);
    const states = job.task_states;
    if (states.queued || states.leased || states.started || states.recovering || states.cancel_requested || states.termination_unconfirmed) execution.in_progress++;
    if ((!job.cancelled && states.queued && job.pending_reason) || states.failed || states.expired || states.completed_uncollected || states.recovering || states.termination_unconfirmed || states.awaiting_delivery > job.ready_to_collect) execution.needs_attention++;
    if (job.ready_to_collect) execution.ready_to_collect++;
  }
  execution.unavailable = ids.size;
  return execution;
}

function demoBatchPickup(res,url,method,body) {
  const path = url.pathname;
  const json = (data,status = 200) => res.writeHead(status,{"Content-Type":"application/json"}).end(JSON.stringify(data));
  const binary = item => res.writeHead(200,{"Content-Type":"application/octet-stream","X-Pool-Plaintext-SHA256":item.sha}).end(item.bytes);
  if (path === "/latest-batch" || path === "/batch-receipts/" + pickupReceiptId) return json(pickupReceipt);
  if (path === "/job-progress") return json(pickupJobs.filter(item => body.jobs.includes(item.job)).map(item => ({
    job:item.job,label:item.label,template:"line-stats",cancelled:false,
    task_states:{[item.outputReady ? "awaiting_delivery" : "accepted"]:1},
    ready_to_collect:Number(item.outputReady),first_pickup_deadline:item.outputReady ? item.deadline : null,
  })));
  if (path === "/result-pickup" && method === "GET") return json(pickupRecord ?? null);
  if (path === "/result-pickup/batch" && method === "POST") {
    if (body.receipt !== pickupReceiptId || !body.jobs.every(job => pickupJobs.some(item => job === item.job))) {
      return json({error:"Jobs are unavailable in this batch receipt."},404);
    }
    pickupRecord = {...body,exported:false,files:[]};
    return json({id:pickupRecord.id});
  }
  const item = pickupJobs.find(item => path === "/job/" + item.job || path === `/result/${item.sha}/${item.attempt}`);
  if (item && path.startsWith("/job/")) return json({tasks:item.outputReady ? [{
    state:"awaiting_delivery",can_download:true,shard:0,attempt:item.attempt,output_sha256:item.sha,download_until:item.deadline,
  }] : []});
  if (item && path.startsWith("/result/")) {
    if (url.searchParams.get("job") !== item.job || url.searchParams.get("pickup") !== pickupRecord?.id || !item.outputReady) {
      return json({error:"Result is unavailable."},404);
    }
    if (item === pickupJobs[2] && pickupInterrupt) {
      pickupInterrupt = false;
      return json({code:"result_transfer_interrupted",error:"Connection interrupted. Retry to resume saved chunks."},502);
    }
    item.outputReady = false;
    pickupRecord.files.push({job:item.job,task_number:1,attempt:item.attempt,bytes:item.bytes.length,sha256:item.sha,delivery_confirmed:true});
    return binary(item);
  }
  if (pickupRecord && path === `/result-pickup/${pickupRecord.id}/exported`) {
    const complete = body.attempts?.length === pickupRecord.files.length
      && pickupRecord.files.every(file => body.attempts.includes(file.attempt));
    pickupRecord.exported ||= complete;
    return json({exported:complete});
  }
  const saved = pickupRecord?.files.find(file => path === `/result-pickup/${pickupRecord.id}/files/${file.attempt}`);
  if (saved) return binary(pickupJobs.find(item => item.attempt === saved.attempt));
}

createServer(async (req,res)=>{
  const url=new URL(req.url,"http://127.0.0.1");
  const endpoint=url.pathname;
  const method=req.method;
  const databaseEntry=["/admin","/admin/"].includes(new URL(req.headers.referer||"http://127.0.0.1").pathname);
    const showAdmin=databaseEntry||req.headers.referer?.includes("/operator-demo/");
    const databaseSession=databaseEntry && !!req.headers.cookie?.split("; ").includes("pool_fixture_database=yes");
  const sessionDemo=req.headers.referer?.includes("/session-demo/");
  const switched=req.headers.cookie?.split("; ").includes("pool_fixture_session=second");
  const sessionView=(sessionDemo && switched ? "b" : "a").repeat(64);
  const signupFixture = req.headers.referer?.includes("/auth-demo/") &&
    req.headers.cookie?.split("; ").includes("pool_fixture_auth=new");
  const empty=req.headers.referer?.includes("/empty/") || signupFixture;
    const allJobs=empty ? firstRunJobs : req.headers.referer?.includes("/job-history-demo/") ? historyJobs : jobs;
  res.setHeader("Cache-Control","no-store");
  if (staticFiles.has(endpoint)) {
    const [dir,file]=staticFiles.get(endpoint);
    const type=file.split(".").at(-1);
    let content=await readFile(resolve(dir,file),type==="wav" ? undefined : "utf8");
    if (endpoint === "/auth-demo/") {
      res.setHeader("Content-Security-Policy","default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'");
    }
    if (type==="html") {
      const style = endpoint === "/auth-demo/" ? "" : ' style="position:sticky;top:0;z-index:10;padding:8px 20px;background:#fff4d9;color:#5b3900;font:600 14px system-ui"';
      content=content.replace(/<body[^>]*>/,match=>match+`<div role="note" class="demo-note"${style}>Demo data · No real compute or payments</div>`);
    }
    res.setHeader("Content-Type",media[type]);
    res.end(content);
    return;
  }
  const view=req.headers["x-compute-session-view"];
  if (sessionDemo && view !== undefined && view !== sessionView) {
    res.writeHead(409,{"Content-Type":"application/json"}).end(JSON.stringify({code:"console_session_changed"}));
    return;
  }
  try {
  const referringPage=new URL(req.headers.referer ?? "/", "http://127.0.0.1");
  const clientPage=referringPage.pathname;
  const audit = clientPage === "/audit-demo/";
  const passwordCustomer = !showAdmin && !audit && clientPage !== "/token-demo/";
    const chunks=[];
    let length=0;
    for await (const chunk of req) {
      length+=chunk.length;
      if (length>8*1024*1024) { res.writeHead(413).end(); return; }
      chunks.push(chunk);
    }
    const bytes=Buffer.concat(chunks);
    const body=bytes.length && req.headers["content-type"]==="application/json"
      ? JSON.parse(bytes,(key,value,context) => key === "budget" && typeof value === "number" && !Number.isSafeInteger(value) ? context.source : value)
      : null;
    if (databaseEntry && endpoint === "/console/admin/password-session") {
      if (body?.username !== "demo-operator" || body?.password !== "synthetic-long-password") return res.writeHead(401).end();
      return res.writeHead(204,{"Set-Cookie":"pool_fixture_database=yes; Path=/; HttpOnly; SameSite=Strict"}).end();
    }
    if (databaseEntry && endpoint.startsWith("/console/admin/database")) {
      if (!databaseSession || view !== sessionView) return res.writeHead(403).end();
      const json = value=>res.writeHead(200,{"Content-Type":"application/json"}).end(JSON.stringify(value));
      const columns=(...names)=>names.map(name=>({name,type:name==="account"?"uuid":"text",redacted:name==="verifier"}));
      if (endpoint==="/console/admin/database") return json({tables:[
        {name:"pool_members",columns:columns("account","pool"),actions:["add","delete"]},
        ...[...credentials.keys()].map(name => ({
          name, actions:["revoke"],
          columns:columns("management_id","account","scope","expires","issued_at",...(name==="tokens"?["consumed"]:[])),
        })),
        {name:"console_passwords",columns:columns("account","verifier","scope"),actions:[]},
      ]});
      if (endpoint.endsWith("/console_passwords")) return json({rows:[{values:{account,scope:"consumer"},version:"90"}],has_more:false});
      const table=endpoint.split("/").at(-1);
      const rows=table==="pool_members"?memberships:credentials.get(table);
      if (!rows) return res.writeHead(404).end();
      if (method==="GET") return json({rows,has_more:false});
      const {action,values,version,reason}=body;
      if (action==="add" && rows===memberships) {
        rows.push({values,version:String(101+databaseEvents.length)});
      } else if (action===(rows===memberships?"delete":"revoke")) {
        const index=rows.findIndex(row=>row.version===version && (rows===memberships || row.revocable)
          && Object.keys(values).every(name=>values[name]===row.values[name]));
        if (index<0) return res.writeHead(409).end();
        rows.splice(index,1);
      } else return res.writeHead(422).end();
      const verb={add:"added",delete:"deleted",revoke:"revoked"}[action];
      databaseEvents.unshift({sequence:String(databaseEvents.length+1),event:"console.database_row_"+verb,
        entity:values.account,created:new Date().toISOString(),
        details:{operator:account,table,reason,before:action==="add"?null:values,after:action==="add"?values:null}});
      return res.writeHead(204).end();
    }
    if (clientPage === "/auth-demo/") {
      const authReply = status => {
        if (status === 204) res.setHeader("Set-Cookie", `pool_fixture_auth=${endpoint === "/console/signup" ? "new" : "1"}; HttpOnly; SameSite=Strict; Path=/`);
        res.writeHead(status).end();
      };
      if (endpoint === "/console/overview" && !signupFixture && !req.headers.cookie?.split("; ").includes("pool_fixture_auth=1")) {
        return authReply(401);
      }
      if (endpoint === "/console/settings") {
        res.writeHead(200, {"Content-Type":"application/json"}).end(JSON.stringify({signup:true}));
        return;
      }
      if (method === "POST") {
        const password = body?.password === "synthetic-long-password";
        if (endpoint === "/console/password-session") return authReply(password && body.username === "demo-account" ? 204 : 401);
        if (endpoint === "/console/signup") {
          if (body?.username === "disconnected-demo") return res.destroy();
          return authReply(body?.username === "existing-demo" ? 409 : password && body.username === "new-demo" ? 204 : 400);
        }
        if (endpoint === "/console/invitation/accept") {
          return authReply(password && body.username === "invited-example" && body.invitation === "b".repeat(64) ? 204 : 403);
        }
        if (endpoint === "/v1/oidc/exchange") {
          if (req.headers.authorization !== "Bearer synthetic-identity-access-token") return authReply(401);
          res.writeHead(200, {"Content-Type":"application/json"}).end(JSON.stringify({token:"c".repeat(64)}));
          return;
        }
        if (endpoint === "/console/session") return authReply(req.headers.authorization === `Bearer ${"c".repeat(64)}` ? 204 : 401);
        if (endpoint === "/console/logout") {
          res.writeHead(204, {"Set-Cookie":"pool_fixture_auth=; Max-Age=0; HttpOnly; SameSite=Strict; Path=/"}).end();
          return;
        }
      }
    }
    if (clientPage === "/client/unlock-demo/") {
      if (endpoint === "/unlock-client" && method === "POST") {
        const valid = body?.code === "c".repeat(64);
        if (valid) res.setHeader("Set-Cookie", "pool_fixture_unlocked=1; HttpOnly; SameSite=Strict; Path=/");
        res.writeHead(valid ? 204 : 401).end();
        return;
      }
      if (endpoint === "/session-ready" && method === "GET"
          && !req.headers.cookie?.split("; ").includes("pool_fixture_unlocked=1")) {
        res.writeHead(401).end();
        return;
      }
    }
    if (clientPage === "/client/setup/") {
    if (endpoint === "/unlock-client" && method === "POST") {
      demoPairUnlocked = body?.code === "a".repeat(64);
      res.writeHead(demoPairUnlocked ? 204 : 401).end();
      return;
    }
    if (endpoint === "/session-ready" && method === "GET") {
      if (!demoPairUnlocked) res.writeHead(401).end();
      else res.writeHead(200,{"Content-Type":"application/json"}).end(JSON.stringify({phase:demoPairPhase}));
      return;
    }
    if (endpoint === "/setup" && method === "POST") {
      if (!demoPairUnlocked) res.writeHead(401).end();
      else if (demoPairPhase === "starting_peer") res.writeHead(409).end();
      else if (body?.ca !== "synthetic public CA") {
        res.writeHead(400,{"Content-Type":"application/json"}).end(JSON.stringify({field:"ca",error:"Select the pool's public CA certificate as a single PEM file."}));
      } else {
        demoPairPhase = "starting_peer";
        res.writeHead(202).end();
      }
      return;
    }
    if (endpoint === "/demo/pair-retry" && method === "POST" && demoPairPhase === "starting_peer") {
      demoPairPhase = "retry_peer";
      res.writeHead(204).end();
      return;
    }
  }
  const id=endpoint.split("/").at(-1);
  if (referringPage.searchParams.get("demo") === "batch-pickup" && demoBatchPickup(res,url,method,body)) return;
    const webAck = /^\/console\/submission-recovery\/([a-f0-9-]{36})\/acknowledge$/.exec(endpoint);
    if (webAck && method === "POST") {
      if (savedWebSubmission?.id === webAck[1]) {
        if (!replays.has(webAck[1])) {
          res.writeHead(409, {"Content-Type":"application/json"}).end(JSON.stringify({error:"The pool has not confirmed this request yet."}));
          return;
        }
        savedWebSubmission = undefined;
      }
      res.writeHead(200, {"Content-Type":"application/json"}).end(JSON.stringify({acknowledged:true}));
      return;
    }
    function postConsoleRequest(schedule = false) {
      const key = req.headers["idempotency-key"];
      const phase = req.headers["x-pool-submission-recovery"];
      if (!phase || replays.has(key)) return postRequest(body,key,schedule,allJobs);
      const saved = savedWebSubmission;
      if (phase === "prepare" && !saved) {
        savedWebSubmission = {id:key,endpoint,bytes};
        return {prepared:true};
      }
      if (saved?.id === key && saved.endpoint === endpoint && saved.bytes.equals(bytes)) {
        if (phase === "prepare") return {prepared:true};
        if (phase === "commit") return postRequest(body,key,schedule,allJobs);
      }
      res.statusCode = 409;
      return {code:"submission_recovery_conflict",error:"Check the saved request before continuing."};
    }
    const submission = /^\/(?:v1\/submissions|submission)\/([a-f0-9-]{36})(\/(?:withdraw|acknowledge))?$/.exec(endpoint);
    if (submission) {
      const [, key, action] = submission;
      let result = replays.get(key);
      if (action === "/acknowledge" && method === "POST") {
        if (savedClientSubmissions.get(clientPage)?.id === key) {
          if (!result) {
            res.writeHead(409, {"Content-Type":"application/json"}).end(JSON.stringify({error:"The pool has not confirmed this request yet."}));
            return;
          }
          savedClientSubmissions.delete(clientPage);
        }
        res.writeHead(200, {"Content-Type":"application/json"}).end(JSON.stringify({acknowledged:true}));
        return;
      }
      if (action === "/withdraw" && method === "POST" && !result) {
        result = {withdrawn:true};
        replays.set(key,result);
      }
      res.setHeader("Content-Type","application/json");
      res.end(JSON.stringify(result?.state === "rejected" ? result : result?.withdrawn ? {state:"withdrawn"} : result ? {state:"accepted",...result} : {state:"unconfirmed"}));
      return;
    }
  const revokeSession = /^\/console\/browser-sessions\/([0-9a-f-]{36})\/revoke$/.exec(endpoint);
  if (endpoint === "/console/browser-sessions" || revokeSession) {
    if (view !== sessionView || (!passwordCustomer && !showAdmin)) return res.writeHead(403).end();
    if (method !== (revokeSession ? "POST" : "GET")) return res.writeHead(405).end();
    const sessions = browserSessions((showAdmin ? "admin:" : "customer:") + sessionView, showAdmin);
    if (!revokeSession) {
      return res.writeHead(200, {"Content-Type":"application/json"}).end(JSON.stringify({sessions}));
    }
    const index = sessions.findIndex(row => row.id === revokeSession[1]);
    if (index >= 0) {
      if (sessions[index].current) return res.writeHead(409).end();
      sessions.splice(index, 1);
    }
    return res.writeHead(204).end();
  }
  const revokeToken = /^\/console\/client-tokens\/([0-9a-f-]{36})\/revoke$/.exec(endpoint);
  if (method === "POST" && revokeToken) {
    if (view !== sessionView || !passwordCustomer) return res.writeHead(403).end();
    demoTokens.get(sessionView)?.delete(revokeToken[1]);
    return res.writeHead(204).end();
  }
  const revokeInvitation = /^\/console\/admin\/invitations\/([0-9a-f-]{36})\/revoke$/.exec(endpoint);
    if (method === "POST" && revokeInvitation) {
      const invitation = invitations.find(row => row.id === revokeInvitation[1]);
      const changed = invitation?.state === "pending";
      if (changed) invitation.state = "revoked";
      res.writeHead(200, {"Content-Type":"application/json"}).end(JSON.stringify({changed}));
      return;
    }
    let record;
    switch (endpoint) {
      case "/console/settings": record={signup:false}; break;
      case "/console/session":
        res.writeHead(204).end(); return;
      case "/console/password-session":
        if (sessionDemo && body?.username === "second-fixture") {
          res.writeHead(204,{"Set-Cookie":"pool_fixture_session=second; Path=/; HttpOnly; SameSite=Strict"}).end();
        } else res.writeHead(401).end();
        return;
      case "/console/overview":
        if (req.headers.referer?.includes("/intro/") ||
          (req.headers.referer?.includes("/session-demo/sign-in/") && !switched)) {
          res.writeHead(401).end();return;
        }
        record={admin_database:databaseSession,scope:showAdmin?"admin":audit?"audit":"consumer",
          account_name:sessionDemo ? switched ? "Second demo account" : "First demo account" : showAdmin ? "Demo operator" : "Demo customer",
          account:sessionDemo && switched ? "3ad7d7ba-565e-4d11-b505-a862ead9fd33" : account,
          session_view:sessionView,expires:future(),customers:{total:directory.length,active:directory.filter(x=>!x.disabled).length,suspended:directory.filter(x=>x.disabled).length},jobs:[],nodes:empty || showAdmin ? [] : [{id:worker,revoked:false}],
          wallets:[],can_issue_client_token:passwordCustomer,
          ...(showAdmin ? {} : {
            has_node:!empty, has_peer:!empty || firstRunInputs.size > 0, has_inputs:!empty || firstRunInputs.size > 0,
            contribution_credits:true, registration_bonus_status:empty ? "pending" : "legacy_grant",
          })};
        break;
    case "/console/client-tokens":
    case "/console/client-token": {
      if (view !== sessionView || !passwordCustomer) return res.writeHead(403).end();
      if (!demoTokens.has(sessionView)) demoTokens.set(sessionView,new Map());
      const tokens = demoTokens.get(sessionView);
      if (endpoint === "/console/client-tokens") {
        record = {limit:8,tokens:[...tokens.values()].reverse()};
        break;
      }
      if (method !== "POST") return res.writeHead(405).end();
      if (tokens.size >= 8) return res.writeHead(429).end();
      const scope = url.searchParams.get("access") === "read_only" ? "consumer_read" : "consumer";
      const id = randomUUID();
      const expires = new Date(Date.now()+3600000).toISOString();
      tokens.set(id,{id,scope,issued_at:new Date().toISOString(),expires,source:"password"});
      record={id,scope,expires,token:"demo-placeholder-no-api-access"};
      break;
    }
    case "/console/logout": res.writeHead(204).end(); return;
      case "/console/workspace": record={pools:demoPools.map(pool => pool.name),pool_access:demoPools,inputs:empty ? [...firstRunInputs.values()].map(({sha256,bytes}) => ({sha:sha256,bytes})) : [{sha:enabledInput,bytes:21}]}; break;
    case "/console/admin": {
      const kind = url.searchParams.get("kind");
      const id = url.searchParams.get("id");
      const reserved = kind === "attempts" && url.searchParams.get("reservation_provider") === worker;
      const hold = kind === "holds" && adminUsage.find(row => row.hold_state && row.attempt === id);
      const table=url.searchParams.get("database_table");
      record={records:databaseSession && kind==="audit"?databaseEvents.filter(row=>!table||row.details.table===table):kind === "accounts" ? directory.filter(row => !id || row.account === id) : hold ? [{
        attempt:hold.attempt, asset:hold.tariff.asset, maximum:hold.reserved_base_units,
        charged:hold.charge_base_units,state:hold.hold_state,
      }] : reserved ? [{attempt:olderInvestigationAttempt,provider:worker,state:"termination_unconfirmed"}] : [],next:null};
      break;
    }
    case "/console/capacity":
      record=demoFleet({owner:url.searchParams.get("account"),id:url.searchParams.get("id"),
        state:url.searchParams.get("state"),after:url.searchParams.get("after"),q:url.searchParams.get("q")});
      break;
    case "/machines":
    case "/v1/machines": {
      const q = url.searchParams.get("q")?.toLowerCase();
      const id = url.searchParams.get("id");
      const roster = empty ? [] : fleetMachines.filter(machine => machine.owner_account === account && (!id || machine.provider === id));
      record={machines:roster.filter(machine => !q || [machine.label,machine.provider].some(value =>
        value?.toLowerCase().includes(q))).map(machine => ({
          id:machine.provider,label:machine.label ?? null,last_seen:machine.last_seen,
          online:machine.online,revoked:!!machine.revoked,draining:!!machine.draining,
        })),next_after:null,can_rename:referringPage.searchParams.get("demo") !== "read-only"};
      break;
    }
    case `/v1/machines/${worker}/label`:
    case `/machines/${worker}/label`:
      fleetMachines.find(machine => machine.provider === worker).label = body.label || null;
      record={label:body.label || null};
      break;
    case `/console/admin/jobs/${jobId}/investigation`: {
      const base = {task:exampleResult.task,shard:2,task_state:"failed",provider:worker,provider_owner:"North Lab",
        provider_last_seen:providerTime(-60_000),meter:"cpu-v1",asset:"contribution"};
      const first = {attempt:failedInvestigationAttempt,fence:2,state:"failed",started:providerTime(-90_000),
        activity:{assigned:providerTime(-94_000),started:providerTime(-90_000),
          "attempt.fenced":providerTime(-70_000),"attempt.termination_confirmed":providerTime(-66_000)},
          cpu_us:null,hold:{state:"released",maximum:"240000",charged:"0"}};
      const older = {attempt:olderInvestigationAttempt,fence:1,state:"termination_unconfirmed",started:providerTime(-360_000),
        activity:{assigned:providerTime(-364_000),started:providerTime(-360_000),
          "attempt.fenced":providerTime(-180_000)},cpu_us:null,hold:{state:"held",maximum:"240000",charged:"0"}};
      const after = url.searchParams.get("after");
      if (after && after !== failedInvestigationAttempt) {res.writeHead(404).end();return;}
      record={job:{job:jobId,customer:"North Lab",template:"line-stats"},attempts:[{...base,...(after ? older : first)}],
        next:after ? null : failedInvestigationAttempt};
      break;
    }
    case `/console/admin/jobs/${queuedInvestigationJob}/investigation`:
      record={job:{job:queuedInvestigationJob,customer:"North Lab",template:"wav-flac",pending_reason:"No eligible pool capacity"},
        attempts:[],next:null};
      break;
      case "/console/admin/invitations":
        if (method==="POST") {
          const previous = invitations.findIndex(row => row.username === body.username);
          const id = previous < 0 ? randomUUID() : invitations.splice(previous,1)[0].id;
          const invitation = {id,username:body.username,state:"pending",expires:future()};
          invitations.unshift(invitation);
          record = {...invitation,code:(randomUUID() + randomUUID()).replaceAll("-","")};
        } else record=invitations;
        break;
      case "/demo/unconfirm-stop":
        if (method !== "POST" || !exampleJob.cancelled) { res.writeHead(409).end(); return; }
        for (const task of tasks.get(jobId)) {
          if (task.attempt_state === "cancel_requested") {
            task.attempt_state = null;
            task.previous_attempt_state = "termination_unconfirmed";
            task.state = "cancelled";
          }
        }
        exampleJob.task_states = countTaskStates(tasks.get(jobId));
        delete exampleJob.pending_reason;
        record = {updated:true};
        break;
      case "/session-ready": record={unlocked:true}; break;
      case "/result-pickup":
        record = req.headers.referer?.includes("/client/?demo=saved")
          ? {id:"fa949341-eee9-47c9-9e8d-8aefd1663816",job:jobId,exported:false,files:[
            {task_number:2,attempt:completedAttempt,bytes:resultBytes.length,sha256:resultDigest,delivery_confirmed:true},
          ]} : null;
        break;
      case "/result-pickup/fa949341-eee9-47c9-9e8d-8aefd1663816/exported":
        record={exported:true}; break;
      case "/submission-recovery": record={request_id:savedClientSubmissions.get(clientPage)?.id ?? null}; break;
      case "/console/submission-recovery": record={request_id:savedWebSubmission?.id ?? null}; break;
      case "/unlock-client": record={unlocked:true}; break;
      case "/api": {
        const overview = jobOverview(allJobs);
        record={catalog:templates,jobs:overview.sections.recent.jobs,job_overview:overview,usage:empty ? [] : usage,balances:empty ? [] : wallets,dispatch_profiles:dispatchProfiles};
        break;
      }
      case "/v1/jobs/overview":
      case "/jobs/overview": record=jobOverview(allJobs); break;
      case "/v1/catalog": record=templates; break;
      case "/v1/jobs": record=method==="POST" ? postConsoleRequest() : allJobs.map(job => ({...job,...jobNames(job)})); break;
      case "/v1/jobs/history":
      case "/jobs/history": {
        const {searchParams} = url;
        const after = searchParams.get("after"), filter = searchParams.get("status");
        const query = searchParams.get("q")?.trim().toLowerCase() ?? "";
        const direction = searchParams.get("sort") === "asc" ? 1 : -1;
        const sorted = [...allJobs].sort((a,b) => direction*(a.created.localeCompare(b.created) || a.job.localeCompare(b.job)));
        const offset = after ? sorted.findIndex(job => job.job === after)+1 : 0;
        if (after && !offset) {
          res.writeHead(404, {"Content-Type":"application/json"}).end(JSON.stringify({error:"This job page is unavailable. Return to the first page."}));
          return;
        }
        const matching = sorted.slice(offset).map(jobProgressSnapshot).filter(job => {
          const states = job.task_states ?? {};
          const allowed = {...jobTriage(job), pickup:states.awaiting_delivery,
            stop_unconfirmed:states.termination_unconfirmed, cancelled:job.cancelled, scheduled:job.scheduled, immediate:!job.scheduled};
          const title = {"line-stats":"Text statistics","wav-flac":"WAV to FLAC conversion","vector-add":"GPU vector addition","embeddings":"GPU text embeddings"}[job.template];
          return (!filter || allowed[filter]) && (!query || [job.label,job.job,job.template,title].some(value => value?.toLowerCase().includes(query)));
        });
        record = {jobs:matching.slice(0,100),next_after:matching.length > 100 ? matching[99].job : null};
        break;
      }
      case "/latest-batch": record=latestBatch; break;
    case "/batch-receipt-id": record={id:randomUUID()}; break;
      case "/v1/batches":
      case "/batch-receipts": {
        const rows = [...batchReceipts.values()].reverse();
        const position = rows.findIndex(row => row.id === url.searchParams.get("before"));
        const q = url.searchParams.get("q")?.trim().toLowerCase() || "";
        const status = url.searchParams.get("status");
        const matches = rows.slice(position+1).filter(row => {
          if (status === "unconfirmed" && !row.retryable) return false;
          if (status === "needs_changes" && row.accepted+row.retryable === row.total) return false;
          if (status === "fully_accepted" && row.accepted !== row.total) return false;
          return !q || [row.name,row.id,...row.records.flatMap(entry=>[entry.label,entry.request_id,entry.result?.job,entry.result?.schedule])]
            .some(value => value?.toLowerCase().includes(q));
        });
        const page = matches.slice(0,12);
        record = {receipts:page.map(row=>({id:row.id,name:row.name,created_at:row.created_at,accepted:row.accepted,
        unconfirmed:row.retryable,
        needs_changes:row.records.filter(entry=>entry.status==="needs_changes").length,
        rejected:row.records.filter(entry=>entry.status==="rejected").length,
        conflicts:row.records.filter(entry=>entry.status==="conflict").length,
        withdrawn:row.records.filter(entry=>entry.status==="withdrawn").length,total:row.total,
            execution:batchExecutionSnapshot(row,allJobs)})),
          checked_at:now(),
          next_before:matches.length>12 ? page.at(-1).id : null,unavailable:0};
        break;
      }
      case "/job-progress":
      case "/v1/jobs/progress": {
        record = allJobs.filter(job => body.jobs.includes(job.job)).map(jobProgressSnapshot);
        break;
      }
      case "/jobs": {
        const after = url.searchParams.get("after");
        const offset = after ? allJobs.findIndex(job => job.job === after) + 1 : 0;
        record = allJobs.slice(offset, offset + 100).map(job => ({...job,...jobNames(job)}));
        break;
      }
      case "/v1/schedules": record=method==="POST" ? postConsoleRequest(true):empty ? [] : scheduled; break;
      case "/schedules": record=empty ? [] : scheduled; break;
      case "/v1/schedules/search": case "/schedules/search": {
        const query = (url.searchParams.get("q") ?? "").trim().toLowerCase();
        const status = url.searchParams.get("status");
        const after = url.searchParams.get("after");
        const cursor = after ? scheduled.findIndex(row => row.id === after) : -1;
        if (after && cursor < 0) { res.writeHead(404).end(); return; }
        const matches = (empty ? [] : scheduled.slice(cursor+1)).filter(row => {
          const state = row.paused ? "paused" : row.next_at ? "scheduled" : "finished";
          return (!status || status === state) && scheduleMatches(row, query);
        });
        const rows = matches.slice(0,100);
        record = {schedules:rows,next_after:matches.length>100 ? rows.at(-1).id : null};
        break;
      }
      case "/v1/schedules/upcoming": case "/schedules/upcoming": {
        const query = url.searchParams.get("q")?.trim().toLowerCase();
        const afterTime = url.searchParams.get("after_time");
        const afterId = url.searchParams.get("after_id");
        const limit = Number(url.searchParams.get("limit") ?? 25);
        const checked_at = now();
        const matching = (empty ? [] : scheduled).filter(row => !row.paused && row.next_at && scheduleMatches(row, query));
        const upcoming = matching.filter(row => row.next_at > checked_at &&
          (!afterTime || row.next_at > afterTime || row.next_at === afterTime && row.id > afterId))
          .sort((a,b) => a.next_at.localeCompare(b.next_at) || a.id.localeCompare(b.id));
        const rows = upcoming.slice(0,limit);
        const last = rows.at(-1);
        record = {schedules:rows,checked_at,
          next_after:upcoming.length > limit ? {time:last.next_at,id:last.id} : null,
          due_count:matching.filter(row => row.next_at <= checked_at).length};
        break;
      }
    case "/v1/usage": case "/usage": record=empty ? [] : usage; break;
    case "/v1/usage/search": case "/usage/search":
    case "/v1/usage/export": case "/usage/export": {
      const {job,q,role,asset,from,through,after,machine} = Object.fromEntries(url.searchParams);
      const selected = machine && fleetMachines.find(row => row.provider === machine && row.owner_account === account);
      if (machine && !selected) { res.writeHead(404).end(); return; }
      const text = q?.trim().toLowerCase();
      const matches = (empty ? [] : usageSearchRows).map(row => {
        const host = row.role === "provider" ? fleetMachines[0] : row.tariff.asset === "owner" ? fleetMachines[1] : null;
        return {...row,machine_id:host?.provider ?? null,machine_label:host?.label ?? null};
      }).filter(row => {
        const date = row.issued.slice(0,10);
        return (!job || row.job === job.toLowerCase()) && (!role || row.role === role) &&
          (!selected || selected.provider === row.machine_id) &&
          (!text || row.job.includes(text) || row.job_label?.toLowerCase().includes(text)) &&
          (!asset || row.tariff.asset === asset) && (!from || date >= from) && (!through || date <= through);
      });
      const index = after ? matches.findIndex(row => row.attempt === after) : -1;
      if (after && index === -1) { res.writeHead(404).end(); return; }
      if (endpoint.endsWith("/export")) {
        if (after) { res.writeHead(422).end(); return; }
        const cells = matches.map(row => [
          "1",row.job,row.job_label,row.attempt,row.issued,row.workload,row.role,
          row.tariff.asset,row.hold_state,row.charge_base_units,row.machine_id,row.machine_label,
        ].join(","));
        res.setHeader("Content-Type","text/csv; charset=utf-8");
        res.setHeader("Content-Disposition","attachment; filename=compute-pool-usage.csv");
        res.end(["statement_version,job_id,job_name,attempt_id,assigned_at_utc,workload,account_role,funding_asset,hold_state,settled_micro_units,machine_id,machine_name",...cells].join("\r\n") + "\r\n");
        return;
      }
      const rows = matches.slice(index + 1,index + 6);
      const cpuRows = matches.filter(row => Number.isSafeInteger(row.cpu_us));
      const earnings = new Map();
      for (const row of matches.filter(entry => entry.role === "provider" && entry.hold_state === "settled")) {
        const key = row.tariff.asset === "purchased-usd" ? "provider-payable-usd" : row.tariff.asset;
        earnings.set(key,(earnings.get(key) ?? 0n) + BigInt(row.charge_base_units));
      }
      record = {
        usage:rows,next_after:matches.length > index + 6 ? rows.at(-1).attempt : null,
        machine:selected ? {id:selected.provider,label:selected.label ?? null} : null,
        totals:selected ? {entries:matches.length,cpu_reported:cpuRows.length,
          cpu_us:cpuRows.length ? String(cpuRows.reduce((total,row)=>total + row.cpu_us,0)) : null,
          settled_earnings:[...earnings].map(([asset,base])=>({asset,base_units:String(base)}))} : null,
      };
      break;
    }
      case "/balances":
      case "/v1/balances": record=empty ? [] : wallets; break;
      case "/v1/capacity": case "/capacity": record=capacity; break;
      case "/v1/dispatch-profiles": record=dispatchProfiles; break;
      case "/v1/pools": case "/pools": record={pools:demoPools}; break;
      case "/v1/quote": case "/quote": {
        const asset = body.quote.asset;
        const maximum = asset === "owner" ? 0 : 180;
        const budget = exactBudget(bytes, job => job.quote.budget);
        const wallet = empty ? null : wallets.find(row => row.asset === asset);
        const available = wallet?.available_base_units ?? "0";
        const blockers = [];
        if (BigInt(maximum) > BigInt(budget)) blockers.push("job_spending_cap");
        if (BigInt(maximum) > BigInt(available)) blockers.push("insufficient_available_funds");
        record={maximum_per_attempt:maximum,maximum_per_attempt_base_units:String(maximum),
          budget_base_units:budget,available_wallet_base_units:available,
          spending_allowances:wallet?.spending_allowances ?? null,funding_blockers:blockers,
          affordable_first_attempt:!blockers.length,tariff:body.quote,tasks:body.tasks.length,dispatch_profile_qualified:true,
          pool_fit:{status:body.pool === "quiet-cpu" ? "no_recent_report" : "reported_match",sampled_at:now()}};
        break;
      }
      case "/v1/schedules/resolve-time": case "/resolve-schedule-time":
        record = resolveScheduleTime(body);
        break;
      case "/console/schedule-preview": case "/preview":
        record = previewSchedule(body);
        break;
    case "/inputs": {
      const after = url.searchParams.get("after");
        const source = empty ? [...firstRunInputs.values()].sort((a,b) => a.sha256.localeCompare(b.sha256)) : registeredInputs;
        const available = after ? source.filter(input => input.sha256 > after) : source;
      const inputs = available.slice(0, 25);
      record = {inputs, next_after: available.length > 25 ? inputs.at(-1).sha256 : null};
      break;
    }
      case "/input":
        if (url.searchParams.get("wav_pcm") === "true" && bytes.toString() === "Malformed WAV browser fixture") {
          res.writeHead(400, {"Content-Type":"application/json"}).end(JSON.stringify({error:"Export a standard RIFF WAV without metadata or extra chunks."}));
          return;
        }
        record={sha256:createHash("sha256").update(bytes).digest("hex"),bytes:bytes.length};
        if (empty) firstRunInputs.set(record.sha256,record);
        break;
      case "/submit": {
        const pending = savedClientSubmissions.get(clientPage);
        if (pending && (pending.id !== body.request_id || !pending.bytes.equals(bytes))) {
          res.writeHead(409, {"Content-Type":"application/json"}).end(JSON.stringify({code:"submission_pending",request_id:pending.id,error:"Resolve the saved request before starting another."}));
          return;
        }
        savedClientSubmissions.set(clientPage,{id:body.request_id,bytes});
        const isSchedule = body.timing.kind !== "immediate";
        const definition = isSchedule ? {job:body.job,timing:body.timing,options:body.options} : body.job;
        record = postRequest(body.label ? {definition,label:body.label} : definition,body.request_id,isSchedule,allJobs);
        break;
      }
      case "/review-batch": {
        const counts={immediate:0,one_time:0,recurring:0};
        const funding=new Map();
        const invalid=[];
        const warnings=[];
        const fitEntries=[];
        for (const [index, entry] of body.requests.entries()) {
          if (entry.job.retries>3) {
            invalid.push({entry:index+1,request_id:entry.request_id,message:"retries must be between 0 and 3"});
            continue;
          }
          const time={immediate:"immediate",once:"one_time",cron:"recurring"}[entry.timing.kind];
          counts[time]++;
          const {quote, pool, resources, timeout_s}=entry.job;
          const asset=quote.asset;
        const wallet=empty ? null : wallets.find(row=>row.asset===asset);
        const available=asset==="owner" ? null : BigInt(wallet?.available_base_units ?? "0");
        if (!funding.has(asset)) funding.set(asset,{asset,available,immediate:0n,one_time:0n,recurring_per_occurrence:0n,
          immediate_first_attempt_total:0n,immediate_first_attempt_count:0,allowances:wallet?.spending_allowances});
          const total=funding.get(asset);
          total[time==="recurring" ? "recurring_per_occurrence" : time]+=BigInt(quote.budget);
          const flags={entry:index+1,request_id:entry.request_id,pool,asset};
          const accessible=demoPools.some(offer=>offer.name===pool && (asset==="owner" ? offer.own_machines : offer.membership));
          if (!accessible) {
            warnings.push({...flags,code:"pool_not_listed"});
          }
          const seconds=BigInt(timeout_s+2);
          const maximum=(seconds*BigInt(resources.cpu_millis)*BigInt(quote.cpu_rate)+999n)/1000n+seconds*BigInt(resources.gpus)*BigInt(quote.gpu_rate);
          let status="reported_match";
          if (!accessible) status="definition_unavailable";
          else if (resources.gpus) status="profile_unavailable";
          else if (BigInt(quote.budget)<maximum) status="budget_too_low";
          else if (pool==="quiet-cpu") status="no_recent_report";
          else if (pool==="studio-cpu") status="no_policy_match";
          fitEntries.push({entry:flags.entry,request_id:flags.request_id,status});
          if ((accessible || asset==="owner") && status!=="reported_match" && status!=="budget_too_low") {
            warnings.push({...flags,code:"pool_fit",status});
          }
          if (asset==="owner") continue;
        if (time==="immediate" && BigInt(quote.budget)>=maximum) {
          total.immediate_first_attempt_total+=maximum;
          total.immediate_first_attempt_count++;
        }
        const code=BigInt(quote.budget)<maximum ? "cap_below_first_attempt" :
          time==="immediate" && available<maximum ? "balance_below_first_attempt" : null;
          if (code) warnings.push({...flags,code,maximum_per_attempt:String(maximum),available:String(available)});
        }
        record={total:body.requests.length,...counts,invalid,warnings,named_requests:body.requests.flatMap((request,index)=>request.label ? [{entry:index+1,label:request.label}] : []),checked_at:now(),balances_checked:true,pools_checked:true,pool_fit:{sampled_at:now(),entries:fitEntries},funding:[...funding.values()].map(row=>{
          const check = period => ({...period, below_immediate_first_attempts: period.over_limit === true ||
            row.immediate_first_attempt_total > BigInt(period.remaining_base_units)});
          return {
            asset:row.asset,immediate:String(row.immediate),one_time:String(row.one_time),recurring_per_occurrence:String(row.recurring_per_occurrence),
            available:row.available===null ? null : String(row.available),
            immediate_first_attempt_total:String(row.immediate_first_attempt_total),
            immediate_first_attempt_count:row.immediate_first_attempt_count,
            balance_below_immediate_first_attempts:row.available!==null && row.immediate_first_attempt_total>row.available,
            spending_allowances:row.allowances && row.immediate_first_attempt_count ? {
              observed_at:row.allowances.observed_at,daily:check(row.allowances.daily),monthly:check(row.allowances.monthly),
            } : null,
          };
        })};
        break;
      }
      case "/demo/lose-batch-confirmation":
        if (method !== "POST") { res.writeHead(405).end(); return; }
        loseNextBatchConfirmation = true;
        record = {};
        break;
      case "/submit-batch": {
      const receiptId = req.headers["x-batch-receipt-id"] ?? randomUUID();
      if (batchReceipts.has(receiptId)) {
        res.writeHead(409, {"content-type":"application/json"}).end(JSON.stringify({error:"This batch receipt has changed."}));
        return;
      }
        const loseConfirmation = loseNextBatchConfirmation;
        loseNextBatchConfirmation = false;
        const pendingBatch = new Map();
        const records = body.requests.map((entry, index) => {
          const request_id = entry.request_id;
          if (entry.job.retries > 3) return {request_id, label:entry.label, status:"needs_changes", message:"retries must be between 0 and 3"};
        if (entry.label === "ID conflict example") return {request_id, label:entry.label, status:"conflict",
          message:"This request ID was already used for different content."};
        if (entry.label === "Withdrawn example") return {request_id, label:entry.label, status:"withdrawn",
          message:"This request was withdrawn before admission."};
        if (entry.label === "Runtime denied example") return {request_id, label:entry.label, status:"rejected",
          reason:"dispatch_profile_unavailable", message:"This coordinator cannot dispatch the required runtime profile."};
          if (loseConfirmation && index > 1) {
            pendingBatch.set(request_id, entry);
            return {request_id, label:entry.label, status:"not_confirmed", message:"No confirmation received yet."};
          }
          const scheduled = entry.timing.kind !== "immediate";
          const result = postRequest(scheduled ? entry : entry.job, request_id, scheduled);
          if (scheduled) batchSchedules.set(result.schedule, entry);
          if (loseConfirmation && index === 1) {
            pendingBatch.set(request_id, entry);
            return {request_id, label:entry.label, status:"not_confirmed", message:"Response interrupted."};
          }
          return {request_id, label:entry.label, status:"accepted", result};
        });
      record={id:receiptId,revision:1,sending:false,accepted:records.filter(row=>row.status==="accepted").length,
          retryable:pendingBatch.size,total:records.length,records,created_at:now(),pool_registered:true,
          name:req.headers["x-batch-name"] ? Buffer.from(req.headers["x-batch-name"],"base64").toString("utf8") : null};
        batchReceipts.set(record.id,record);
        batchRequests.set(record.id,pendingBatch);
        latestBatch = record;
        break;
      }
      case "/reconcile-batch": {
        const receipt = batchReceipts.get(body?.id);
        if (method !== "POST" || !receipt || body.revision !== receipt.revision) {
          res.writeHead(409, {"content-type":"application/json"}).end(JSON.stringify({error:"This batch receipt has changed."}));
          return;
        }
        const pendingBatch = batchRequests.get(receipt.id);
        const records = receipt.records.map(row => {
          const entry = pendingBatch.get(row.request_id);
          if (!entry) return row;
          const scheduled = entry.timing.kind !== "immediate";
          const result = postRequest(scheduled ? entry : entry.job, row.request_id, scheduled);
          if (scheduled) batchSchedules.set(result.schedule, entry);
          return {request_id:row.request_id,label:row.label,status:"accepted",result};
        });
        pendingBatch.clear();
        record = {...receipt,revision:receipt.revision+1,
          retryable:0,accepted:records.filter(row=>row.status==="accepted").length,records};
        batchReceipts.set(record.id,record);
        if (latestBatch?.id === record.id) latestBatch = record;
        break;
      }
  case "/demo/blocked-batch-job": {
    const job = jobs.find(row => row.job === body?.job &&
      ["insufficient_available_funds", "provider_policy_denied"].includes(row.pending_reason_code));
    if (method !== "POST" || !job || !["funds", "capacity"].includes(body?.finding)) {
      res.writeHead(400).end();
      return;
    }
    Object.assign(job, blockedBatchFinding(body.finding === "funds"));
    record = {};
    break;
  }
  case "/demo/seed-search-schedules": {
    const job = definitions.get(jobId);
    const timing = {kind:"cron",expression:"0 9 * * MON-FRI",timezone:"America/Vancouver"};
    const {schedule:target} = postRequest({label:"Off-page monthly allocation review",definition:{job,timing}},randomUUID(),true);
    const queued = Array.from({length:103},(_,index)=>({
      id:randomUUID(),template:job.template,kind:timing.kind,timezone:timing.timezone,paused:true,
      next_at:future(),revision:1,label:"Meter review " + (index+1),
    }));
    scheduled.unshift(...queued);
    record={target};
    break;
  }
      case "/demo/schedule-control-fault": {
        const schedule = scheduled.find(item => item.id === body.id);
        if (!schedule) { res.writeHead(404).end(); return; }
        if (!body.inspect) {
          scheduleControlFaults.set(body.id,{
            drop:body.drop, statusFailures:body.statusFailures ?? 0,
            historyFailures:body.historyFailures ?? 0, writes:[],
          });
        }
        record = {paused:schedule.paused, writes:scheduleControlFaults.get(body.id)?.writes ?? []};
        break;
      }
      case "/demo/seed-schedule-directory": {
    const job = definitions.get(jobId);
    const recurring = {kind:"cron",expression:"0 9 * * MON-FRI",timezone:"America/Vancouver"};
    const once = {kind:"once",at:"2026-11-20T17:00:00Z"};
    function seed(label, timing, paused, expired) {
      const {schedule} = postRequest({label,definition:{job,timing}},randomUUID(),true);
      const item = scheduled.find(row => row.id === schedule);
      item.paused = paused;
      if (expired) item.next_at = null;
      return schedule;
    }
    record = {
      active:seed("Morning reports",recurring,false,false),
      paused:seed("Partner validation and weekly reconciliation",recurring,true,false),
      ended:seed("Historical one-time check",once,false,true),
    };
    break;
  }
  case "/demo/seed-upcoming-schedules": {
    const job = definitions.get(jobId);
    const timing = {kind:"cron",expression:"0 9 * * MON-FRI",timezone:"America/Vancouver"};
    const near = Date.now() + 120_000;
    const {schedule:target} = postRequest({label:"Soonest maintenance report",definition:{job,timing}},randomUUID(),true);
    const first = scheduled.shift();
    first.next_at = new Date(near).toISOString();
    scheduled.push(first, ...Array.from({length:26},(_,i)=>({
      id:randomUUID(),template:job.template,kind:timing.kind,timezone:timing.timezone,paused:false,
      next_at:new Date(near + (i+1)*60_000).toISOString(),revision:1,label:"Maintenance report " + (i+1),
    })), {
      id:randomUUID(),template:job.template,kind:timing.kind,timezone:timing.timezone,paused:false,
      next_at:new Date(near - 180_000).toISOString(),revision:1,label:"Due maintenance report",
    });
    record={target};
    break;
  }
  case "/demo/seed-schedule-provenance": {
    const definition = definitions.get(jobId);
    const timing = {kind:"cron",expression:"0 9 * * *",timezone:"America/Vancouver"};
    const updated = {kind:"cron",expression:"0 11 * * *",timezone:"America/Toronto"};
    const {schedule} = postRequest({definition:{job:definition,timing:updated},label:"Daily quality check"},randomUUID(),true);
    const {job} = postRequest({definition,label:"Vancouver morning run"},randomUUID());
    const scheduleEntry = scheduled.find(entry => entry.id === schedule);
    Object.assign(scheduleEntry,{paused:true,revision:2});
    const run = {id:randomUUID(),schedule_id:schedule,scheduled_for:"2026-11-20T17:00:00Z",
      revision:1,status:"eligible",job,timing_snapshot:timing,utc_offset_seconds:-28800};
    const older = Array.from({length:100}, (_,index) => ({
      id:randomUUID(),schedule_id:schedule,
      scheduled_for:new Date(Date.parse(run.scheduled_for) - (index+1)*86_400_000).toISOString(),
        revision:1,status:index === 0 ? "profile_unavailable" : "expired",job:null,timing_snapshot:index<99 ? timing : null,
      utc_offset_seconds:index<99 ? -28800 : null,
    }));
    scheduleRuns.set(schedule,[run,...older]);
    jobOrigins.set(job,{schedule_id:schedule,label:scheduleEntry.label,scheduled_for:run.scheduled_for,
      revision:run.revision,timing_snapshot:timing,utc_offset_seconds:run.utc_offset_seconds});
    record={job,schedule};
    break;
  }
      case "/demo/seed-task-lookup": {
        if (method !== "POST") { res.writeHead(405).end(); return; }
        const definition = structuredClone(definitions.get(jobId));
        definition.tasks = Array.from({length: 128}, (_, index) => ({
          ...definition.tasks[0], input_sha256: registeredInputs[index % registeredInputs.length].sha256,
        }));
        record = postRequest({definition,label:"Archive validation"},randomUUID());
        const rows = tasks.get(record.job);
        for (const row of rows) row.state = row.shard >= 126 ? "failed" : "accepted";
        for (const [shard,code] of [[0,"result.copy_lost"],[126,"result.lost"],[127,"attempt.fenced"]]) {
          const attempt = randomUUID();
          Object.assign(rows[shard],{
            attempt_history:shard === 127 ? [randomUUID(),attempt] : [attempt],
            issue:{code,attempt,recorded_at:providerTime(-120_000)},
          });
        }
        rows[0].download_until = rows[0].issue.recorded_at;
        jobs.find(job => job.job === record.job).task_states = countTaskStates(rows);
        break;
      }
      case "/demo/seed-cancellation-job": {
        const definition = structuredClone(definitions.get(jobId));
        definition.tasks = definition.tasks.slice(0,2);
        record = postRequest({definition,label:"Cancellation recovery check"},randomUUID());
        Object.assign(tasks.get(record.job)[0],{state:"leased",attempt_state:"started",started_at:now()});
        const job = jobs.find(job => job.job === record.job);
        job.task_states = countTaskStates(tasks.get(record.job));
        break;
      }
      case "/demo/seed-reconnecting-job": {
        if (method !== "POST") { res.writeHead(405).end(); return; }
        const definition = structuredClone(definitions.get(jobId));
        definition.tasks = definition.tasks.slice(0, 1);
        record = postRequest({definition,label:"Provider reconnect check"},randomUUID());
        const attempt = randomUUID();
        Object.assign(tasks.get(record.job)[0], {
          attempt, attempt_history:[attempt], state:"leased", attempt_state:"started", stage:"recovering",
          started_at:providerTime(-120_000), provider_last_seen:providerTime(-45_000),
          reconnect_until:providerTime(135_000),
        });
        jobs.find(job => job.job === record.job).task_states = {leased:1};
        break;
      }
      case "/demo/seed-missed-task-job": {
    if (method !== "POST") { res.writeHead(405).end(); return; }
    const source = structuredClone(definitions.get(jobId));
    source.tasks = source.tasks.map((task,index) => ({...task,input_sha256:registeredInputs[index].sha256}));
    source.concurrency = 4;
    record = postRequest({definition:source,label:"Quarterly report inputs"},randomUUID());
    const rows = tasks.get(record.job);
    for (const [index,state] of ["accepted","expired","failed","completed_uncollected"].entries()) {
      rows[index].state = state;
    }
      rows[1].start_deadline = providerTime(-120_000);
    jobs.find(job => job.job === record.job).task_states = countTaskStates(rows);
    break;
  }
  case "/demo/seed-batch-progress": {
        const items = latestBatch?.records.map(row => row.result?.job);
        if (method !== "POST" || items?.length !== 10 || items.some(id => tasks.get(id)?.length !== 1)) {
          res.writeHead(409).end();
          return;
        }
        for (const [index,id] of items.entries()) {
          const task = tasks.get(id)[0];
          const job = jobs.find(job => job.job === id);
          if (index < 2) Object.assign(task, {state:"leased",attempt_state:"started",started_at:now()});
        if (index === 2) task.start_deadline = new Date(Date.now() + 7 * 60_000 + 23_000).toISOString();
      if (index === 2) Object.assign(job, blockedBatchFinding(true));
          if (index === 3) task.state = "failed";
          if (index === 4 || index === 5) Object.assign(task, {...exampleResult,task:task.task,
            shard:0,state:"awaiting_delivery",download_until:future(),attempt:randomUUID(),pending_reason:null});
          job.task_states = countTaskStates([task]);
        }
        record = {};
        break;
      }
      case "/demo/confirm-local-stop":
      if (method !== "POST" || !localStopPending) { res.writeHead(409).end(); return; }
      localStopPending = false;
      record = {fixture_updated:true}; break;
    case "/machine/session": case "/machine/unlock": record={unlocked:true}; break;
      case "/machine/status": record=machine(); break;
      case "/demo/machine-condition":
      if (method!=="POST" || !["no-contact","outside-hours","overnight-overlap","runtime-unavailable","image-unavailable","ready","contact-delayed","waiting-for-report","permissions","cleanup-pending","unreadable-attempts","reconciling-attempts"].includes(body?.condition)) {
          res.writeHead(400).end();
          return;
        }
        machineCondition = body.condition;
        record = {};
        break;
      case "/machine/hardware": record={driver:"Demo driver",devices:[{model:"Synthetic NVIDIA A10",uuid:"demo-gpu-a",vram_bytes:24*1073741824,cuda_cores:9216,compute_capability:[8,6],compute_processes:0,active_billing_qualified:false},{model:"Synthetic NVIDIA T4",uuid:"demo-gpu-b",vram_bytes:16*1073741824,cuda_cores:null,compute_capability:[7,5],compute_processes:null,active_billing_qualified:false}]}; break;
      case "/machine/control":
        if (body.op==="save_sharing") {
          if (body.update?.expected_revision!==selectionRevision || body.update?.selection?.policy_sha256!=="f".repeat(64)) {
            res.writeHead(409,{"Content-Type":"application/json"}).end(JSON.stringify({
              code:"sharing_changed",error:"Sharing settings or administrator limits changed. Refresh and review the current choices before saving.",
            }));
            return;
          }
          selection=body.update.selection;
          selectionRevision=createHash("sha256").update(randomUUID()).digest("hex");
        }
        else {
          if (body.op === "resume" && (mode === "enabled" || body.admission_revision !== admissionRevision)) {
            res.writeHead(409,{"Content-Type":"application/json"}).end(JSON.stringify({
              code:"admission_changed",error:"Machine admission changed. Refresh its status and review before resuming.",
            }));
            return;
          }
          mode=({pause:"paused",drain:"draining",resume:"enabled",stop:"stopped"})[body.op] ?? mode;
          admissionRevision=randomUUID();
        }
        if (body.op === "stop") localStopPending = true;
        record = body.op === "stop" ? {local_mode:mode, admission_closed:true} : machine();
        break;
      case "/demo/checkout-enable":
        if (method !== "POST") {res.writeHead(405).end();return;}
        checkoutFixture = true;
        record = {enabled:true};
        break;
      case "/demo/checkout-verify": {
        if (method === "POST" && checkoutOrders.has(body?.order)) {
          checkoutOrders.get(body.order).state = "credited";
        }
        record = {count:checkoutOrders.size,requests:checkoutRequests};
        break;
      }
      case "/v1/payments/settings": case "/payment-settings":
        record={enabled:checkoutFixture,mode:"test",account:checkoutAccount,
          checkout_scope:(referringPage.searchParams.get("demo") === "different-pool" ? "b" : "a").repeat(64),
          can_purchase:checkoutFixture && referringPage.searchParams.get("demo") !== "read-only"}; break;
      case "/v1/payments/checkout": case "/payment-checkout": {
        if (!checkoutFixture || method !== "POST") {res.writeHead(403).end();return;}
        checkoutRequests.push(body);
        let order = checkoutOrders.get(body.id);
        if (!order) {
          order = {order:body.id,cents:body.cents,state:"pending",started_at:new Date().toISOString(),mode:"test"};
          checkoutOrders.set(body.id,order);
        }
        if (order.state !== "pending" || order.cents !== body.cents) {res.writeHead(409).end();return;}
        record = {order:order.order,mode:"test",url:"https://checkout.stripe.com/c/pay/cs_test_compute_pool_fixture"};
        break;
      }
      case "/v1/payments/orders": case "/payment-orders":
        record = {orders:[...checkoutOrders.values()].reverse().slice(0,25)}; break;
      default:
        if (/^(?:\/v1\/payments|\/payment-record)\/orders\/[a-f0-9-]{36}$/.test(endpoint)) {
          record = checkoutOrders.get(endpoint.split("/").at(-1));
          if (!record) {res.writeHead(404).end();return;}
          break;
        } else if (endpoint.startsWith("/v1/batches/")) {
          const receipt = batchReceipts.get(id);
          if (!receipt) { res.writeHead(404).end(); return; }
          record = {...receipt,records:receipt.records.map(row=>({
            request_id:row.request_id,label:row.label,status:row.status==="not_confirmed" ? "unconfirmed" : row.status,
          job:row.result?.job ?? null,schedule:row.result?.schedule ?? null,reason:row.reason,message:row.message
          }))};
          break;
        }
        if (endpoint.startsWith("/batch-receipts/")) {
          const receipt = batchReceipts.get(id);
          if (!receipt) { res.writeHead(404).end(); return; }
          record = receipt;
          break;
        }
        if ((endpoint.startsWith("/v1/jobs/") || endpoint.startsWith("/job/")) && method==="PUT" && endpoint.endsWith("/label")) {
          const job = allJobs.find(item => item.job === endpoint.split("/").at(-2));
          if (!job) {res.writeHead(404).end();return;}
          job.custom_label = body.label?.trim() || null;
          record = jobNames(job);
        } else if ((endpoint.startsWith("/v1/jobs/") || endpoint.startsWith("/job/")) && method==="POST" && /\/copy(?:-quote)?$/.test(endpoint)) {
          const source = endpoint.split("/").at(-2);
      const original = definitions.get(source);
      if (!original) {res.writeHead(404).end();return;}
      const selection = url.searchParams.get("selection") === "missed" ? "missed" : "all";
      const selected = selection === "missed"
        ? tasks.get(source).filter(task => ["expired","failed","completed_uncollected"].includes(task.state))
            .map(task => task.shard)
        : original.tasks.map((_task,index) => index);
      if (!selected.length) {res.writeHead(409).end();return;}
      const job = {...original,tasks:selected.map(index=>original.tasks[index]),
        concurrency:Math.min(original.concurrency,selected.length)};
      if (endpoint.endsWith("/copy")) {
        record=postRequest(job,req.headers["idempotency-key"]??body?.request_id);
        if (record.job) copySources.set(record.job,{source,selection,selected});
      }
      else record={...job,tasks:job.tasks.length,asset:job.quote.asset,meter:job.quote.meter,budget:String(job.quote.budget),
        selection,source_tasks_preview:selection === "missed" ? selected.slice(0,12).map(index=>index + 1) : [],
        maximum_per_attempt:"180",affordable_first_attempt:true,dispatch_profile_qualified:true};
    } else if (endpoint === "/result-pickup/fa949341-eee9-47c9-9e8d-8aefd1663816/files/"+completedAttempt && method === "GET") {
      res.writeHead(200, {"Content-Type":"application/octet-stream","X-Pool-Plaintext-SHA256":resultDigest}).end(resultBytes);
      return;
  } else if (/^\/job\/[^/]+\/saved-result\/\d+$/.test(endpoint) && method === "GET") {
    const [, , job, , number] = endpoint.split("/");
    const task = tasks.get(job)?.find(row => row.shard + 1 === Number(number));
    if (task?.state !== "accepted" || !savedResultCopies.has(task.attempt)) {
      res.writeHead(404, {"Content-Type":"application/json"}).end(JSON.stringify({
        code:"result_no_saved_copy",error:"There is no verified copy saved by this client for this task.",
      }));
      return;
    }
    res.writeHead(200, {"Content-Type":"application/octet-stream","X-Pool-Plaintext-SHA256":resultDigest}).end(resultBytes);
    return;
    } else if (endpoint.startsWith("/result/") && method === "POST") {
    const hasPickup = url.searchParams.has("pickup"), hasTask = url.searchParams.has("task_number");
    if (hasPickup !== hasTask || (url.searchParams.has("job") && !hasPickup)) {
      return res.writeHead(400, {"Content-Type":"application/json"}).end(JSON.stringify({
        code:"result_invalid_reference",error:"The result reference is invalid. Refresh the task.",
      }));
    }
      const [, , sha, attemptId] = endpoint.split("/");
      const found = [...tasks].find(([,items]) => items.some(task => task.output_sha256 === sha && task.attempt === attemptId));
      if (!found) { res.writeHead(404).end(); return; }
      const [id, items] = found;
      items.find(task => task.attempt === attemptId).state = "accepted";
    savedResultCopies.add(attemptId);
      jobs.find(job => job.job === id).task_states = countTaskStates(items);
      res.writeHead(200, {"Content-Type":"application/octet-stream","X-Pool-Plaintext-SHA256":resultDigest}).end(resultBytes);
      return;
    } else if (endpoint === "/console/attempts/" + completedAttempt + "/transfers") {
      const demoTransfers = Array.from({length:27},(_,index) => ({
        id:`0bcd1234-48b9-4f8a-bf20-${String(index+1).padStart(12,"0")}`,
        kind:index < 2 ? "input" : "encrypted_result",issued_at:providerTime(-200_000 + index * 2000),
        source_admitted_at:index === 0 ? null : providerTime(-199_500 + index * 2000),
        source_reported_at:index === 1 ? providerTime(-199_250 + index * 2000) : null,
        receipt_at:[1,2,25].includes(index) ? providerTime(-199_000 + index * 2000) : null,
        validation_rejected_at:index === 2 ? providerTime(-198_500 + index * 2000) : null,
        verified_output:index === 25, resume_offset_bytes:index === 25 ? 65536 : null,
        segment_bytes:index === 25 ? 544 : null,
      }));
      const after = url.searchParams.get("after");
      const offset = after ? demoTransfers.findIndex(row=>row.id===after) + 1 : 0;
      if (after && !offset) { res.writeHead(404).end(); return; }
      const page = demoTransfers.slice(offset,offset+25);
      record = {version:1,attempt:completedAttempt,transfers:page,
        next_after:offset+page.length < demoTransfers.length ? page.at(-1).id : null};
    } else if (endpoint === "/console/attempts/" + completedAttempt) {
      const row = usage[0];
      record = {...row,node:worker,assigned_at:row.issued,started_at:usageStarted,
        result_available_at:usageAvailable,activity:usageActivity,elapsed_seconds:2.5,settlement:row.hold_state};
    } else if (endpoint === "/trace/" + completedAttempt) {
        const row = usage[0];
        record = {summary:{...row,status:row.state,node:worker,assigned_at:row.issued,
          started:usageStarted,result_available_at:usageAvailable,activity:usageActivity,cpu_usage_us:row.cpu_us,
          hold:row.hold_state,asset:row.tariff.asset},events:[],evidence:[],transfers:[],next_after:null};
      } else if (endpoint.startsWith("/trace/")) {
          const laterPage = url.searchParams.has("after");
    record = {
      summary: {
        attempt:id, status:"started", node:worker, assigned_at:providerTime(-4_000),
        started:providerTime(0), provider_last_seen:providerTime(25_000),
        lease_expires:providerTime(300_000), reconnect_deadline:providerTime(120_000),
        tariff:{asset:"contribution",meter:"cpu-v1"}, hold:"held",
      },
      events:[], evidence:[], transfers:laterPage ? [] : [{
        id:attempt, issued_at:providerTime(-3_000), kind:"input",
        confirmation:{observed_at:providerTime(-1_000)},
      }], next_after:laterPage ? null : attempt,
    };
          res.setHeader("Content-Type","application/json");
          res.end(JSON.stringify(record).replace('"events":[]', '"events":[{"sequence":9223372036854775807}]'));
          return;
        }
        else if (endpoint.startsWith("/v1/jobs/") || endpoint.startsWith("/job/")) {
          const target = method === "POST" && endpoint.endsWith("/cancel") ? endpoint.split("/").at(-2) : id;
        const job = allJobs.find(row => row.job === target);
          const allTasks = tasks.get(target) ?? [];
          if (!job) { res.writeHead(404).end(); return; }
          const canCancel = !job.cancelled && allTasks.some(task => ["queued","leased","awaiting_delivery"].includes(task.state));
          if (method === "POST" && endpoint.endsWith("/cancel")) {
            if (canCancel) {
              job.cancelled = true;
              for (const task of allTasks) {
                if (["queued","awaiting_delivery"].includes(task.state)) {
                  task.state = "cancelled";
                  delete task.pending_reason;
                }
                if (task.state === "leased") task.attempt_state = "cancel_requested";
              }
              job.task_states = countTaskStates(allTasks);
              delete job.pending_reason;
          delete job.pending_reason_code;
          delete job.pending_reason_since;
          delete job.pending_funding;
              record = {cancel_requested:true,outcome:"requested"};
            } else {
              record = {cancel_requested:!!job.cancelled,outcome:job.cancelled?"already_requested":"nothing_to_cancel"};
            }
          } else {
        const pickup = jobProgressSnapshot(job);
        const after = url.searchParams.get("after");
        const cursor = after && allTasks.find(task => task.task === after);
        if (after && !cursor) { res.writeHead(404).end(); return; }
        const pendingOnly = url.searchParams.get("ready_only") === "true";
        const needsAttention = url.searchParams.get("needs_attention") === "true";
    const taskNumber = url.searchParams.get("task_number");
    if ((pendingOnly && needsAttention) || (taskNumber !== null &&
      (after || pendingOnly || needsAttention || !/^(?:[1-9][0-9]{0,3}|10000)$/.test(taskNumber)))) {
      res.writeHead(422).end(); return;
    }
        const eligible = allTasks.filter(task => task.shard > (cursor?.shard ?? -1) &&
      (taskNumber === null || task.shard + 1 === Number(taskNumber)) &&
          (!pendingOnly || readyToCollect(job,task)) &&
          (!needsAttention || task.stage === "recovering" || ["expired","failed","completed_uncollected"].includes(task.state)));
        const page = eligible.slice(0,100);
      const copy = copySources.get(target);
      const source = jobs.find(job => job.job === copy?.source);
      const related = jobs.filter(job => copySources.get(job.job)?.source === target)
        .sort((a,b) => b.created.localeCompare(a.created) || b.job.localeCompare(a.job));
      const recentCopies = related.slice(0,5).map(job => {
        const states = countTaskStates(tasks.get(job.job));
        const state = job.cancelled ? "cancellation_recorded"
          : states.leased ? "in_progress" : states.queued ? "queued"
          : states.awaiting_delivery ? "awaiting_output"
          : states.expired || states.failed || states.completed_uncollected ? "needs_attention"
          : "finished";
        return {job:job.job,label:jobNames(job).label,created:job.created,
          selection:copySources.get(job.job).selection,task_count:job.task_count,state};
      });
      record = {tasks:page.map(task=>({...task,input:definitions.get(target)?.tasks[task.shard],
        source_shard:copy?.selected[task.shard]})),
            next_after:eligible.length > page.length ? page.at(-1).task : null,
          detail:{definition:{template:job.template},
            cancelled:!!job.cancelled,task_states:countTaskStates(allTasks),ready_to_collect:pickup.ready_to_collect,
            recovering_tasks:allTasks.filter(task => task.stage === "recovering").length,
          first_pickup_deadline:pickup.first_pickup_deadline ?? null,first_start_deadline:pickup.first_start_deadline ?? null,pending_reason:job.pending_reason ?? null,
          pending_reason_code:job.pending_reason_code ?? null,pending_reason_since:job.pending_reason_since ?? null,
          pending_funding:job.pending_funding ?? null,...jobNames(job),
          scheduled_run:jobOrigins.get(target) ?? null,
          copy_source:source ? {job:source.job,label:jobNames(source).label,selection:copy.selection} : null,
          recent_copies:recentCopies,more_copies:related.length>5,
              can_run_missed: !job.cancelled &&
            allTasks.every(t=>["accepted","expired","failed","completed_uncollected","cancelled","terminated"].includes(t.state)
              && t.previous_attempt_state !== "termination_unconfirmed") &&
            allTasks.some(t=>["expired","failed","completed_uncollected"].includes(t.state)),
          cancellation:{
              can_request:canCancel,
              awaiting_provider:allTasks.filter(task => task.attempt_state === "cancel_requested").length,
              unconfirmed:allTasks.filter(task => task.previous_attempt_state === "termination_unconfirmed").length,
            }}};
          }
        } else if (endpoint === `/console/admin/accounts/${account}/manage` && method==="POST" && body?.action==="contain_account") {
          if (!showAdmin || view !== sessionView) return res.writeHead(403).end();
          directory[0].disabled=true;
          pendingEnrollments=0;
          record={updated:true};
        } else if (endpoint.endsWith("/provider-enrollment") && method==="POST" && showAdmin) record={token:"a".repeat(64),expires:future(),pending:++pendingEnrollments};
        else if (endpoint.endsWith("/manage") && method==="POST" && showAdmin && body?.action==="revoke_enroll_tokens") {
          pendingEnrollments=0;
          record={updated:true};
        }
        else if (endpoint.endsWith("/activity")) record={username:"North Lab",account,usage:adminUsage,capacity,
          fleet:demoFleet({owner:account,includeRecords:false}),
          jobs_needing_attention:[{job:jobId,account,template:"line-stats",state:"failed",created:now()},
            {job:queuedInvestigationJob,account,template:"wav-flac",state:"queued",created:now(),pending_reason:"No eligible pool capacity"}],
          access:{disabled:directory[0].disabled,sessions:directory[0].disabled?0:1,consumer_tokens:directory[0].disabled?0:1,pending_enrollments:pendingEnrollments,administrator:false,pools:["demo"],spend_limits:[],identity_managed:false}};
        else if (endpoint.startsWith("/v1/schedules/") && endpoint.endsWith("/timing") && method === "PATCH") {
        const id = endpoint.split("/")[3];
        const row = scheduled.find(item => item.id === id);
        const definition = id === scheduleId ? savedSchedule : batchSchedules.get(id);
        if (!row || !definition) { res.writeHead(404).end(); return; }
        if (body.revision !== row.revision) {
          res.writeHead(409,{"Content-Type":"application/json"}).end(JSON.stringify({code:"schedule_revision_conflict"}));
          return;
        }
        if (!["once","cron"].includes(body.timing.kind)) { res.writeHead(400).end(); return; }
        const next = previewSchedule(body.timing);
        if (!next.length) { res.writeHead(422).end(); return; }
        definition.timing = body.timing;
        row.kind = body.timing.kind;
        row.timezone = body.timing.timezone;
        row.next_at = next[0];
        row.revision++;
        advanceScheduleControl(row);
        record = {schedule:id,revision:row.revision,next};
    } else if (endpoint === `/v1/schedules/${scheduleId}/definition` || endpoint === `/schedule/${scheduleId}`) {
          const row = scheduled.find(item => item.id === scheduleId);
          if (method === "PUT") {
            if (body.revision !== row.revision) { res.writeHead(409).end(); return; }
            const cap = exactBudget(bytes, record => record.definition.job.quote.budget);
            body.definition.job.quote.budget = JSON.rawJSON(cap);
            Object.assign(savedSchedule, body.definition);
            row.timezone = savedSchedule.timing.timezone;
            row.revision++;
            advanceScheduleControl(row);
          }
          record = {...row,...savedSchedule,control_revision:scheduleControlRevision(row),budget_base_units:savedSchedule.job.quote.budget.rawJSON};
        }
    else if (method === "POST" && /^\/(?:v1\/schedules|schedule)\/[^/]+\/(?:pause|resume)$/.test(endpoint)) {
      const operation = endpoint.split("/").at(-1);
      const schedule = scheduled.find(row => row.id === endpoint.split("/").at(-2));
      if (!schedule) { res.writeHead(404).end(); return; }
      const fault = scheduleControlFaults.get(schedule.id);
      fault?.writes.push(operation);
      if (url.searchParams.get("if_control_revision") !== scheduleControlRevision(schedule)) {
        res.writeHead(409,{"Content-Type":"application/json"}).end(JSON.stringify({
          code:"schedule_control_conflict",error:"Schedule changed since it was checked. Review its current status before trying again.",
        }));
        return;
      }
      if (fault?.drop === "before") { interruptScheduleResponse(res); return; }
      schedule.paused = operation === "pause";
      advanceScheduleControl(schedule);
      if (fault?.drop === "after") { interruptScheduleResponse(res); return; }
          record={updated:true};
        } else if ((endpoint.startsWith("/v1/schedules/") && endpoint.endsWith("/definition")) ||
            /^\/schedule\/[a-f0-9-]{36}$/.test(endpoint)) {
          const id = endpoint.split("/")[3] ?? endpoint.split("/")[2];
          const schedule = scheduled.find(row => row.id === id);
          const entry = batchSchedules.get(id);
      const fault = scheduleControlFaults.get(id);
      if (fault?.writes.length && fault.statusFailures > 0) {
        fault.statusFailures--;
        res.writeHead(503).end();
        return;
      }
          if (!schedule || !entry) { res.writeHead(404).end(); return; }
          record = {...entry,...schedule,control_revision:scheduleControlRevision(schedule),options:entry.options ?? {max_active_runs:1,catch_up_count:0}};
        } else if (/^(?:\/v1\/schedules\/[^/]+\/occurrences|\/schedule\/[^/]+\/history)\/[^/]+$/.test(endpoint)) {
          const parts = endpoint.split("/");
          const rows = scheduleRuns.get(parts.at(-3)) ?? [];
          const run = rows.find(item => item.id === parts.at(-1));
          if (!run) { res.writeHead(404).end(); return; }
          record={...run,snapshot:{template:"line-stats"}};
        } else if (/^\/schedule\/[a-f0-9-]{36}\/history$/.test(endpoint) || /^\/v1\/schedules\/[a-f0-9-]{36}$/.test(endpoint)) {
          const id = endpoint.startsWith("/v1/") ? endpoint.split("/")[3] : endpoint.split("/")[2];
      const fault = scheduleControlFaults.get(id);
      if (fault?.writes.length && fault.historyFailures > 0) {
        fault.historyFailures--;
        res.writeHead(503).end();
        return;
      }
          const rows = scheduleRuns.get(id) ?? [];
          const after = url.searchParams.get("after");
          const cursor = rows.findIndex(run => run.id === after);
          if (after && cursor < 0) { res.writeHead(404).end(); return; }
          record = rows.slice(cursor+1,cursor+101);
        }
        else {res.writeHead(404).end();return;}
    }
    res.setHeader("Content-Type","application/json");
    res.end(JSON.stringify(record));
  } catch {
    res.writeHead(400,{"Content-Type":"application/json"}).end(JSON.stringify({error:"Invalid demo request"}));
  }
}).listen(port, "127.0.0.1", function () {
  console.log(`Demo only: http://127.0.0.1:${this.address().port}/`);
});
