#!/bin/sh
# Run from the private demo directory with its consumer, peer and catalog.
set -eu
test "${COMPUTE_POOL_DISPOSABLE:-}" = yes
test "$#" -eq 2
umask 077
instance=${POOL_DEMO_INSTANCE:-compute-pool-p2p-demo}
compute-cli put --wav-pcm "$2" >media-input.json
python3 - "$1" "$2" <<'PY'
import json,sys
from pathlib import Path

example = json.loads(Path(sys.argv[1]).read_text())
input_sha = json.loads(Path('media-input.json').read_text())['sha256']
assert example['tasks'][0]['input_sha256'] == input_sha, 'Demo WAV does not match its pinned job input'
example['tasks'][0]['parameters']['compression'] = 9
Path('media-invalid.json').write_text(json.dumps(example))
wav = Path(sys.argv[2]).read_bytes()
Path('media-unsupported.wav').write_bytes(wav[:36] + b'JUNK' + wav[40:])
PY
if compute-cli put --wav-pcm media-unsupported.wav >media-unsupported.log 2>&1; then
    echo 'Media registration accepted a WAV without the required data chunk.' >&2
    exit 1
fi
grep -Fq 'single data chunk' media-unsupported.log
if compute-cli quote media-invalid.json >media-invalid.log 2>&1; then
    echo 'The quote accepted an out-of-range FLAC compression level.' >&2
    exit 1
fi
grep -Fq 'compression must be between 0 and 8' media-invalid.log
compute-cli quote "$1" >media-quote.json
compute-cli submit "$1" --request-id "$(cat /proc/sys/kernel/random/uuid)" >media-submission.json
job=$(python3 -c 'import json; print(json.load(open("media-submission.json"))["job"])')
for check in $(seq 1 70); do
    compute-cli status "$job" >media-status.json
    read -r attempt sha <<EOF
$(python3 -c 'import json; task=json.load(open("media-status.json"))["tasks"][0]; print(task.get("attempt") or "-", task.get("output_sha256") or "-")')
EOF
    [ "$sha" = - ] || break
    [ "$check" -lt 70 ] || { cat media-status.json >&2; exit 1; }
    sleep 1
done
compute-cli get "$sha" tone.flac --attempt "$attempt" >media-pickup.json
compute-cli status "$job" >media-accepted.json
compute-cli trace "$attempt" >media-trace.json
compute-cli verify-trace media-trace.json --server "/etc/$instance/dispatch.pub" \
    --publisher "/etc/$instance/publisher.pub" --supervisor supervisor.pub \
    --consumer "$POOL_PEER_DIR/peer.pub" >media-verification.json
python3 - <<'PY'
import json
from pathlib import Path

task = json.loads(Path('media-accepted.json').read_text())['tasks'][0]
proof = json.loads(Path('media-verification.json').read_text())
trace = json.loads(Path('media-trace.json').read_text())
assert task['state'] == 'accepted'
assert proof['supervisor_signed_execution'] and proof['consumer_signed_acceptance']
assert len(proof['confirmed_transfers_on_page']) >= 2
cpu_us = trace['summary']['cpu_usage_us']
assert cpu_us > 0
flac = Path('tone.flac').read_bytes()
assert flac.startswith(b'fLaC')
print(f'WAV_TO_FLAC_ACCEPTED bytes={len(flac)} cpu_usage_usec={cpu_us} invalid_profile=rejected')
PY
