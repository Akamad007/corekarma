#!/bin/sh
# Build a digest-addressed scratch image in a disposable Linux VM using its
# private registry. The approved executable must already be built for Linux.
set -eu
test "${COMPUTE_POOL_DISPOSABLE:-}" = yes
test "$#" -eq 1
. "$(dirname "$0")/qualification-engine.sh"
bin=$(realpath "$1")
work=$(basename "$bin")
case "$work" in line-stats|wav-flac|cpu-profile-probe|cpu-meter-probe) ;; *) exit 2;; esac
port=${POOL_TEST_REGISTRY_PORT:-5000}
case "$port" in ''|*[!0-9]*) exit 2;; esac
test "$port" -ge 1
test "$port" -le 65535
repository="127.0.0.1:$port/compute-pool/$work"
dir=$(mktemp -d)
trap 'rm -rf -- "$dir"' EXIT
trap 'exit 1' HUP INT TERM
# The private parent stays 0700. Public image directories must be traversable by UID 65532.
umask 022
mkdir -p "$dir/root/work" "$dir/root/tmp"
chmod 1777 "$dir/root/tmp"
install -m755 "$bin" "$dir/root/work/$work"
ldd "$bin" | awk '{for(i=1;i<=NF;i++)if(substr($i,1,1)=="/")print $i}' | while read -r lib; do
 mkdir -p "$dir/root$(dirname "$lib")"
 cp -L "$lib" "$dir/root$lib"
done
test -n "$(find "$dir/root" -name 'ld-linux*' -print -quit)"
cat > "$dir/Dockerfile" <<EOF
FROM scratch
COPY root /
USER 65532:65532
ENTRYPOINT ["/work/$work"]
EOF
local_docker build -q -t "$repository:fixture" "$dir" >/dev/null
local_docker push "$repository:fixture" >/dev/null
digest=$(local_docker image inspect --format '{{range .RepoDigests}}{{println .}}{{end}}' "$repository:fixture" |
    awk -v prefix="$repository@sha256:" 'index($0,prefix)==1 {print; exit}')
test -n "$digest"
printf '%s\n' "$digest"
