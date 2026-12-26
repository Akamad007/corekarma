# Submit and monitor jobs

## Check the CLI offline

Run these commands from the extracted directory. They validate the
included jobs and preview upcoming times without submitting work.

```sh
./bin/compute-cli --help
./bin/compute-cli export-results --help
./bin/compute-cli validate examples/cpu.json
./bin/compute-cli validate examples/cpu-credit.json
./bin/compute-cli validate examples/gpu-credit.json
./bin/compute-cli validate examples/media.json
./bin/compute-cli preview examples/vancouver.json
```

The [CPU example](examples/cpu.json) uses [sample text](examples/input.txt)
and your own provider in pool `demo` with a zero-price owner tariff.
The [CPU credit example](examples/cpu-credit.json) authorizes one credit
at 30 microcredits per aggregate CPU-second with a one-credit minimum.
The [GPU result example](examples/gpu-credit.json) splits a fixed credit
between [task one](examples/vector-0.json) and [task two](examples/vector-1.json).
Only verified and accepted tasks earn their share. The
[media example](examples/media.json) uses [PCM audio](examples/tone.wav).
Review the actual quote before submitting. GPU pricing can be
[calculated offline](GPU-PRICING.md). Use `./bin/compute-cli` for the
command in that guide. GPU activity billing is disabled.

## Connect on a private LAN

Ask the operator for the HTTPS address, CA certificate, verified provider
peer public key and a consumer token. A consumer-read token permits monitoring
only. Both token types expire after one hour. Store each token in a separate
regular file owned by your account with mode 0600, never a symlink.

Replace these example values and use the same settings in both terminals.
List only the private IPs approved for transfers. Keep each account's peer
directory separate. Restrict firewall access to your approved peer.

```sh
export POOL_URL=https://pool.home.arpa:9443
export POOL_CA="$HOME/.compute-pool/ca.pem"
export POOL_TOKEN_FILE="$HOME/.compute-pool/consumer.token"
export POOL_PEER_DIR="$HOME/.compute-pool/peer"
export POOL_NETWORK_SCOPE=private-lan
export POOL_PUBLIC_PEERS=deny
export POOL_ALLOWED_PRIVATE_PEERS=192.168.7.8,192.168.7.9
```

On first use initialize the peer and set its input recipients. Keep the
private keys for future collection. Run the last command on later starts.

```sh
./bin/compute-cli peer-init
./bin/compute-cli peer-trust "$HOME/.compute-pool/provider/peer.pub"
./bin/compute-cli desktop
```

Open the printed loopback address and enter the unlock code. Leave the
process running during file transfers. If the credential expires, obtain a
fresh token and restart with the same peer directory.

## Run the owner example

In a second terminal with the same environment, check the catalog, register
the file and quote the job.

```sh
./bin/compute-cli catalog
./bin/compute-cli put examples/input.txt
./bin/compute-cli quote examples/cpu.json
```

Confirm the file digest, template, pool, available provider and terms.
Submit once. If the response is lost, inspect `./bin/compute-cli jobs`
before trying again.

```sh
./bin/compute-cli submit examples/cpu.json
```

Use the returned job ID and the output ciphertext hash from status.
Collection verifies and writes the result, then can acknowledge delivery.
Use a private output directory and a new destination filename.

```sh
./bin/compute-cli status JOB_UUID
./bin/compute-cli get CIPHERTEXT_SHA256 "$HOME/.compute-pool/result.json"
./bin/compute-cli usage
```

## Save one job as a tar archive

To collect every task of one job, use a new private directory on a local
filesystem with hard links. Supply the job UUID and your own local archive
limit in MiB. All tasks must have results. Keep the original input files
and submitting peer state. The client still needs a valid consumer token.

```sh
job=JOB_UUID
mkdir -m 700 "$HOME/.compute-pool/export-$job"
./bin/compute-cli export-results "$job" "$HOME/.compute-pool/export-$job" --max-mib 2048
sha256sum "$HOME/.compute-pool/export-$job/results.tar"
```

The example allows a 2 GiB archive. Each encrypted result remains limited
to 8 MiB. Each verified task can settle separately before the archive is
complete. If interrupted, keep all files in that directory, including
hidden files, and rerun only the export command. The client verifies
the saved prefix before continuing. Compare the archive SHA-256 with the
command's final digest. Keep both partial and finished plaintext private.

For an accepted task the CLI can reuse a copy saved by the dashboard or
MCP on this peer, even after the pickup deadline. Keep the original peer
directory, inputs and keys. The CLI checks the coordinator's signed
dispatch and recomputes the output. If the last archive member has a signed
checkpoint with a transfer receipt, the CLI can retry confirmation with
the coordinator while that provider is offline. Other pending deliveries
still require their providers. Retry before the delivery deadline.

## Automate safely

Use `./bin/compute-cli mcp --read-only` with a monitoring credential
for local stdio automation. For new definitions see the
[job schema](examples/job.schema.json), [batch schema](examples/job-batch.schema.json)
and [batch example](examples/job-batch.json). Use fresh request IDs for
new work. Retain the original IDs when reconciling interrupted submissions.
The [schedule schema](examples/schedule.schema.json) includes the job
definition. The [Vancouver example](examples/vancouver.json) contains
only the timing object used by `preview`. Eligibility does not guarantee a
free machine at that time.
