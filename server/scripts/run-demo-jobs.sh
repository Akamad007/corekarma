#!/bin/sh
# Run from a private demo directory containing the staged job and participant IDs.
set -eu
test "${COMPUTE_POOL_DISPOSABLE:-}" = yes
umask 077
root=$(pwd -P)
scripts=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
instance=${POOL_DEMO_INSTANCE:-compute-pool-p2p-demo}
supervisor_pub=/var/lib/$instance/supervisor.pub
owner=$(cat owner)
payer=$(cat payer)
if [ "$payer" != "$owner" ]; then
    compute-server token --account "$owner" --scope consumer --out provider-statement.token
    compute-cli balances >consumer-before.json
    POOL_TOKEN_FILE="$root/provider-statement.token" compute-cli balances >provider-before.json
fi
compute-cli quote job.json > quote.json
run_job() {
    output=$1
    compute-cli submit job.json --request-id "$(cat /proc/sys/kernel/random/uuid)" > submission.json
    job=$(python3 -c 'import json;print(json.load(open("submission.json"))["job"])')
    for t in $(seq 1 70); do
        compute-cli status "$job" > status.json
        sha=$(python3 -c 'import json;print(json.load(open("status.json"))["tasks"][0]["output_sha256"] or "")')
        if [ -n "$sha" ]; then
            attempt=$(python3 -c 'import json;print(json.load(open("status.json"))["tasks"][0]["attempt"])')
            if [ "$output" = result.json ]; then
                # A completed peer transfer alone cannot authorize settlement.
                check_dir=$(mktemp -d "$root/download-check.XXXXXX")
                printf '%s\n' 'existing local output' >"$check_dir/result"
                if compute-cli get "$sha" "$check_dir/result" --attempt "$attempt" >"$check_dir/stdout" 2>"$check_dir/error"; then
                    echo 'Unexpected acceptance with a conflicting local result' >&2
                    return 1
                fi
                grep -Fq 'destination contains different content' "$check_dir/error"
                test "$(cat "$check_dir/result")" = 'existing local output'
                compute-cli status "$job" >"$check_dir/status.json"
                compute-cli trace "$attempt" >"$check_dir/trace.json"
                python3 - "$check_dir" <<'PYTHON'
import json, pathlib, sys
d = pathlib.Path(sys.argv[1])
assert json.loads((d / 'status.json').read_text())['tasks'][0]['state'] == 'awaiting_delivery'
trace = json.loads((d / 'trace.json').read_text())
assert any(t['kind'] == 'encrypted_result' and t['confirmation'] for t in trace['transfers'])
assert all(r['kind'] not in ('validation', 'cpu-settlement') for r in trace['evidence'])
PYTHON
                mv "$check_dir/result" "$check_dir/original"
                compute-cli get "$sha" "$check_dir/result" --attempt "$attempt"
                echo 'Verified conflicting output preserved, settlement deferred, retry accepted.'
            elif [ "$output" = second-result.json ]; then
                python3 "$scripts/check-dashboard-download.py" "$sha" "$attempt" "$job"
            fi
            compute-cli get "$sha" "$output" --attempt "$attempt"
            python3 -c 'import json,sys;v=json.load(open(sys.argv[1]));assert (v["lines"],v["words"],v["bytes"])==(2,3,17)' "$output"
            compute-cli status "$job" > accepted.json
            return 0
        fi
        sleep 2
    done
    cat status.json >&2
    return 1
}
run_job result.json
if [ "$payer" != "$owner" ]; then
    cp accepted.json first-accepted.json
    run_job second-result.json
    for label in first-accepted accepted; do
        attempt=$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1]))["tasks"][0]["attempt"])' "$label.json")
        # Both senders report asynchronously, including after a peer restart.
        for check in $(seq 1 25); do
            compute-cli trace "$attempt" >"$label-trace.json"
            if python3 -c 'import json,sys; rows=[r for r in json.load(open(sys.argv[1]))["transfers"] if r["confirmation"]]; sys.exit(0 if {r["kind"] for r in rows}=={"input","encrypted_result"} and all(r.get("source_admission") and r.get("source_report") for r in rows) else 1)' "$label-trace.json"; then
                break
            fi
            [ "$check" -lt 25 ] || { echo "Timed out waiting for peer evidence" >&2; exit 1; }
            sleep 2
        done
        compute-cli verify-trace "$label-trace.json" --server /etc/$instance/dispatch.pub --publisher /etc/$instance/publisher.pub --supervisor "$supervisor_pub" --consumer "$POOL_PEER_DIR/peer.pub" >"$label-verification.json"
    done
    compute-cli balances >balances.json
    POOL_TOKEN_FILE="$root/provider-statement.token" compute-cli balances >provider-balances.json
    python3 - <<'PYTHON'
import json
from pathlib import Path
def read(label):
    trace=json.loads(Path(label+'-trace.json').read_text())
    record=next(r for r in trace['evidence'] if r['kind']=='cpu-settlement')
    return json.loads(record['evidence']['payload'])
first,second=read('first-accepted'),read('accepted')
assert first['carry_out']==second['carry_in']
assert 1_000_000*(first['charge']+second['charge'])+second['carry_out']==first['carry_in']+30*(first['cpu_us']+second['cpu_us'])
def wallet(name):
    return next((w for w in json.loads(Path(name).read_text()) if w['asset']=='contribution'),{'balance':0,'reserved':0})
total=first['charge']+second['charge']
consumer,provider=wallet('balances.json'),wallet('provider-balances.json')
assert (consumer['balance'],provider['balance'])==(wallet('consumer-before.json')['balance']-total,wallet('provider-before.json')['balance']+total)
assert consumer['reserved']==0 and provider['reserved']==0
print(json.dumps({'consumer_balance':consumer['balance'],'provider_balance':provider['balance'],'cpu_us':[first['cpu_us'],second['cpu_us']],'charges':[first['charge'],second['charge']],'final_carry':second['carry_out']}))
PYTHON
fi
cat accepted.json
