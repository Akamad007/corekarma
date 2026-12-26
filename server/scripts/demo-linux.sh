#!/bin/sh
# Reproducible private CPU demonstration. This configures Docker inside a fresh,
# disposable systemd Linux VM with a cgroupfs v2 Docker daemon.
set -eu
test "$(id -u)" = 0
test "${COMPUTE_POOL_DISPOSABLE:-}" = yes
if [ "${POOL_DEMO_TARIFF:-owner}" != owner ]; then
    echo 'The current demo admits owner-funded CPU jobs only.' >&2
    exit 2
fi
server=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
client=$(realpath "${POOL_CLIENT_CHECKOUT:-$server/../client}")
. "$client/docker-local.sh"
require_provider_engine
test -f "$client/Cargo.toml"
root=/var/lib/compute-pool-p2p-demo
test ! -e "$root" || { echo "Use a fresh disposable VM for this demonstration." >&2; exit 1; }
export COMPUTE_POOL_DISPOSABLE=yes
sh "$client/scripts/qualify-vm-setup.sh"
compiler='rust@sha256:6258907abe69656e41cd992e0b705cdcfabcbbe3db374f92ed2d47121282d4a1'
pg='postgres@sha256:f2f98726820d0342055351c6e9d36e705f5bfffb3dd53ff556325114b08afb6d'
init=$(mktemp -d)
bin=/usr/local/lib/compute-pool-test
install -d -m0755 "$bin"
umask 077
python3 - "$init" <<'PY'
import pathlib,secrets,sys
p=pathlib.Path(sys.argv[1]);password=secrets.token_hex(32)
(p/'db.env').write_text('POSTGRES_USER=pool\nPOSTGRES_DB=pool\nPOSTGRES_PASSWORD='+password+'\n')
(p/'db.url').write_text('postgresql://pool:'+password+'@127.0.0.1:55438/pool')
PY
local_docker run -d --name pool-demo-db --env-file "$init/db.env" -p 127.0.0.1:55438:5432 "$pg" >/dev/null
local_docker run -d --name pool-demo-registry -p 127.0.0.1:5000:5000 registry@sha256:a3d8aaa63ed8681a604f1dea0aa03f100d5895b6a58ace528858a7b332415373 >/dev/null
sh "$server/scripts/build-demo-tools.sh"
sh "$client/scripts/test-image.sh" "$bin/line-stats" > "$init/cpu-image.log"
sh "$client/scripts/test-image.sh" "$bin/wav-flac" > "$init/media-image.log"
install -m0600 "$client/examples/media.json" "$client/examples/tone.wav" "$init"
probe=$(sh "$client/scripts/test-image.sh" "$bin/cpu-profile-probe")
sh "$client/scripts/qualify-cpu.sh" "$probe"
if [ "${POOL_DEMO_CPU_MCP:-no}" = yes ]; then
    meter_probe=$(sh "$client/scripts/test-image.sh" "$bin/cpu-meter-probe")
    python3 "$client/scripts/check-meter.py" "$meter_probe"
fi
"$bin/compute-cli" publisher-keygen "$init/publisher.key" "$init/publisher.pub"
python3 - "$init" "$client" <<'PY'
import hashlib,json,pathlib,sys
init,client=map(pathlib.Path,sys.argv[1:])
sha256=lambda data:hashlib.sha256(data).hexdigest()
for name,kind,output_bytes in [('cpu','line-stats',2048),('media','wav-flac',32768)]:
    template=dict(kind=kind,version=1,image=(init/f'{name}-image.log').read_text().strip(),
                  publisher='disposable-fixture',sbom_sha256=sha256(b'fixture only; SBOM admission excluded'),
                  provenance_sha256=sha256((client/'scripts/test-image.sh').read_bytes()),
                  license='Apache-2.0',max=dict(cpu_millis=2000,ram_mib=512,scratch_mib=16,gpus=0),
                  timeout_s=300,output_bytes=output_bytes)
    (init/f'{name}-template.json').write_text(json.dumps(template))
PY
"$bin/fixture" "$init/cpu-template.json" "$init/publisher.key" "$init/review.json"
"$bin/fixture" "$init/media-template.json" "$init/publisher.key" "$init/media-review.json"
POOL_DEMO_SCHEDULE=yes sh "$server/scripts/vm-demo.sh" "$init"
