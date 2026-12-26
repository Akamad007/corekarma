# How clients authenticate

**Use a private LAN and trusted machines.** Give people a customer account.
Give each application only the credential it needs. Never share an administrator
password with an agent, workload or MCP host.

## Choose a credential

| Connection | What proves access | Validity and scope |
| --- | --- | --- |
| Browser to coordinator | Password verified with Argon2id, eligible pool bearer, or exchanged identity token | PostgreSQL session for up to 15 minutes. An upstream token may expire sooner. Administrator access requires an administrator password session. |
| Installed desktop or CLI to coordinator | Random 256-bit bearer over HTTPS, validated against the stored digest, account and scope | New `consumer` and `consumer_read` tokens last up to one hour. Eight active tokens across both scopes and all issuers per account. |
| OIDC sign-in | Operator-mapped subject plus RS256 access JWT. Checks issuer, audience, time, key and `compute.consumer` scope | Exchange for an opaque consumer token expiring within one hour or at JWT expiry, whichever comes first. |
| Browser to local desktop | Random unlock code, then an HttpOnly SameSite=Strict cookie, expected host, origin and request header | Loopback HTTP. Setup and dashboard share one hour from launch. Pool authorization can end sooner. |
| Browser to local machine console | Separate unlock code and cookie, request origin checks, local operator socket | One-hour local control session. The supervisor checks Unix peer credentials. |
| MCP over stdio | Local host process access plus the configured tool permissions and account credential for remote requests | Docker monitoring expects `consumer_read`. Job mode expects `consumer`. Native MCP also filters tools by its command flags. Provider controls use a separate local interface. |
| Initial machine enrollment | Owner-scoped bearer and a locally generated certificate signing request | Ten minutes, five outstanding codes per account. Retrying the identical request can recover the same identity within the window. |
| Enrolled provider | Mutual TLS, certificate fingerprint, node state and owner status | Seven-day certificate. Updated continuous pollers renew with 48 hours remaining. Previous certificate accepted for up to 15 minutes within its validity. Shutdown reporting has a restricted path for suspended owners. |
| Peer file transfer | Authenticated QUIC peer identity plus a coordinator-signed transfer permit | Up to 60 seconds, also bounded by the relevant work or pickup authorization. Peers verify endpoint identities, artifact, size and deadline. No customer bearer is handed to another peer. |

The coordinator also issues separate catalog and audit credentials for 30
minutes and metrics credentials for 24 hours. Metrics access is read-only.
A customer token cannot read operator metrics. The read-only customer
credential cannot start a browser session, collect results or change jobs.

### Use the least privilege that works

1. Confirm the HTTPS address and CA through the pool operator. Pin the
   provider key before allowing that peer to receive inputs. Docker setup
   binds the volume to the coordinator, CA, account and dispatch key.
2. Under **Settings**, choose **Monitor jobs and usage** for an assistant that
   inspects progress. For an assistant authorized to submit or collect, use
   **Submit and manage jobs** in a separate process. Grant payment tools
   separately only when explicitly needed.
3. For native CLI automation, create token files privately on the operator
   host. Run the following with the coordinator database environment loaded
   and a real customer account UUID. Transfer each file only to its intended
   user over a protected channel.

```sh
umask 077
compute-server token --account "$ACCOUNT" --scope consumer-read --out monitor.token
compute-server token --account "$ACCOUNT" --scope consumer --out jobs.token
```

On the client, set `POOL_URL` and `POOL_CA` to the approved endpoint and CA.
Use an owner-only regular file. Point the process at the path, never the
value. For example, launch a read-only native MCP process with

```sh
POOL_TOKEN_FILE="$PWD/monitor.token" compute-cli mcp --read-only
```

A token is a bearer secret. Keep credentials and private keys out of shared
folders, URLs, logs and job inputs. The desktop cannot renew a token silently.
After expiry, start a fresh session with the original protected volume. Use
the stored request ID to check an interrupted submission before retrying it.

## Administrator database access

Only an enabled password administrator can sign in through `/admin`.
`POST /console/admin/password-session` shares the password verifier, attempt
limits and 15-minute browser session lifetime. It grants database access to
that session only. Pre-upgrade sessions and regular sign-ins lack that flag.
An admin role, a current session view and a live password session are required
on every database request. Writes also require the matching HTTPS origin.

| Request | Purpose |
|---|---|
| `GET /console/admin/database` | Return the reviewed table and column inventory with redaction and allowed operations. |
| `GET /console/admin/database/{table}?page=1` | Read the first 25 projected rows with version identifiers. |
| `POST /console/admin/database/{table}` | Add or delete a configuration row, or revoke a customer token or session. Include a reason and the original row version for deletion or revocation. |
| `GET /console/admin?kind=audit&database_table=pool_members` | Filter the existing administrator audit view to one table's database events. |

For a [single revocation](console.md#revoke-one-credential), require the
`revoke` table action and `revocable: true` on the row. Send `action` set
to `revoke`, `version`, a one-line `reason` and `values` with just the
`account`, `management_id` and `scope` strings. These UUIDs identify records
and cannot authenticate a request. Migration 74 shares eligibility checks
between the table query and the write. A successful change produces a
`console.database_row_revoked` event. Password, audit and enrollment secrets
remain hidden. Use the dedicated enrollment workflow for enrollment codes.

See [table operations and emergency recovery](console.md#database-administration).
Upgrade all coordinators and operator CLIs together. Migration 71 disables
the system credit issuer if previously enabled and prevents reactivation.
Migration 72 scopes the new database session. Migration 73 indexes table
history. Schedule a maintenance window for large account or outbox tables.

Migration 75 includes new [server CLI events](console.md#identify-a-server-cli-change)
in the table history index. PostgreSQL supplies `session_user` for the database
login. In the standard Compose installation this identifies the shared pool
service. Use individually authenticated host access and retain protected logs
for personal attribution. CLI account creation honors active invitations.

## Close another browser session

Sign in with your **password** and open **Browser sessions** in the header.
The first row is your current sign-in. For another sign-in, match the method,
issue time, expiry and public ID. Choose **Revoke** and verify that the row
disappears. Choose **Sign out** to end your current session instead.

- Customers and administrators see only sessions for their own account and
  current role. An administrator managing another customer uses **Customers**.
  Sign-ins through a client token or OIDC exchange cannot manage sessions.
- All tabs and copied cookies sharing a session lose access on their next
  authorized request. Closing a session cannot erase already displayed data,
  cancel a job or revoke a client token. Revoke a lost token separately.
- If the network fails, choose **Refresh sessions** before trying again.
  Sign-ins predating migration 70 have an unknown issue time. The service
  does not infer a device, location or owner from a browser fingerprint.

The password session and its matching tab header are required for
`GET /console/browser-sessions` and
`POST /console/browser-sessions/{id}/revoke`. The write also requires
the console origin. The UUID identifies a session and cannot authenticate
a request. A successful deletion and its `console.browser_session_revoked`
audit event commit together. Repeated or foreign IDs have no effect.
The current ID returns HTTP 422.

## Revoke one client token

1. Sign in to the server with your **customer password**. Open **Settings → Active client tokens** and choose **Refresh tokens**.
2. Match the public ID to the one displayed at issuance. Check the permission, source and expiry. Save each client’s ID with its device name when setting it up. Two clients using copies of one secret share one ID.
3. Select **Revoke** on the matching row and confirm. A successful refresh shows the remaining tokens and available slots. If the response is interrupted, refresh again before generating a replacement.

Revocation denies subsequent requests and closes browser sessions opened with that token. The password session and other credentials stay active. Work already authorized can continue. Cancel jobs and pause schedules separately. A lost provider certificate requires **Fleet** revocation.

The list includes active customer tokens from password sessions, operator issuance and OIDC exchange. Revoking an exchange token leaves the upstream identity intact. A user signed in through a token or OIDC cannot manage credentials. Ask the pool operator to revoke all customer tokens if you cannot sign in with a password or cannot identify the compromised credential.

## Suspected credential loss

Use **Suspend** for a temporary pause. It closes browser sessions and blocks
new work, but restoring access can make an unexpired credential usable again.
For suspected theft, use the following procedure.

1. Select the customer in **Administration → Customers**. Open **Access,
   sessions and spending limits** and choose **Suspend and revoke access**.
   Verify the account ID and the impact. This also works on a suspended customer.
2. Check **Audit log** for `console.account_contained` and refresh the customer
   detail. The same transaction suspends the customer, closes browser sessions,
   removes job and monitoring tokens from every issuer, and revokes unused,
   unexpired enrollment codes. Issuance and suspension lock the same account.
   If the response is lost, reconcile the account and event before retrying.
3. Review attempts until the provider confirms termination or the lease expires.
   Check outstanding reservations, accepted outputs and peer receipts. Already
   issued transfer permits can still run to their signed deadlines.
4. Revoke compromised machines in **Fleet**. Replace compromised passwords,
   remove affected OIDC mappings and review operator credentials for audit,
   catalog and metrics. Those credentials and enrolled machine identities
   remain separate. Review future jobs and schedules before restoring access.
5. Restore access and issue fresh credentials. Confirm the account and machine
   identities. A revoked customer token cannot return with account restoration.
   Keep the original peer volume for output recovery.

## Provider renewal

A continuously running, updated provider checks its certificate every minute.
It durably saves a new key and certificate signing request before calling
`POST /v1/node/rotate` over mutual TLS. The client verifies the returned
certificate against its pool CA, machine ID and private key. It also checks the
dispatch key pin. Each new request then uses the replacement identity.

The server locks the node, checks account and revocation state, records the
rotation and retains a receipt for the latest request. If a response was lost,
the same CSR can recover the same certificate while the presenting certificate
is still valid, including after the normal 15-minute overlap ends. Only the
current key may start a different rotation. Never delete the private pending
file during retry. Renewing a machine has no effect on the account wallet.

Inspect `node.rotated` events and agent logs when contact lapses. Expired or
revoked certificates cannot renew. Revoke any lost identity before approving
a replacement. Preserve the peer directory for outstanding transfers. Token
revocation under **Client access** is separate from machine revocation in **Fleet**.

[Linux renewal checks](verification.md#provider-certificate-renewal) cover
a short-lived certificate, a lost response and a manual key change.

## Review findings and limits

| Finding | Status and action |
| --- | --- |
| CLI credential lifetime and quotas differed from the web app | New CLI consumer tokens share the hourly limit and eight-token quota. CLI enrollment obeys the same five-code cap. New tokens require an active account. Existing CLI consumer credentials retain their old expiry of up to 24 hours. Revoke to cut off access immediately. |
| Pairing could remain available indefinitely before the first job session | The setup and workspace now share an absolute deadline. An expired unlock code or cookie cannot reopen the workspace. |
| Native token file handling differed from the desktop MCP bridge | Native pool and OIDC credentials now require owner-only, bounded regular files. The last path component cannot be a symlink. Use a trusted parent directory. |
| Ordinary suspension leaves customer tokens in place | Use **Suspend and revoke access** to revoke customer credentials in the same transaction. Customers can revoke one API token independently. Use **Browser sessions** to close another sign-in. |
| A local unlock cookie is scoped to a host and path | Ports do not isolate cookies. Use a trusted workstation and browser profile. Other local services and people with Docker or host administrative access are in the trust boundary. |
| External identity and machine lifecycle | Interactive OIDC redirects, built-in MFA and passkey management are absent. Monitor provider renewal failures. Older agents and one-shot runs require manual rotation. |
| Host honesty | Signed reports identify a key holder. They cannot prove unique physical hardware or prevent a host administrator inspecting plaintext. Restrict providers, review capacity and validate supported outputs. |
| Release constraints | NVIDIA execution and real cash dispatch remain disabled. Test signing and Linux ARM64 checks do not qualify every deployment target. See the [release checklist](release-readiness.md) and [dependency audit](../evidence/dependency-audit.md). |

[Verification scope](../evidence/README.md) covers
credential isolation, upgrade, restore and the two-job CPU regression.
The [Settings screenshots](verification.md#selective-token-revocation-and-migration-69)
use synthetic data.

## Where to verify

- Coordinator entry points include `api.rs`, `console.rs`, `console_password.rs`,
  `consumer_tokens.rs`, `control.rs`, `oidc.rs`, `peers.rs` and `pki.rs` in
  `crates/compute-server/src`. See [console setup](console.md) and
  [suspension behavior](operations.md#suspend-an-account).
- Client entry points include `net.rs`, `net/rotation.rs`, `container_ui.rs`, `ui.rs`,
  `machine.rs`, `mcp.rs`, `peer.rs` and `supervisor.rs` in the client
  repository under `crates/compute-client/src`.
- Run the [source and database tests](../AGENTS.md). The Docker installation
  script calls `scripts/check-container-console.py` with synthetic accounts
  to check HTTPS login, cookie flags, role separation, token restrictions,
  suspension and revocation before and after restore.
- [Verification scope](../evidence/README.md) distinguish
  isolated live execution, fixtures and unverified external dependencies.

The review used [OWASP session expiry guidance](https://cheatsheetseries.owasp.org/cheatsheets/Session_Management_Cheat_Sheet.html#absolute-timeout),
[RFC 6750 bearer token guidance](https://www.rfc-editor.org/rfc/rfc6750#section-5.3)
and the [MCP stdio authorization guidance](https://modelcontextprotocol.io/specification/2025-06-18/basic/authorization).
