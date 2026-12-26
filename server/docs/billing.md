# Charging and payments

## Enable contribution credits

On a trusted private pool, restart the coordinator with
`POOL_ENABLE_CONTRIBUTION_CREDITS=true`. The Docker launcher forwards the
setting to the server container. Job execution is disabled until contribution credits are enabled. Every new job requires a funded reservation, including in a private pool.

1. Add the consumer and provider accounts to the same pool with
   `compute-server pool-member ACCOUNT POOL`.
2. Approve the Linux provider's signed capacity report in **Administration → Fleet**.
3. In the provider's local policy, allow the consumer account, the pool,
   approved templates, and the `contribution` asset. Set
   `"paid_cpu_meter": "cpu-v3"` to match new jobs from the guided builders.
4. Bring the approved machine online during its sharing hours. Enable an
   eligible CPU offer for another active member of this pool. The first
   qualifying poll earns the owner **10 credits** automatically. Each person
   who needs starting credits must qualify their own machine. Signing up,
   joining a pool and submitting jobs earn nothing.
5. Submit an approved CPU job with **Contribution credits**, a rate ceiling,
   and a spending cap. Review the measured charge in **Usage & Billing**.

Completed jobs retain their original billing records. Previously queued owner
jobs cannot start. Submit a new credit-funded job or update the schedule with
explicit credit terms. Cash-funded jobs and GPU activity billing are unavailable
for dispatch.

## One-credit jobs

The minimum is 1,000,000 microcredits for a fully accepted contribution job.
Each scheduled occurrence is a new job. A batch of ten separate jobs has ten
minimums, while one ten-task job has one. The server divides the minimum by
the original task count and gives one extra microcredit to the lowest
zero-based indices until the remainder is exhausted. The signed assignment
binds both index and count. The share stays with the task on retry.

- **CPU** uses `cpu-v3`. Charge the greater of the task share and measured
  aggregate CPU time multiplied by the agreed rate. Apply this floor before
  adding the existing payer-provider carry. For three tasks with measured
  costs of 500,000, 100 and 0 microcredits, the accepted charges are
  500,000, 333,333 and 333,333. Total cost is 1.166666 credits.
- **GPU** uses `gpu-result-v1` only by explicit selection. Each accepted
  vector result earns its task share. CPU and GPU time have zero rates.
  For two tasks the price is 0.5 credits each. The price is independent of
  elapsed time, GPU model, allocation, activity and missing samples.
- Failed, cancelled and uncollected tasks release their holds without a
  charge. Partial completion pays only accepted shares. For CPU, budget for
  the quoted maximum if all tasks must be able to finish. A lower cap can
  leave later tasks waiting or expired. Reservations never override the cap.

New contribution submissions require these terms. Old attempts retain
their signed tariff. Edit old contribution schedules to adopt the new meter
and approve the budget. Until then, future runs record authorization denied.
Quotes show the highest task hold and `maximum_per_run_base_units` for all
tasks, one attempt each. Neither is a charge.

## Opt in to verified GPU results

Use matching Hub and Node builds. Use two distinct approved accounts
in the same private pool. Only the verified, recipient-encrypted
`vector-add/1` workload with zero retries is eligible.

1. Qualify the exact NVIDIA device, sandbox and pinned image. Configure
   `POOL_OWNER_GPUS` with the approved `NODE_UUID=GPU-UUID` pair.
2. Set both `POOL_ENABLE_CONTRIBUTION_CREDITS=true` and
   `POOL_ENABLE_GPU_RESULTS=true` on the coordinator. Restart after review.
3. The machine owner must allow the tenant, pool, UUID, template and image,
   enable the `contribution` asset, set `paid_gpu_results` to true locally
   and accept zero time rates. Keep existing rate floors if the fixed fee
   is unacceptable. The default is off.
4. Submit with the fixed result meter. The consumer checks the deterministic
   sum against the original input before signing acceptance. The server
   checks the delivery evidence, signed assignment and held amount before
   transferring credits. This verifies the result, not GPU execution on a
   malicious host. Shared-device activity remains unknown.

Active-time quotes are separate. They cannot dispatch or convert into
fixed-price jobs. Embeddings are unavailable until a supported credit tariff is approved.

## One-time registration award

New accounts start at zero. A credit-enabled coordinator must see a live
provider with a trusted supervisor, a fresh capacity report that matches
administrative approval, an open local policy and a usable, signed CPU
workload. The policy must allow another active member, the same pool, image
digest, isolation profile and the `cpu-v3` contribution tariff. Leave time
for the launch allowance when sharing must finish before closing. A GPU-equipped
host can qualify through CPU sharing. GPU-only work cannot earn a registration award.

The award is once per account and approved host fingerprint in this pool.
Two concurrent registrations compete on unique keys in PostgreSQL. The
winning transaction records the approval, node and report IDs, transfers
10,000,000 microcredits from the issuance account, and records
`credits.registration_awarded`. A failed commit rolls back all three.
New polls, new devices, re-enrollment, changing hours or spending down to
zero never renew the award. The host fingerprint deters reuse. It cannot
prove a person's identity or prevent a dishonest administrator from
presenting a different device. Review membership and capacity before approval.

Migration 67 preserves earlier grants and counts those accounts as funded.
Providers earn additional credits when other accounts pay for accepted work.
Self-owned jobs and time online earn nothing.

## Administrator grants

Open **Administration → Customers**, inspect a customer, then open
**Access, sessions and spending limits → Grant compute credits**. A
platform administrator can grant 1 to 1,000 whole credits at a time to
an enabled customer. The reason, actor, amount and grant ID appear in
the customer audit log. Retrying the same request confirms the original
grant. PostgreSQL commits the grant record, balanced transfer and audit
event together.

These grants are separate from the one-time registration award. They
fund compute usage and cannot become cash payable.

## CPU metering and settlement

CPU-only receipts can settle only the CPU tariff. The coordinator checks the attempt and fence and binds a paid hold to its job, asset, consumer and provider. Owner settlement checks node ownership and the absence of an exchange hold. The GPU rate remains visible in a GPU quote while GPU activity billing awaits qualification.

For new CPU contribution jobs, select `cpu-v3` and set
`"paid_cpu_meter": "cpu-v3"` locally. The carry belongs to one payer,
provider and asset. At 500,000 microcredits per CPU-second a single task
using 3,000,001 microseconds costs 1,500,000 microcredits and leaves half
a microcredit toward later work. If a minimum applies, the previous
fraction is preserved. The covered usage cannot be charged twice.

For every paid `cpu-v2` or `cpu-v3` settlement, the coordinator signs the manifest hash, provider, measured microseconds, incoming and outgoing fractions, and charge. The verifier checks these against the signed execution and dispatch. The incoming balance is a coordinator accounting assertion. PostgreSQL row locks, the per-attempt hold, immutable evidence and the ledger transaction keep concurrent settlements, rollbacks and retries consistent. Back up the carry table with the ledger.

The legacy `cpu-v1` tariff floors each accepted attempt independently. Existing policies that omit `paid_cpu_meter` keep those terms. Upgrading a provider requires changing its local policy, and future paid submissions must request the matching meter. Each outstanding signed attempt keeps its original version. Historical owner receipts show a zero rate.

The quote, reservation and provider policy use the same per-attempt maximum. Multiply the timeout plus two seconds of metering tolerance by the CPU quota and CPU rate, then round up to the next whole micro-unit. Add the same duration times the exclusive device count and GPU-active rate. A 100-second request for one logical CPU at 30 microcredits per CPU-second and one GPU at 400 microcredits per estimated active second needs a ceiling of 43,860 microcredits. The legacy CPU-only ceiling for the same quota and duration is 3,060. For a single-task `cpu-v3` job the minimum raises this ceiling to 1,000,000. These figures describe spending authorization. A settled CPU charge uses measured usage. GPU activity billing remains disabled pending runtime and attribution qualification.

Withdrawing a consumer or provider from its exchange pool requests a stop for its leased and running attempts. The original hold stays in place until termination or fencing. Work that already reached delivery before withdrawal keeps its existing validation and settlement contract. Rejoining the pool permits a fresh claim. The previous attempt cannot resume. The withdrawal and each affected attempt appear separately in the outbox. New occurrences of a removed consumer's paid schedule record `authorization_denied`. The zero-price owner tariff is visible only in historical records.

A tariff is frozen on each signed attempt. Integer CPU microseconds are measured from the attempt-owned parent cgroup's aggregate `cpu.stat usage_usec`. The parent survives workload exit. The measurement includes sandbox processing charged to that cgroup and excludes the poller, peer transport and agent processes outside it. CPU, memory, scratch and timeout limits are declared before launch.

One micro-unit is one millionth of the named asset. For historical `cpu-v2`, divide `cpu_us × cpu_rate + carry_in` by 1,000,000. The quotient is the whole charge and the remainder is the next carry. RAM and scratch are included. There is no storage, transfer, reservation or platform fee in the implemented CPU tariff. A device held while idle earns nothing under an active-time tariff. CPU price alone does not determine throughput.

For example, 5,500,000 CPU microseconds at 1 microcredit per CPU-second settles
5 microcredits when the incoming fraction is zero. `cpu-v2` carries the remaining
0.5 microcredits. A legacy PostgreSQL recovery fixture starts with 122 microcredits, reserves
122, releases the hold on failover, and then settles the replacement once.
The consumer ends with 117 and the provider with 5.

A zero-price `owner` attempt requires the tenant to own the node. For the `contribution` exchange, both parties need operator pool membership, the provider must allow the tenant and tariff locally, and the consumer must have available funds. The wallet is locked while enforcing available balance, job/occurrence cap and UTC daily/monthly caps. PostgreSQL reads its clock after acquiring the payer wallet lock. That instant selects the UTC day and month for the cap check and is written to the hold. A transaction waiting across midnight counts in the period when the wallet actually authorizes it. Retries share the original job ceiling. The one-time registration transfer establishes initial credit supply. An accepted job transfers value. The PostgreSQL transfer row binds a debit, credit and equal amount in one asset. Journals and transfers reject updates and deletions.

Workload errors, rejected output, lost output, unconfirmed execution and cancelled attempts do not settle a compute charge. Holds release on terminal failure or fencing. A successfully received result settles once. The provider bears the risk of an unreachable consumer or withheld acknowledgement in this private-pool design. Cash purchases, contribution credits and provider cash payable are separate assets. Credits cannot be withdrawn as cash.

## Reconcile contribution credits

After database initialization, run this read-only check with the running
coordinator's database settings. For a native Linux release or the starter,
use its installation directory and operator environment.

```sh
./bin/compute-server reconcile-credits
```

For the separate **Docker coordinator kit**, run the check inside the
server container using the correct Compose project.

```sh
docker compose --env-file /dev/null -f compose.container.yaml exec -T server compute-server reconcile-credits
```

The command checks a single PostgreSQL snapshot. For each payer and provider,
it adds up the unrounded value of accepted `cpu-v2` and floor-adjusted `cpu-v3` work, then subtracts the
whole microcredits already transferred. The difference must match the stored
fraction, even when jobs finish out of order. It also checks individual
settlements against the receipt, rate and recorded proof. Legacy `cpu-v1`
jobs round down separately and never enter the carry calculation.

A discrepancy produces a nonzero exit, a total count and up to 25 findings.

| Finding | Identifier | What to compare |
| --- | --- | --- |
| `wallet_balance` | Account | Balance against all credits and debits |
| `wallet_holds` | Account | Reserved amount against open holds |
| `journal_transfer` | Journal | Issuer grant or matching settlement against the transfer |
| `registration_credit` | Account | Registration record or prior funding against its issuance transfer |
| `settled_hold` | Attempt | Positive charge against its single transfer |
| `cpu_charge` | Attempt | Accepted receipt, parties, frozen rate, charge and applicable fractions |
| `gpu_result_charge` | Attempt | Accepted device receipt, signed shard share and fixed result charge |
| `cpu_carry` | Payer account | Each provider's accumulated fraction against settled work |

Keep the original records for review. The check reads stored values. Verify
the signed attempt trace separately to authenticate the execution and
settlement evidence.

## Read your credit balance

Open **How your credit balance adds up** under **Usage & billing** on the
server or **Usage & balances** on the desktop. The breakdown covers the
account's full history, including jobs outside the current usage filter.

| Example | Credits |
| --- | ---: |
| One-time registration award | 10 |
| Earned from accepted results | 1.25 |
| Spent on accepted results | 1.75 |
| Total balance (10 + 1.25 − 1.75) | 9.5 |
| Reserved for open attempts | 3.5 |
| Available for new work (9.5 − 3.5) | 6 |

`GET /v1/balances`, `compute-cli balances` and the `pool_balances` MCP tool
return the contribution wallet's `credit_activity`. The field
`registration_bonus_base_units` is included in `granted_base_units`. Count it
only once. The fields `granted_base_units`, `earned_base_units` and `spent_base_units` are exact
decimal strings in microcredits. One credit equals 1,000,000 microcredits.
The web and desktop usage details show the incoming and outgoing fractions
for settled `cpu-v2` and `cpu-v3` contribution jobs.

## Exact quote amounts

`POST /v1/quote` returns `budget_base_units`, `maximum_per_attempt_base_units`,
and `available_wallet_base_units` as decimal strings. The wallet amount can
be null when the selected asset has no wallet record. The existing numeric
fields remain available to callers that read 64-bit integers exactly. Treat
the spending cap as an exact integer in job definitions.

## Usage statement exports

The account CSV contains every measured usage entry matching the applied job name or ID,
account role, funding type, and UTC assignment dates, up to 10,000 entries.
The coordinator rejects broader requests so the file always represents the
complete result for its filters. Staff reservation investigations are separate.
The `job_name` column shows the current name for jobs owned by the viewing
account. Provider rows for another account's job include its ID and workload.
The `machine_id` and `machine_name` columns identify machines owned by the
viewing account. Open **My machines → View usage** to scope the statement and
export to one machine, including revoked machines with recorded usage.

Machine totals cover all entries matching the current filters. CPU time sums
reported measurements, and the statement shows coverage when some are absent.
Settled machine earnings group by asset. A machine owner's own jobs may
contribute measured CPU time and do not contribute earnings.

`cpu_seconds` is aggregate measured CPU time, written with six decimal places.
`allocated_gpus` is a device count. This statement currently carries no GPU
activity measurement. Money and rates use integer millionths of their named
asset. When importing large integers into a spreadsheet, use text columns to
preserve all digits.

`funding_asset` identifies the attempt tariff. Read a final amount from
`settled_micro_units` with `settlement_asset` and `account_role`. Consumer
rows are charges, and provider rows are earnings. Cash-funded provider earnings
use `provider-payable-usd`. Held and released reservations keep their separate
fields. An empty measurement or settlement amount means the statement has no
value for that field.

## Stripe test mode

**Recent test orders** in Usage & billing and in the installed client’s
Payments workspace shows up to 25 purchases for the signed-in account.
If a checkout response is interrupted, check the original order first.
The same tab retains the order reference and amount, including when the
request never reached the pool. **Retry original checkout** reuses them.
Once the coordinator records an order, either dashboard can find it and
reopen checkout if Stripe still reports it open and unpaid. Order status is
readable while checkout is disabled. MCP exposes the same history through
`pool_recent_payment_orders`.

Give the service account a protected credential directory. Each Stripe secret must be a regular file owned by the service account or root, with group and other permissions cleared and a maximum size of 4 KiB. For rotation, create a new private file in the same directory, rename it over the old file and restart the server. A symlink as the final path component is rejected.

Each Stripe API response is limited to 256 KiB while reading. An unexpected resource type, mismatched lookup ID or invalid mode leaves the operation subject to its existing retry and reconciliation rules.

Local operation requires no payment credentials. To exercise Stripe test mode, configure owner-only files via `POOL_STRIPE_TEST_KEY_FILE` and `POOL_STRIPE_WEBHOOK_FILE`, plus an operator-selected HTTPS `POOL_STRIPE_RETURN_URL`. Configure the test webhook destination at `/v1/payments/webhook`. Only `sk_test_` keys are accepted. The adapter pins API version `2024-06-20`. Consumers can use `compute-cli purchase ORDER_UUID CENTS` for USD test Checkout and `compute-cli onboard` for a Connect account link. Open the returned link in a dedicated browser. The redirect never credits a balance.

Webhook verification authenticates the exact raw body and a timestamp within five minutes. PostgreSQL stores the unique event ID, type, object ID and body hash before acknowledgement. Checkout reconciliation retrieves the authoritative test session and verifies ownership, amount, currency and payment status before funding the wallet. A unique purchase operation prevents duplicate credit. Withdrawals consume provider-payable USD only. Refunds reserve unspent purchased balance. Retryable calls have stable idempotency keys. An uncertain external operation past its replay window requires reconciliation.

A Stripe transfer moves funds to a connected account. A bank payout is a separate Stripe operation. The code retains refund/dispute/reversal events for operator investigation and blocks affected cash workflows conservatively. A fully automated dispute lifecycle, country-specific fees, promised payout timing and live payment operation are outside this release. No Stripe account or live transaction was used to qualify the local CPU demonstration. Test the complete Checkout, Connect and reversal flow against your test account before relying on it. [Stripe webhook delivery](https://docs.stripe.com/webhooks) · [Separate charges and transfers](https://docs.stripe.com/connect/separate-charges-and-transfers)

## Recovering a payment request

Keep the UUID printed or supplied by the consumer. These commands use the same scoped credentials as the original request and read the coordinator's PostgreSQL record.

```sh
compute-cli payment-status order "$ORDER_ID"
compute-cli payment-status operation "$OPERATION_ID"
```

A Checkout order can be pending, credited, expired, or awaiting reconciliation. The coordinator retrieves an already-bound session by ID. A new HTTPS link is returned only for the recorded open, unpaid session after the caller's access is checked again. Checkout links use the Stripe-hosted checkout.stripe.com domain and onboarding links use connect.stripe.com. A risk event, suspension or expiry can prevent a subsequent action. An upstream action already in flight can still finish.

The coordinator starts a 23-hour retry window before calling Stripe to create a session or connected account. If no external ID was saved before that window closed, an operator must check Stripe before another creation. Stripe can prune an API v1 idempotency key after it is at least 24 hours old. An authenticated paid-session event can still bind and settle an older order. The coordinator verifies the order UUID, session, payment mode, test mode, currency, amount and payment intent. [Stripe idempotent requests](https://docs.stripe.com/api/idempotent_requests) · [Checkout Session status](https://docs.stripe.com/api/checkout/sessions/object) · [Connect onboarding](https://docs.stripe.com/connect/express-accounts)

A refund is identified by the caller, operation UUID, purchase order and amount. A transfer is identified by the caller, operation UUID and amount. Retrying the same request returns its original operation ID, including after a decline or an eligibility change. An operation record shows the current state, attempt count and any recorded review reason. A fresh withdrawal requires an eligible connected account and available payable balance. A first or uncertain external submission rechecks local eligibility and known risk events. A confirmed failed refund releases its hold. A partial or ambiguous transfer reversal retains its hold for review. Read-only status remains available when the Stripe adapter is disabled.

For a transport or process failure, check status before starting a new order. An unresolved upstream request may already have succeeded. Operators should compare the original UUID, external object, amount, destination and recorded journal before resolving a hold. The current risk gate is pool-wide. A received or unresolved dispute, refund-update or reversal event can hold new cash operations for other accounts until an operator reconciles it. Already-recorded operation and order statuses remain readable. [Stripe Transfer reversal fields](https://docs.stripe.com/api/transfers/object)

## Audit the test payment ledger

Use the coordinator's PostgreSQL connection settings to run this read-only check.

```sh
compute-server audit-payment-ledger
```

The command checks purchased USD and provider payable balances against the ledger.
It checks held funds against execution reservations and pending refunds or
transfers. It also checks that each credited purchase, settled refund or
transfer, and charged execution has the corresponding ledger movement.
It exits unsuccessfully on discrepancies and prints up to 25 findings with
local record IDs. It makes no requests to Stripe. Compare unresolved operations
with the matching Stripe test-account records before closing a review.

## Cash eligibility at launch

A purchased-USD claim locks the customer wallet before checking the provider's connected account and unresolved payment risk. The new hold, provider eligibility and risk check share one PostgreSQL transaction. Recording a new risk condition and authorizing a new cash-funded execution have a database-defined order. An in-progress eligibility update or risk writer defers dispatch. Staging and the final start authorization check again while the attempt is leased. An unresolved dispute that arrives between claim and start therefore blocks the start. The hold stays attached until normal cancellation or lease recovery releases it.

For refunds and provider transfers, the coordinator orders creation of the hold and each first or uncertain provider submission against incoming cash-risk events. If the event transaction rolls back, the operation can proceed. If the event commits first, a new request creates no hold. An existing operation awaiting submission keeps its hold for review. A status check for an operation with a known upstream ID can still reconcile its outcome.

A newly recorded `account.updated` notification suspends that provider's eligibility for new cash work and withdrawals in the same transaction. Workers read the current Connect status one at a time for that account. A successful refresh can enable transfers after outstanding updates have cleared. An early notification waits for the local account mapping within the bounded retry policy. Redelivery of an already recorded event leaves the current eligibility intact. Stripe can deliver notifications out of order and can deliver the same event more than once. [Stripe webhook delivery](https://docs.stripe.com/webhooks)

Dispute updates and movements of disputed funds, refund creation, updates or failures, and transfer reversals or failures enter the pool-wide cash review queue. Check the upstream object and related ledger entries before clearing an event. The event alone neither credits a wallet nor releases a hold. [Stripe event types](https://docs.stripe.com/api/events/types)

After an authorized start the frozen terms continue through receipt validation and settlement. A later dispute can still block a new withdrawal. This lets a provider finish work that was legitimately authorized. Contribution and owner-only jobs have independent authorization paths. Optional provider `asset_rate_floors` set separate CPU and GPU minima in microcredits or millionths of one USD per resource-second. CPU and GPU rates on a GPU quote must each meet the applicable floor.

## Board-specific GPU offers

### GPU memory failures

The owner-only preview accepts signed CUDA memory failure reports at
`POST /v1/node/{id}/gpu-memory-failure`. It reads the nominal VRAM class
from the approved device inventory. The supervisor reports usable MiB
separately. No credits change hands. A missing telemetry interval does
not count toward estimated GPU-active time.

During a retry the coordinator skips ineligible devices without blocking
unrelated shards. It checks the selected UUID and memory class again at
start. An identical report is acknowledged once per delivery without
another retry or charge. Conflicting reports are rejected.

GPU activity billing stays disabled until the NVIDIA profile qualifies.
For a future qualified offer, `quote.gpu_overflow.charge_verified_usage` must
be explicitly set to `true` to authorize charges when a workload runs out of
GPU memory. The worker must confirm that the assigned workload stopped and
sign an attempt-bound memory failure report. The coordinator charges recorded
CPU time and covered estimated GPU-active time under the booked tariff, once
per attempt. Missing intervals, unconfirmed failures, and provider faults
remain unbilled. An uncharged attempt releases its hold.

The first memory retry waits for a different device with the same VRAM class.
If its start window expires, the task fails. A second memory retry requires
an approved device with more VRAM. List alternate immutable board tariffs in
`quote.gpu_overflow.retry_boards` at submission. The initial tariff also
applies to a compatible same-board retry. Each attempt must fit the remaining
job budget, and the task may start at most three times or fewer if configured.
Use task status, attempt traces, or usage details to see the cause, wait
deadline, meter coverage, and any settled charge.

Activity-based GPU price previews select `cpu+gpu-active-v2` and a reviewed board. The signed offer freezes two prices. Its compute component multiplies the reference FP32 weight by the unit price. Its memory component multiplies the nominal installed GiB by the VRAM unit price. Both components apply only to covered estimated active time. The quote rejects any combined GPU rate that differs from their sum. Missing telemetry remains unknown and unbilled. The CPU price is independent. GPU settlement is gated until device identity, isolation and attribution qualify.

## Verify CPU and GPU billing

From the server checkout, set `DATABASE_URL` to a disposable PostgreSQL
database. The tests create temporary schemas and synthetic accounts.

```sh
cargo test --locked -p compute-server --lib -- --ignored \
  cpu_floor_and_gpu_result_split_one_credit_per_array \
  concurrent_credit_claims_relocation_and_settlement \
  fractional_cpu_jobs_share_only_committed_earnings \
  unqualified_dispatch_profile_denies_work_but_preserves_quotes
```

Expect four passing tests. The array test uses synthetic receipts and real database transactions. The CPU checks cover holds, recovery, replay,
settlement and carry. The historical tariffs have no one-credit minimum. A test
with 5.5 CPU-seconds at 1 microcredit per CPU-second transfers 5 microcredits.
Under `cpu-v2`, the other 0.5 microcredit carries forward.

The GPU check enables contribution credits in the test coordinator and gives
the test wallet enough funds. With a 10-second timeout, two seconds of
metering tolerance and one CPU at 30 microcredits per second, the CPU ceiling
is 360 microcredits. These example rates use 2 microcredits per compute unit
and 2 per GiB per estimated active second.

| Board | GPU rate | GPU ceiling | Combined ceiling |
| --- | ---: | ---: | ---: |
| RTX 4070 Ti | 104 | 1,248 | 1,608 |
| RTX 5070 Ti | 120 | 1,440 | 1,800 |

All amounts are in microcredits. Both quotes fit the wallet. Submission must
return `dispatch_profile_unavailable` and create no job, hold or transfer.
This checks the billing gate without running GPU hardware. Owner GPU runs
have zero rates. An interval without telemetry has unknown activity.
