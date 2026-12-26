// Tour actions only navigate. No uploads, payments, or sharing changes.
export const tour = [
  ["capacity-workspace", "Find compute", "Choose a pool with eligible machines", "Check the runtime, price and available CPU. A registered machine can be offline or outside sharing hours."],
  ["peer-health", "Transfer health", "Keep files between trusted peers", "Verify provider keys and private IPs before sending inputs. Keep the desktop running until the provider gets your files. Check transfer reports here."],
  ["new-job", "New job", "Run one small job first", "Select an approved workload and input, then review your pool, timing, quote and cap. Try Text statistics if available. Parallel tasks in one job share its budget."],
  ["batch-workspace", "Job batches", "Send independent requests together", "Register inputs and download the ten-job example. Review up to 200 requests per batch. Retry unconfirmed entries with their original IDs to avoid duplicate jobs."],
  ["schedule-workspace", "Schedules", "Decide when work becomes eligible", "Choose a timezone in New job and preview future runs. Capacity can change. Pausing a schedule prevents future runs. Cancel an active job separately."],
  ["job-history", "My jobs", "Track work and collect results", "Inspect attempts, resolve blocked work or cancel a job. Collect available results before the pickup deadline. The desktop verifies the download."],
  ["provider-setup", "Share compute", "Offer capacity on your terms", "Enroll a qualified Linux provider. Choose resource limits, trusted accounts and sharing hours locally. The desktop alone never makes this machine a provider."],
  ["my-machines", "My machines", "Check what the pool can use", "Review each registration and its readiness. Ask the pool operator to approve membership and capacity. Pause or stop work on the provider itself."],
  ["account-usage", "Usage & balances", "Check what you pay and earn", "Inspect reservations and settled charges. Earn 10 credits once for your first eligible shared offer, then earn only from accepted credit-funded work for others."],
  ["payments-workspace", "Payments", "Keep credits separate from cash", "Check whether test payments are enabled. Contribution credits have no cash value. A payment redirect cannot confirm your balance."],
  ["automation-workspace", "Automation", "Delegate only the access you intend", "Use a monitoring token for an assistant that only tracks jobs. Enable job submission and result collection separately. Sign out to end the local session."],
] as const;

export type Activity = {
  granted_base_units?: string;
  registration_bonus_base_units?: string;
};

export function registrationStatus(activity?: Activity | null) {
  if (activity === null) return "No contribution wallet yet";
  const bonus = activity?.registration_bonus_base_units;
  const grants = activity?.granted_base_units;
  if (typeof grants !== "string" || !/^\d+$/.test(grants)) return "Unknown";
  if (bonus === "10000000" && BigInt(grants) >= 10_000_000n) return "10 credits awarded";
  if (bonus !== "0") return "Unknown";
  return BigInt(grants) > 0n ? "Previously funded" : "No award yet";
}

export type Progress = { jobs?: number; verified?: number; activity?: Activity | null };
export function checklist({jobs, verified}: Progress) {
  return [
    ["Connect this desktop", "Before sharing files, confirm the provider key and private LAN settings. Keep this desktop running.", "peer-health", true],
    ["Submit a job", "Check capacity and review the quote before confirming.", "new-job", completed(jobs)],
    ["Collect a verified result", "Open My jobs and download an output before it expires.", "job-history", completed(verified)],
  ] as const;
}

function completed(count?: number) {
  return count !== undefined && Number.isSafeInteger(count) && count >= 0 ? count > 0 : undefined;
}
