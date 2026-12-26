#!/bin/sh
set -eu
check_only=false
if [ "${1:-}" = --check ]; then
    check_only=true
    shift
fi
if [ "$#" -ne 1 ] || [ ! -f "$1/crates/compute-client/Cargo.toml" ]; then
    printf 'Usage: %s [--check] CLIENT_CHECKOUT\n' "$0" >&2
    exit 2
fi
ui=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
backend=$(CDPATH= cd -- "$1" && pwd)
embedded=crates/compute-client/src/ui
shared=crates/compute-protocol/web
snapshot_directories="$embedded $shared"
stage=$(mktemp -d)
trap 'rm -r -- "$stage"' EXIT
trap 'exit 1' HUP INT TERM

# Check the leaf and its parents within each checkout before exporting.
# A linked destination could otherwise redirect writes outside the backend.
reject_links() {
    relative=$2
    while :; do
        if [ -L "$1/$relative" ]; then
            printf 'Refusing symbolic link in UI export: %s\n' "$1/$relative" >&2
            exit 1
        fi
        case "$relative" in
            */*) relative=${relative%/*} ;;
            *) break ;;
        esac
    done
}

stage_assets() {
    reject_links "$ui" "$1"
    reject_links "$ui" "$3"
    (
        cd "$ui/$1"
        find . \( -type f -o -type l \) -print | sed 's|^./||' | LC_ALL=C sort
    ) > "$stage/files"
    diff -u "$ui/$3" "$stage/files"
    while IFS= read -r file; do
        reject_links "$ui" "$1/$file"
        reject_links "$backend" "$2/$file"
        mkdir -p "$(dirname "$2/$file")"
        cp "$ui/$1/$file" "$2/$file"
        shasum -a 256 "$2/$file"
    done < "$ui/$3"
}

reject_links "$ui" frontend/package-lock.json
reject_links "$backend" frontend/package-lock.json
reject_links "$backend" frontend/embedded.sha256
mkdir -p "$stage/frontend"
cp "$ui/frontend/package-lock.json" "$stage/frontend/"
(
    cd "$stage"
    shasum -a 256 frontend/package-lock.json
    stage_assets web "$embedded" scripts/embedded-files.txt
    stage_assets shared "$shared" scripts/shared-files.txt
) > "$stage/frontend/embedded.sha256"

# Check every managed tree before copying even the first snapshot. Use find
# arguments so whitespace and newlines in unexpected names stay intact.
(
  cd "$backend"
  for file in frontend/package-lock.json frontend/embedded.sha256; do
    if [ -e "$file" ] && [ ! -f "$file" ]; then
      printf 'Expected a regular file at %s. Review before exporting.\n' "$file" >&2
      exit 1
    fi
  done
  if [ ! -d frontend ]; then
    printf 'Missing backend frontend directory. Check the destination checkout.\n' >&2
    exit 1
  fi
  for directory in $snapshot_directories; do
    [ -e "$directory" ] || continue
    find "$directory" -exec sh -c '
      stage=$1
      shift
      for path do
        if [ -L "$path" ]; then
          printf "Refusing symbolic link in UI export: %s\n" "$path" >&2
          exit 1
        elif [ -d "$path" ] && [ -d "$stage/$path" ]; then
          continue
        elif [ -f "$path" ] && [ -f "$stage/$path" ]; then
          continue
        fi
        printf "Unexpected UI destination entry: %s. Review before exporting.\n" "$path" >&2
        exit 1
      done
    ' preflight "$stage" {} + || exit 1
  done
)

if [ "$check_only" = false ]; then
    for directory in $snapshot_directories; do
        cp -R "$stage/$directory/." "$backend/$directory/"
    done
    cp "$stage/frontend/package-lock.json" "$stage/frontend/embedded.sha256" "$backend/frontend/"
fi
for directory in $snapshot_directories; do
    diff -qr "$stage/$directory" "$backend/$directory"
done
cmp "$stage/frontend/package-lock.json" "$backend/frontend/package-lock.json"
cmp "$stage/frontend/embedded.sha256" "$backend/frontend/embedded.sha256"
