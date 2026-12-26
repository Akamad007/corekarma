# Trace a coordinator request

Use these steps to connect a browser or agent error to a job, an execution
attempt and a peer transfer. Give support the approximate UTC time and the
affected IDs. Keep cookies, tokens, URLs, input data and complete browser
network exports private.

## Find the first event

1. Copy the response header `x-request-id`. Standard API errors also include
   that UUID as `request_id`. The coordinator assigns a fresh ID to every HTTP
   request, including retries. A caller-provided ID cannot set it. A connection
   rejected before HTTP processing has no request ID.
2. On the coordinator, search the most recent logs for that ID. If the request
   completed quickly and has no default-level event, search by job ID or
   attempt ID. For a native process, check its stderr destination. For the
   private EC2 service, check the journal or your configured log file.

   ```sh
   sudo journalctl -u corekarma@serve --since '15 minutes ago' -n 2000 --no-pager
   ```

   For the container kit, use the original Compose project and environment.

   ```sh
   docker compose --env-file /dev/null -f compose.container.yaml logs --since 15m --tail 2000 server
   ```

3. Follow the job across attempts by matching `job` and `task`. A retry gets
   a new `attempt` and fence. Use `transfer` to join a ticket to its receipts.
   Scheduled work runs independently of the HTTP request that created the
   schedule. Match `schedule` to `job.created`.
4. Use the administrator job investigation, transfer records and audit history
   for durable evidence. A missing log line cannot establish success, failure
   or settlement. After a lost submission response, recover using the original
   submission key. The HTTP request ID cannot recover or deduplicate a job.

## Read the events

| Event or field | What it establishes |
| --- | --- |
| `http.failed`, `http.slow` | A 5xx response, or another response that took at least one second to prepare. Time excludes downloading the response body. |
| `schedule.created`, `job.created` | The coordinator committed the new record. An idempotent replay does not create another record. |
| `schedule.skipped` | Fewer jobs were created than due instants examined. Check occurrence history for individual outcomes. |
| `attempt.leased` | Dispatch committed. The outcome distinguishes an initial assignment from a retry. |
| `attempt.started` | Launch authorization committed. The provider still needs to start the workload. |
| `job.cancel_requested` | The coordinator recorded cancellation. Wait for termination evidence before treating a running task as stopped. |
| `attempt.termination_confirmed`, `attempt.capacity_rejected` | The coordinator accepted provider evidence. A recovering attempt still needs fencing before reassignment. |
| `work.expired` | One expiry sweep changed work. Counts separate fenced attempts, expired pickup windows and queued deadlines. Check task history for individual decisions. |
| `attempt.gpu_memory_exhausted` | The outcome identifies the retry class or the reason retries stopped. This requires a qualified GPU path. |
| `attempt.finished`, `result.lost` | The server recorded an execution receipt or a change in result availability. Execution alone does not settle a job. |
| `peer.receipts_recorded` | Both peers supplied matching evidence. Check `timely` before relying on the transfer for authorization. |
| `result.received` | The first validated acceptance and its applicable settlement committed. Use the account statement for the actual charge. |

## Adjust verbosity

The coordinator writes timestamped text to stderr. It defaults to `info`.
Set `RUST_LOG=debug` or `RUST_LOG=compute_server=debug` in the **server
process** environment for a short investigation. Restart in a maintenance
window. Compose reads this setting when creating the container. Recreate
the service to change it. Restore `info` afterward.

Supported levels are `off`, `error`, `warn`, `info`, `debug` and `trace`.
A missing or unsupported directive falls back to coordinator-only `info`.
The binary excludes third-party tracing targets, including HTTP and SQL
drivers. Debug adds routine HTTP completions, rejection codes, lease renewals,
fenced results and receipt replays. There is no per-chunk or per-task log for
an idle poll at the default level.

The HTTP logger uses registered route templates and a fixed set of methods.
It omits raw paths, query strings, headers, bodies and driver messages.
Lifecycle events use identifiers and bounded outcomes. Treat identifiers as
sensitive operational metadata. Restrict log access and apply retention
limits to any external log sink. See the [EC2 guide](../deploy/aws/README.md)
for optional CloudWatch forwarding and file rotation.

## Diagnose EC2 startup

Set `"log_level": "debug"` in the [EC2 configuration](../deploy/aws/README.md#operate-and-recover)
for a planned restart. After the launcher validates the local installation,
it writes one `aws.staging` line to stderr per completed check. For example,
`aws.staging phase=database_login outcome=passed duration_ms=420` means that
the launcher accepted the secret in 420 ms. PostgreSQL authentication and
HTTPS readiness happen later.

| Phase | What to check if it fails |
| --- | --- |
| `cli` | AWS CLI v2 installation at `/usr/local/bin/aws` |
| `bucket` | Bucket location, endpoint policy and region |
| `database_ca` | Pinned S3 CA version, bytes, digest and permissions |
| `publisher` | Pinned workload review key on the serving host |
| `database_login` | Secrets Manager access, current version and RDS identity fields |
| `config_pin` | Private runtime directory on the serving host |

The launcher stops at the first failed check. Maintenance skips `publisher`
and `config_pin`. Timings include the local CLI process and validation.
Values from AWS responses, identifiers and command arguments stay out of
these events. Restore `info` after troubleshooting.

## Diagnose a database failure

1. Check the command's exit status. An inherited setting conflict names
   the variable to remove. The value stays private. In external mode,
   see [the connection guide](operations.md#external-postgresql).
2. Confirm the database hostname and CA, then run
   `compute-server migrate --check` with the intended login. For EC2,
   use the [operator command](../deploy/aws/README.md#migrate-start-and-sign-in).
3. For a write conflict, check the existing record before retrying.
   A command can fail after a server commit. Match the operation to
   its [administrative history](console.md#identify-a-server-cli-change).
4. If needed, have the database operator correlate the time and
   `application_name = 'compute-server'` on the database side. Keep
   database logs private. They can contain values that the CLI removes
   from its errors, including SQL constraint details and failed rows.
