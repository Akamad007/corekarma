export type Scope = "consumer" | "admin" | "audit";
type Step = readonly [page: string, label: string, purpose: string];

const administration: Step[] = [
  ["customers", "Customers", "Find an account to review its usage, revoke access or issue an enrollment token for a provider."],
  ["invitations", "Invitations", "Invite a new customer privately. Check the expiry or revoke an unused invitation."],
  ["capacity", "Fleet", "Compare registered and online capacity. Check a machine’s last report before approving its offer."],
  ["catalog", "Workloads", "Review signed workload definitions and check which versions are allowed to run."],
  ["jobs", "Jobs", "Inspect the tasks and attempts behind a delayed or failed job before recommending a retry."],
  ["transfers", "Peer transfers", "Trace file transfers and verification without viewing the files."],
  ["billing", "Billing", "Check ledger entries when a customer asks about a charge or earning."],
  ["audit", "Audit log", "Trace account and policy changes back to the actor and time."],
];
const audit: Step[] = [
  ["jobs", "Recent jobs", "Inspect workload names and cancellations in your read-only view."],
  ["nodes", "Recent machine check-ins", "Check when each provider was last seen and whether admission has stopped."],
  ["wallets", "Account balances", "Compare balances and held amounts for each asset. Values here use base units."],
];

export function tourFor(scope: Scope, canIssueToken: boolean, database = false): Step[] {
  if (scope === "admin") return database ? [...administration,
    ["database", "Database", "Inspect redacted database rows. Review the impact and record a reason before changing memberships or admission limits."],
  ] : administration;
  if (scope === "audit") return audit;
  if (scope !== "consumer") return [];
  return [
    ["overview", "Overview", "Start with your setup checklist, work needing attention and results ready to collect."],
    ["settings", "Settings", canIssueToken
      ? "Generate a scoped token for the installed client. Use that client to register inputs and collect results directly from peers."
      : "Review account activity. Ask the operator for a scoped token to connect the installed client, register inputs and collect results."],
    ["machines", "My machines", "To share compute, request enrollment from the operator. Choose limits and sharing hours on the provider, then check its status here."],
    ["compute", "Compute & pools", "Compare offers and check compatibility. Recent contact alone does not guarantee an available machine."],
    ["catalog", "Workload catalog", "Choose an approved version and check its inputs before preparing a job."],
    ["new", "New job", "Select a registered file, task count and timing. Review the rate and spending cap before sending any work."],
    ["jobs", "Jobs", "Inspect attempts and waiting reasons. Collect ready outputs in the installed client before the pickup deadline."],
    ["batches", "Batch history", "Check receipts after uploading several jobs. Identify missed requests before resubmitting."],
    ["schedules", "Schedules", "Review future and recurring runs in their time zone. Pausing a schedule leaves existing jobs alone."],
    ["billing", "Usage & billing", "Compare available and reserved credits, then open a settlement to check measured CPU time and the rate."],
  ];
}

export type Setup = {
  canIssueToken?: boolean;
  hasNode?: boolean;
  has_peer?: boolean;
  has_inputs?: boolean;
  contribution_credits?: boolean;
  registration_bonus_status?: "awarded" | "legacy_grant" | "pending" | "disabled";
};

function contributionStep(setup: Setup) {
  const detail = "Only accepted work for other customers earns further credits. Running your own jobs is free.";
  switch (setup.registration_bonus_status) {
    case "awarded":
      return { done: true, text: "You received 10 credits once for qualifying a machine. " + detail };
    case "legacy_grant":
      return { done: true, text: "An earlier grant already funded this account. " + detail };
    case "disabled":
      return { done: undefined, text: "This pool has disabled contribution credits. Use your own machines for free." };
    case "pending":
      return { done: false, text: "During sharing hours, keep an approved CPU online and available for credit work from another active pool member. GPU inventory alone does not qualify. Further earnings require accepted work." };
    default:
      return { done: undefined, text: "Award status unavailable. Check Usage & billing or ask the pool operator." };
  }
}

type Task = { done: boolean | undefined; title: string; text: string; page: string; action: string };
export function checklistFor(setup: Setup, submitted?: number, verified?: number): Task[] {
  const registration = contributionStep(setup);
  const peer = setup.has_peer;
  const source = setup.has_inputs;
  const credit = setup.contribution_credits !== false;
  return [
    { done: true, title: "Sign in to your pool", page: "settings", action: "Account settings",
      text: "Your account links jobs, machines and usage." },
    { done: peer, title: "Connect the installed client", page: "settings", action: setup.canIssueToken ? "Client access" : "Settings",
      text: peer ? "A peer was registered. Keep your client available during file transfers."
        : (setup.canIssueToken ? "Generate a client token with job access." : "Request a client token from the operator.")
        + " Pair with the pool address and public CA certificate. Register an input to confirm your peer." },
    { done: setup.hasNode, title: "Enroll a machine",
      text: (setup.hasNode ? "Check its status here. Set resource limits, hours and permitted work on the machine itself."
        : "Ask the operator for an enrollment token. Set limits and permission to share on the provider.")
        + (credit ? "" : " This pool has disabled contribution credits. Use your own machines for free."),
      page: "machines", action: "My machines" },
    ...(credit ? [{ ...registration, title: "Earn 10 credits once", page: "billing", action: "Check credits" }] : []),
    { done: source, title: "Register an input", page: "catalog", action: "Check workloads",
      text: source ? "Confirm the file is still available on the registered peer."
        : "In the client, register a text file for Text statistics. The provider receives the file directly." },
    { done: submitted == null ? undefined : submitted > 0,
      title: "Submit a job", page: "new", action: "Prepare a job",
      text: "Check the pool, rate and cap. You need compatible capacity to start." },
    { done: verified == null ? undefined : verified > 0,
      title: "Verify a result", page: "jobs", action: "Inspect jobs",
      text: "Check progress here. Collect the output from the provider in your client before the pickup deadline." },
  ];
}
