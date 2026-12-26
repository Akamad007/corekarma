# Private EC2 server with Amazon RDS

Run the native Linux coordinator on one private EC2 instance. Use a separate,
temporary maintenance instance for schema changes. This recipe targets
Amazon Linux 2023 or Ubuntu 24.04, one commercial AWS account and Region,
a standard RDS PostgreSQL writer and an encrypted, persistent EBS volume.
It does not provision AWS resources. PostgreSQL holds bounded job inputs.
Peers transfer encrypted results directly.
S3 holds exactly two **public trust files** in a private bucket.

## Prepare the network and access

1. Use private subnets without public IPs, internet or NAT egress. Allow
   TCP 9443 to the server only from approved LAN or VPN peers. Register
   a private DNS name for its private IPv4 address. Allow TCP 5432 to
   the RDS security group only from the two host security groups. Require
   IMDSv2 with hop limit one. Use dedicated hosts with trusted operators.
2. Enable VPC DNS, a regional S3 gateway endpoint and a Secrets Manager
   interface endpoint with private DNS. Limit HTTPS egress to the regional
   S3 prefix list and interface endpoint security group. Restrict endpoint
   policies to the named roles and resources. Keep these boundaries in
   place even with explicit endpoint URLs. The CLI can retry redirected S3
   requests. The IAM region and endpoint conditions and private routes
   must block off-region access. Use separate private endpoints for any
   management or monitoring agents.
3. Provision a dedicated PostgreSQL database, a non-superuser schema
   owner and a separate `pool_runtime` login. Both need `CONNECT`.
   The owner creates schema objects in `public`. Give `pool_runtime`
   schema `USAGE` and normal function execution rights. Remove schema
   `CREATE` and database `CREATE` and `TEMPORARY` privileges, including
   default grants from `PUBLIC`. Keep the runtime login out of other roles.
   Follow the [database permission steps](../../docs/operations.md#separate-runtime-login)
   before running migrations or upgrading an existing server. Use a separate
   Secrets Manager secret per login. Each current `SecretString` must be
   a JSON object with a single-line `password` string (1 to 1,024 UTF-8
   bytes). When present, the [RDS secret fields](https://docs.aws.amazon.com/secretsmanager/latest/userguide/reference_secret_json_structure.html)
   `username`, `host` and `dbname` must match the configured login, writer and
   database. Use `postgres` for `engine` and `5432` for `port`. The launcher
   checks these fields before writing a password file. Recheck them when
   rotating credentials or restoring a snapshot to a new writer.
4. Enable S3 versioning, encryption and Block Public Access. An independent
   operator stages `rds-ca.pem` from the
   [official RDS trust store](https://docs.aws.amazon.com/AmazonRDS/latest/UserGuide/UsingWithRDS.SSL.html)
   and `publisher.pub` from the trusted workload reviewer (64 lowercase
   Ed25519 hex digits, optional final LF). Record each exact version ID and
   SHA-256 computed from the **approved source bytes**. No private keys,
   workloads or outputs belong in this bucket.
5. Create separate EC2 roles for serving and maintenance. Start without
   access to either secret. Prepare the permissions after you know the
   pool CA fingerprint. Keep the maintenance role off the server.

## Install verified files on both machines

Verify the **native Linux server archive** against its signed manifest.
Obtain the release public key and `scripts/release-manifest.py` separately
from trusted sources. No source checkout is needed on either instance.
Use Python 3.11+ and OpenSSL 3 on the verification host. Set the paths
below, with `MEDIA` containing `SHA256SUMS`, `SHA256SUMS.sig` and the
expected archive for the instance architecture. Work in a private directory.

```bash
set -euo pipefail
umask 077
: "${VERIFIER:?Set the trusted release-manifest.py path}"
: "${RELEASE_KEY:?Set the trusted public PEM path}"
: "${MEDIA:?Set the directory containing the release and manifest}"
: "${ARCHIVE:?Set the exact native server archive filename}"
STAGE=$(mktemp -d "$PWD/corekarma.XXXXXXXX")
python3 -I -B "$VERIFIER" verify "$RELEASE_KEY" "$MEDIA" "$ARCHIVE" --stage "$STAGE"
mkdir "$STAGE/package"
tar --no-same-owner -xzf "$STAGE/$ARCHIVE" -C "$STAGE/package"
cd "$STAGE/package"
test -x bin/compute-server
test -f deploy/aws/launch.py
```

Keep the verified package intact during transfer to each host. Use a
trusted channel and verify the digest again if the archive changes hands.
The package pairs `deploy/aws` with its matching `bin/compute-server`.

Use systemd, Bash, GNU coreutils, OpenSSL, curl, Python 3.9+ and a verified
[current AWS CLI v2](https://docs.aws.amazon.com/cli/latest/userguide/getting-started-install.html)
at `/usr/local/bin/aws`. Use a root-controlled installation, tmpfs at
`/run` and disabled or encrypted swap. In Bash, start in the extracted directory
containing `bin/compute-server`. Keep local configuration outside it.
The offline tests use synthetic responses and require no credentials.

```bash
set -euo pipefail
RELEASE=$(pwd -P)
test -x "$RELEASE/bin/compute-server"
cd "$RELEASE/deploy/aws"
python3 -B -m unittest -v test_launch test_plan
python3 -B check_cli.py
getent passwd corekarma >/dev/null || sudo useradd --system --user-group \
  --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin corekarma
sudo install -d -m 0755 /opt/corekarma/{bin,aws}
sudo install -d -o root -g corekarma -m 0750 /etc/corekarma
sudo install -m 0755 "$RELEASE/bin/compute-server" /opt/corekarma/bin/compute-server
sudo install -m 0644 launch.py /opt/corekarma/aws/
sudo install -m 0644 corekarma@.service /etc/systemd/system/
```

**Serving instance only.** Attach the encrypted EBS volume and mount by
UUID at `/var/lib/corekarma` with a persistent mount entry. Preserve it
across instance replacement. Set `POOL_HOST` to the private DNS name.
For an existing pool restore its matching PKI and independent fingerprint
instead of running `init-pki`.

```bash
mountpoint -q /var/lib/corekarma
sudo chown corekarma:corekarma /var/lib/corekarma
sudo chmod 0700 /var/lib/corekarma
sudo install -D -m 0644 serve.conf /etc/systemd/system/corekarma@serve.service.d/serve.conf
# Fresh installation only
sudo -u corekarma /opt/corekarma/bin/compute-server init-pki \
  --dir /var/lib/corekarma/pki --host "$POOL_HOST"
sudo openssl x509 -in /var/lib/corekarma/pki/ca.pem -outform DER | sha256sum
```

Keep the printed pool CA fingerprint in an independent deployment record.
## Prepare both roles offline

On a trusted preparation machine, enter the verified archive's `deploy/aws`
directory. Create a private workspace outside the archive. Use the same Bash
session for the next two commands.

```bash
set -euo pipefail
umask 077
WORK=$(mktemp -d "$HOME/corekarma-aws.XXXXXXXX")
cp ec2.example.json "$WORK/ec2.json"
cp access.example.json "$WORK/access.json"
printf 'Edit the two JSON files in %s\n' "$WORK"
```

1. Edit [ec2.json](ec2.example.json) for the **serving** host. Set the
   region, account, bucket, private RDS writer URL, full runtime secret
   ARN, private bind address and pool CA fingerprint. Keep `pool_runtime`.
   For both trust files replace the exact version and SHA-256. Use a
   private address on port 9443. Keep all passwords in Secrets Manager.
2. In [access.json](access.example.json), set the two distinct VPC endpoint
   IDs, owner login and full owner secret ARN. Include each generated ARN
   suffix. The maintenance configuration inherits the database, region,
   trust pins and server address. Migration commands open no listener.
3. Enable [contribution-credit jobs](../../docs/billing.md#enable-contribution-credits)
   by adding `"contribution_credits": true` to the serving input after reviewing
   eligibility, tariffs, and limits. Use a JSON boolean. The planner omits
   the setting from the maintenance file.


Run both commands after editing the inputs. They need Python 3.9+ and
make no network calls. Choose a fresh output path on every revision.

```bash
python3 -I -B plan.py build "$WORK/ec2.json" "$WORK/access.json" "$WORK/plan"
python3 -I -B plan.py check "$WORK/ec2.json" "$WORK/access.json" "$WORK/plan"
```

Review all four generated files. `check` recomputes the expected documents,
checks private permissions and rejects changes, including extra grants.
It does not inspect deployed AWS permissions, endpoint ownership, routability
or the contents of the secrets. Validate those separately before startup.

| Target | Base IAM policy for the instance role | Copy to that host as `$HOME/ec2.json` |
|---|---|---|
| Serving host | `serve-policy.json` | `serve.json` |
| Maintenance host | `maintenance-policy.json` | `maintenance.json` |

Attach the matching policy from `$WORK/plan` to each dedicated role.
Compare the [runtime example](instance-policy.example.json). Each role
can request its own current secret, the bucket location and the pinned CA
version. Only the serving policy includes the publisher key version.
Use SSE-S3 and the default Secrets Manager key. For customer-managed
keys review separate grants for `kms:Decrypt` scoped to the required keys
and services. Keep any additional grants separate from the base policies.

Use your private deployment channel to copy only the matching configuration
to each instance. On **each host**, install it as follows.

```bash
sudo install -o root -g corekarma -m 0640 "$HOME/ec2.json" /etc/corekarma/ec2.json
sudo systemctl daemon-reload
```

## Migrate, start and sign in

On the **maintenance host**, inspect the read-only migration check.
It returns a failure on a new database with every migration pending.

```bash
if ! sudo systemctl start corekarma@check; then
  echo 'Review pending migrations or errors before applying changes.'
fi
sudo journalctl -u corekarma@check -n 30 --no-pager
```

Stop on connection errors, history mismatches or an unexpected database.
After reviewing pending versions, apply the schema and runtime grants.
The apply step also works on a current schema needing grants.

```bash
sudo systemctl start corekarma@apply
sudo systemctl start corekarma@check
```

Confirm both succeeded. Retire the maintenance instance and its profile
access after verification. Never enable the migration units at boot.

On the **server**, enable only the serving instance. Wait for pinned HTTPS
readiness. If startup reports `PostgreSQL is read-only`, verify the RDS
writer endpoint and database role defaults. During failover, keep traffic
off instances returning HTTP 503 until the writer and scheduler recover.
The migration check can pass on a read replica.

```bash
sudo systemctl enable --now corekarma@serve
sudo curl --noproxy '*' --connect-timeout 3 --max-time 8 --retry 60 --retry-max-time 180 --retry-connrefused --retry-delay 3 \
  -fsS --cacert /var/lib/corekarma/pki/ca.pem "https://$POOL_HOST:9443/ready"
operator() {
  sudo -u corekarma /usr/bin/python3 -I -B /opt/corekarma/aws/launch.py operator "$@"
}
operator migrate --check
operator reconcile-credits
```

For a **new pool only**, create the first administrator in the same Bash
session. Save the account ID. Use a unique password of at least 15 characters.

```bash
set +x
admin=$(operator account --name pool-admin)
printf 'Administrator ID %s\n' "$admin"
(
  set +a
  unset password
  IFS= read -r -s -p 'New administrator password: ' password
  printf '\n'
  printf '%s\n' "$password" | operator console-password --account "$admin" --password-stdin --admin
)
```

Give authorized peers only the verified public `pki/ca.pem` and private
HTTPS URL. Sign in as `pool-admin`. The operator helper reuses the live
service files. It checks the staged configuration digest before using the
database login. After editing a setting, restart the service and verify
readiness before running operator commands. It requires service-account access and grants no separate
customer access.

## Connect the first provider

1. In **Customers**, select the provider's account and issue a single-use
   enrollment token. The provider has ten minutes to enroll. Obtain the
   enrolled machine UUID and its supervisor's `supervisor.pub`. Confirm both
   over an independent trusted channel. Keep private keys on the provider.
2. In the serving host shell with the `operator` function above, set
   `NODE_ID` to the enrolled UUID and `SUPERVISOR_PUBLIC` to the verified
   public key file path. Pin the key that verifies execution records.

   ```bash
   operator trust-supervisor "${NODE_ID:?Set the machine UUID}" --public-key-stdin < "${SUPERVISOR_PUBLIC:?Set the verified public key path}"
   ```

   Repeating this with the same key is safe. A different key or revoked
   node is rejected. Stop and verify the source if the key changed.
3. Review the signed report in **Administration → Fleet**. Publish the
   reviewed workload and have the provider allow its image and pool locally.
   The desktop needs the separate peer key and private transfer addresses
   to exchange files. Test a bounded job with a funded customer and a separate eligible provider.
   Collect its encrypted result through the desktop client.
4. For a compromised machine, confirm its UUID and run
   `operator revoke-node "$NODE_ID"`. This blocks future claims. Re-enroll
   before using the machine again. Inspect
   [operator history](../../docs/console.md#identify-a-server-cli-change)
   to confirm the change.

## Suspend and recover an account

On the serving host, use the [operator function](#migrate-start-and-sign-in)
with the running service. Verify the account UUID independently. Keep a
second tested administrator and individual host logins for recovery.

```bash
operator account-access "${ACCOUNT_ID:?Set the verified account UUID}" disabled
```

Suspension closes browser sessions, blocks new work and requests termination
of active attempts. Check termination receipts or lease expiry. Existing
client tokens, enrollment codes and machine identities can remain valid.
For a compromised customer, open **Customers → Access, sessions and spending
limits**, choose **Suspend and revoke access** and review affected machines
separately.

**Emergency only.** If the last administrator is compromised and you must
lock out every administrator, keep host access open and run
`operator account-access "$ACCOUNT_ID" disabled --allow-adminless`.
Create and test a replacement administrator using a fresh name and the
[password prompt above](#migrate-start-and-sign-in). To reset the suspended
administrator instead, set `admin="$ACCOUNT_ID"` and run only the password
prompt block. This grants administrator access. Never use it for a customer.

Review remaining credentials, machines and schedules before restoring access.

```bash
operator account-access "${ACCOUNT_ID:?Recheck the account UUID}" enabled
```

Verify sign-in. In **Database → accounts → Table history**, check
`console.account_access_changed` and, for a last-administrator lockout,
`console.last_admin_suspended`. Correlate the database login and timestamp
with host access logs to identify the operator.

## Operate and recover

- **Startup.** The launcher checks config ownership, private directory
  modes and the bucket region. It checks each bounded download against
  the account, version, full length and digest before reading the secret.
  The Rust process gets `POOL_EXTERNAL_POSTGRES=true`, `DATABASE_URL`,
  `POOL_DATABASE_USER`, `POOL_DATABASE_CA_FILE`, `POOL_DATABASE_PASSWORD_FILE`
  and `RUST_LOG=compute_server=info`. PostgreSQL uses `verify-full`.
  Password files live under private `/run/corekarma-*` directories that
  systemd removes on stop. No automatic credential refresh occurs.
- **Request diagnostics.** Use the [request tracing guide](../../docs/logging.md). Match the response's `x-request-id` to
  coordinator events. Follow the job, task, attempt and transfer IDs
  across retries and peer delivery. For routine HTTP timings, add
  `"log_level": "debug"` to the root-controlled service configuration and
  restart during maintenance. Restore `info` afterward. Other allowed
  levels are `warn` and `error`. Debug records elapsed milliseconds and outcome
  for each startup check on stderr. See [startup timings](../../docs/logging.md#diagnose-ec2-startup).
  AWS CLI debug stays off.
- **Failures.** Inspect `sudo journalctl -u corekarma@serve -n 50`. With
  the CloudWatch drop-in, read stderr in `/var/log/corekarma/server.log`. For
  staging failures check root-owned config, IAM denials in CloudTrail,
  IMDSv2, region, object pins and secret stage. AWS stderr is suppressed.
  Never print secrets or use CLI debug output.
- **Restart behavior.** An unexpected process failure triggers a restart
  after 15 seconds. The unit allows three starts per five minutes. Check
  `sudo systemctl show corekarma@serve -p SubState -p Result -p NRestarts`.
  Each restart fetches fresh inputs. If the start limit is reached, correct
  the cause, run `sudo systemctl reset-failed corekarma@serve`, then
  `sudo systemctl start corekarma@serve`. Repeat the pinned HTTPS readiness
  check before admitting work. An intentional `systemctl stop` leaves the
  service offline. Check that `/run/corekarma-serve` disappears after stop.
  Never copy its contents to another process or host.
- **Rotation.** Drain work, stop the service, coordinate database password
  changes with `AWSCURRENT`, restart and repeat readiness and reconciliation.
  For a changed public file update both IAM version conditions and
  independently verified config pins. For the 90-day HTTPS leaf, stop the
  service and run `sudo -u corekarma /opt/corekarma/bin/compute-server renew-server-cert --dir /var/lib/corekarma/pki --host "$POOL_HOST"`.
  Keep the original CA fingerprint.
- **Upgrade.** Drain and stop all writers. Back up RDS, encrypted EBS,
  configuration and the previous verified release together. Rehearse on
  an isolated restore. Install the new release on both hosts, keep PKI,
  repeat migration and service checks. On rollback restore the matched
  backups in isolation and reconcile newer receipts, holds and revocations
  before admitting work.
- **Optional CloudWatch.** By default stderr goes to journald. To forward
  service stderr, create root-owned `/var/log/corekarma` mode 0700,
  install [cloudwatch.conf](cloudwatch.conf) beside `serve.conf` and
  [cloudwatch.logrotate](cloudwatch.logrotate) as `/etc/logrotate.d/corekarma`.
  Use the [agent example](cloudwatch.example.json) with a private regional
  Logs endpoint, pre-created restricted log group and stream, retention
  and `logs:PutLogEvents` on that stream. Configure the agent separately
  with read access. Run `sudo systemctl daemon-reload`, then restart the
  serving unit during maintenance. Check that
  `sudo stat -c '%u:%a' /var/log/corekarma/server.log` prints `0:600`.
  Preserve those permissions when forwarding logs. Check delivery and
  rotation. File copy/truncation can lose lines. Use the PostgreSQL audit
  records for authoritative state.

## Verify before deployment

Run `python3 -B -m unittest -v test_launch test_plan` for local synthetic tests.
With AWS CLI v2 installed, `python3 -B check_cli.py` also checks the real
CLI against synthetic S3 and Secrets Manager services on loopback HTTPS.
The test disables metadata lookup and request signing. Rehearse IAM,
private routes, RDS TLS, recovery and CloudWatch delivery in a separate
AWS test environment before deployment.
