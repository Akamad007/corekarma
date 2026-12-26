#!/bin/sh
# Verify the recurring path of the disposable peer demo and pause it after one run.
set -eu
instance=${POOL_DEMO_INSTANCE:-compute-pool-p2p-demo}
cd "/var/lib/$instance"
export POOL_URL="${POOL_URL:-https://localhost:${POOL_DEMO_PORT:-59443}}"
export POOL_CA=/etc/$instance/ca.pem POOL_TOKEN_FILE="$PWD/consumer.token" POOL_PEER_DIR="$PWD/consumer-peer"
export POOL_ALLOWED_PRIVATE_PEERS="${POOL_ALLOWED_PRIVATE_PEERS:-127.0.0.1}"
export POOL_PEER_BIND="${POOL_PEER_BIND:-127.0.0.1:0}"
printf '%s\n' '{"kind":"cron","expression":"* * * * *","timezone":"America/Vancouver"}' > timing-demo.json
compute-cli preview timing-demo.json > preview-demo.json
compute-cli schedule job.json timing-demo.json > schedule-demo.json
sid=$(python3 -c 'import json;print(json.load(open("schedule-demo.json"))["schedule"])')
for i in $(seq 1 80); do
 compute-cli history "$sid" > history-demo.json
 if python3 -c 'import json;exit(not any(o["status"]=="eligible" for o in json.load(open("history-demo.json"))))'; then
   compute-cli pause-schedule "$sid"
    occurrence=$(python3 -c 'import json; print(next(o["id"] for o in json.load(open("history-demo.json")) if o["status"]=="eligible"))')
    compute-cli schedule-occurrence "$sid" "$occurrence" > schedule-occurrence.json
    job=$(python3 -c 'import json; d=json.load(open("schedule-occurrence.json")); original=json.load(open("job.json")); assert all(d["snapshot"][k]==original[k] for k in ("tasks","template","template_version","pool")); print(d["job"])')
    compute-cli history "$sid" --after "$occurrence" > history-before-demo.json
    python3 -c 'import json; assert json.load(open("history-before-demo.json"))==[]'
    for poll in $(seq 1 70); do
      compute-cli status "$job" >schedule-status.json
      sha=$(python3 -c 'import json; print(json.load(open("schedule-status.json"))["tasks"][0]["output_sha256"] or "")')
      if [ -n "$sha" ]; then
        attempt=$(python3 -c 'import json; print(json.load(open("schedule-status.json"))["tasks"][0]["attempt"])')
        compute-cli get "$sha" schedule-result.json --attempt "$attempt"
        cmp result.json schedule-result.json
        compute-cli status "$job" >schedule-accepted.json
        python3 -c 'import json; assert json.load(open("schedule-accepted.json"))["tasks"][0]["state"]=="accepted"'
        cat history-demo.json
        exit 0
      fi
      sleep 2
    done
    exit 1
 fi
 sleep 1
done
compute-cli pause-schedule "$sid"
exit 1
