#!/bin/sh
# Run as root only inside a disposable systemd test VM.
set -eu
test "$(id -u)" = 0
test "${COMPUTE_POOL_DISPOSABLE:-}" = yes
. "$(dirname "$0")/qualification-engine.sh"
arch=$(uname -m)
tmp=$(mktemp -d)
cd "$tmp"
base="https://github.com/google/gvisor/releases/download/release-20261123.2"
archive="gvisor-$arch.tar.bz2"
# These archive digests are reviewed release inputs. Verify before decoding or installing.
case "$arch" in
  aarch64) expected=d2dc0e7456f80d47e52fdc6f84b820fb50f3c44c137e9e48b37ed692680b6dddc3335e8cbf65b5bc5851aa75e9da410b7b1cd21a5be402714456a23d070bd757 ;;
  x86_64) expected=bd0c27a0ad9489d5df82bce740512311db01755e2bc5be66564bbdf8febddf8eec46881a1d02fc79f7b2d167b6a320dc7596259df4d20f2e8dcf36db2273e967 ;;
  *) exit 1 ;;
esac
curl -fsSL --proto '=https' --proto-redir '=https' "$base/$archive" -o "$archive"
printf '%s  %s\n' "$expected" "$archive" | sha512sum -c -
python3 -m tarfile --filter=data -e "$archive" .
binary=$(find . -type f -name runsc -print -quit)
install -m 0755 "$binary" /usr/local/bin/compute-pool-runsc
install -d -m0755 /usr/local/bin/gvisor-bin
cp -a ./gvisor-bin/. /usr/local/bin/gvisor-bin/
python3 - <<'PY'
import json, pathlib
p=pathlib.Path('/etc/docker/daemon.json')
v=json.loads(p.read_text()) if p.exists() else {}
v.setdefault('runtimes',{})['compute-pool-cpu']={'path':'/usr/local/bin/compute-pool-runsc','runtimeArgs':['--platform=systrap','--network=none']}
p.write_text(json.dumps(v,indent=2))
PY
systemctl restart docker
/usr/local/bin/compute-pool-runsc --version
sha256sum /usr/local/bin/compute-pool-runsc
