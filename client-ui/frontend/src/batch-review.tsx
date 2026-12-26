import type { ReactNode } from "react";

type Units = string;
interface Allowance {
  remaining_base_units: Units;
  over_limit: boolean;
  below_immediate_first_attempts: boolean;
  resets_at: string;
}
interface Funding {
  asset: string;
  immediate: Units;
  one_time: Units;
  recurring_per_occurrence: Units;
  immediate_first_attempt_count: number;
  immediate_first_attempt_total: Units;
  available: Units | null;
  balance_below_immediate_first_attempts: boolean;
  spending_allowances: { daily: Allowance; monthly: Allowance; observed_at: string } | null;
}
type ReviewWarning = { entry: number } & (
  | { code: "gpu_overflow_billable"; tariff: unknown; retry_board_pricing: unknown }
  | { code: "pool_not_listed"; asset: string; pool: string }
  | { code: "cap_below_first_attempt" | "balance_below_first_attempt"; asset: string; maximum_per_attempt: Units; available: Units | null }
  | { code: "pool_fit"; pool: string; status: string }
);
export interface BatchReview {
  total: number;
  immediate: number;
  one_time: number;
  recurring: number;
  funding: Funding[];
  invalid: { entry: number; message: string }[];
  named_requests?: { entry: number; label: string }[];
  warnings?: ReviewWarning[];
  pool_fit: { sampled_at: string; entries: { status: string }[] } | null;
  checked_at: string;
  pools_checked: boolean;
  balances_checked: boolean;
}
export interface ReviewFormatting {
  formatDate: (time: string) => string;
  formatAmount: (asset: string, units: Units | bigint | null) => string;
  formatMillionths: (units: Units) => string;
  assetName: (asset: string) => string;
  gpuOverflowTerms: (tariff: unknown, pricing: unknown) => string;
  poolFitLabel: (status: string) => string | undefined;
}

function warningText(row: ReviewWarning, fmt: ReviewFormatting): string {
  switch (row.code) {
    case "gpu_overflow_billable":
      return fmt.gpuOverflowTerms(row.tariff, row.retry_board_pricing);
    case "pool_not_listed":
      return row.asset === "owner"
        ? `No owned machine has reported the pool “${row.pool}”. Check job.pool and the machine’s sharing policy.`
        : `No membership is listed for “${row.pool}”. Choose an accessible pool in job.pool or request access.`;
    case "cap_below_first_attempt":
      return `Set job.quote.budget to at least ${row.maximum_per_attempt} in the file (${fmt.formatAmount(row.asset, row.maximum_per_attempt)}), or lower the resource limits or rate.`;
    case "balance_below_first_attempt":
      return `The first attempt may reserve ${fmt.formatAmount(row.asset, row.maximum_per_attempt)}. The current available balance is ${fmt.formatAmount(row.asset, row.available)}.`;
    case "pool_fit": {
      const details: Record<string, string> = {
        definition_unavailable: "The coordinator could not review this job. Check the approved workload version, registered inputs and pool access.",
        profile_unavailable: "The requested GPU profile is not qualified for dispatch.",
      };
      const message = details[row.status] ?? fmt.poolFitLabel(row.status) ?? "Compatibility could not be determined from current provider reports.";
      return `Pool “${row.pool}” · ${message}`;
    }
    default:
      return "Review funding and compute pool access before sending.";
  }
}

function ReviewTable({ id, label, columns, rows, empty = "", className = "" }: {
  id: string; label: string; columns: string[]; rows: ReactNode[][]; empty?: string; className?: string;
}) {
  return <div id={id} className={"table-wrap " + className} role={rows.length ? "region" : undefined}
    tabIndex={rows.length ? 0 : undefined} aria-label={label}>
    {rows.length ? <table><thead><tr>{columns.map(column => <th key={column} scope="col">{column}</th>)}</tr></thead>
      <tbody>{rows.map((cells, index) => <tr key={index}>{cells.map((cell, index) => <td key={index}>{cell}</td>)}</tr>)}</tbody>
    </table> : empty}
  </div>;
}

function FundingCheck({ row, fmt }: { row: Funding; fmt: ReviewFormatting }) {
  const amount = (value: Units | bigint) => fmt.formatAmount(row.asset, value);
  const shortfall = (remaining: Units) => amount(BigInt(row.immediate_first_attempt_total) - BigInt(remaining));
  const blocked = row.balance_below_immediate_first_attempts;
  const allowances = row.spending_allowances;
  const n = row.immediate_first_attempt_count;
  return <li><strong>{fmt.assetName(row.asset)}</strong>
    <p>{n} {n === 1 ? "first attempt" : "first attempts"} may need {amount(row.immediate_first_attempt_total)} together.</p>
    <ul className="batch-check-notes">
      <li className={blocked ? "quote-funding-warning" : undefined}><strong>Available balance</strong>{" · "}
        {row.available == null ? "Could not check" : `${amount(row.available)} available${blocked ? ` · ${shortfall(row.available)} short` : ""}`}
      </li>
      {(["daily", "monthly"] as const).map(key => {
        const period = allowances?.[key];
        const warning = period?.below_immediate_first_attempts;
        const status = period?.over_limit ? " · Already over limit" : period && warning ? ` · ${shortfall(period.remaining_base_units)} short` : "";
        return <li key={key} className={warning ? "quote-funding-warning" : undefined}>
          <strong>{key === "daily" ? "Daily allowance" : "Monthly allowance"}</strong>{" · "}
          {period ? `${amount(period.remaining_base_units)} left${status}` : "Could not check"}
          {period?.resets_at && <span className="batch-funding-reset"> · Resets {fmt.formatDate(period.resets_at)}</span>}
        </li>;
      })}
    </ul>
    {allowances?.observed_at && <p className="subtle">Allowances checked {fmt.formatDate(allowances.observed_at)}</p>}
  </li>;
}

export function ReviewDetails({ review, fmt, viewBalances }: { review: BatchReview; fmt: ReviewFormatting; viewBalances: () => void }) {
  const names = new Map(review.named_requests?.map(row => [row.entry, row.label]));
  const nameFor = (entry: number) => `Request ${entry}${names.has(entry) ? " · " + names.get(entry) : ""}`;
  const issues = new Map<number, string[]>();
  for (const warning of review.warnings ?? []) {
    const list = issues.get(warning.entry) ?? [];
    list.push(warningText(warning, fmt));
    issues.set(warning.entry, list);
  }
  const paid = review.funding.some(row => row.asset !== "owner");
  const completed = [review.pools_checked ? "Pool access checked" : "Pool access unavailable"];
  if (paid) completed.push(review.balances_checked ? "Balances checked" : "Balances unavailable");
  if (review.pools_checked || (paid && review.balances_checked)) completed.push(fmt.formatDate(review.checked_at));
  const fit = review.pool_fit;
  const funding = review.funding.filter(row => row.immediate_first_attempt_count > 0);
  const caps = ([
    { field: "immediate", title: "Run now", count: review.immediate },
    { field: "one_time", title: "Run once later", count: review.one_time },
    { field: "recurring_per_occurrence", title: "Per recurring run", count: review.recurring },
  ] as const).filter(column => column.count > 0);

  return <>
    <details id="batch-request-names" hidden={!names.size}>
      <summary id="batch-request-names-summary">{names.size} named {names.size === 1 ? "request" : "requests"}</summary>
      <ol id="batch-request-names-list">{[...names].map(([entry, label]) => <li key={entry} value={entry}><bdi>{label}</bdi></li>)}</ol>
    </details>
    <div id="batch-invalid" hidden={!review.invalid.length}>
      <h3>Fix before sending</h3><p className="subtle">Entry numbers follow the order in your file. Entries listed here cannot be submitted.</p>
      <ReviewTable id="batch-invalid-rows" className="batch-review-rows" label="Batch entries that need changes"
        columns={["Entry", "Field to fix"]} rows={review.invalid.map(row => [nameFor(row.entry), row.message])} />
    </div>
    <div id="batch-checks" hidden={review.total === review.invalid.length}>
      <h3>Account checks before sending</h3><p id="batch-account-check" className="subtle">{completed.join(" · ")}</p>
      <p id="batch-pool-fit" className="subtle">{fit
        ? `Recent provider reports matched ${fit.entries.filter(row => row.status === "reported_match").length} of ${fit.entries.length} definitions. Snapshot taken ${fmt.formatDate(fit.sampled_at)}`
        : "Provider compatibility check unavailable. Workload fit will be checked at dispatch."}</p>
      <div id="batch-spending-check" className="batch-spending-check" hidden={!funding.length}>
        <h4>Funding for immediate jobs</h4><p className="subtle">One attempt per request with enough in its job cap. Funding is checked again at dispatch, including scheduled runs.</p>
        <ul id="batch-funding-checks" className="batch-funding-checks">{funding.map(row => <FundingCheck key={row.asset} row={row} fmt={fmt} />)}</ul>
        <button type="button" className="secondary" id="batch-view-balances" onClick={viewBalances}>View balances and allowances</button>
      </div>
      <div id="batch-warnings" hidden={!issues.size}><h4>Entries to review</h4>
        <ReviewTable id="batch-warning-rows" className="batch-review-rows" label="Batch funding and provider compatibility"
          columns={["Entry", "What to check"]} rows={[...issues].map(([entry, messages]) => [nameFor(entry),
            <ul>{messages.map((message, index) => <li key={index}>{message}</li>)}</ul>])} />
      </div>
    </div>
    <h3>Spending caps by timing</h3>
    <ReviewTable id="batch-funding" label="Spending caps by timing" columns={["Funding asset", ...caps.map(x => `${x.title} (${x.count})`)]}
      rows={review.funding.map(row => [row.asset === "owner" ? "Own machines" : fmt.assetName(row.asset),
        ...caps.map(x => row.asset === "owner" ? "No charge" : fmt.formatMillionths(row[x.field]))])} empty="No spending caps to review." />
    <p className="subtle"><span id="batch-recurring-explanation" hidden={!review.recurring}>Recurring amounts cover one occurrence per schedule. </span>Workload fit, capacity and funds are checked again at dispatch.</p>
  </>;
}
