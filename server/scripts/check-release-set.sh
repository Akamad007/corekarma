#!/bin/sh
# Verify the four components of a clean source release. Only the receipt goes to stdout.
set -eu

if [ "$#" -ne 0 ]; then
    echo "Usage: sh scripts/check-release-set.sh" >&2
    exit 2
fi
server=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd -P)
root=$(dirname "$server")
if [ "$server" != "$root/server" ]; then
    echo "Run this check from the server component of a CoreKarma release." >&2
    exit 1
fi
stage=$(mktemp -d)
trap 'rm -r -- "$stage"' EXIT
trap 'exit 1' HUP INT TERM
export PYTHONDONTWRITEBYTECODE=1
components="server client server-ui client-ui"

monorepo_top=$(git -C "$root" rev-parse --show-toplevel 2>/dev/null || true)

require_clean() {
    changes=$(git -C "$1" status --porcelain --untracked-files=all)
    if [ -n "$changes" ]; then
        echo "$2 has staged, modified or untracked files. Review git status before release." >&2
        exit 1
    fi
}

snapshot() {
    if [ "$monorepo_top" = "$root" ]; then
        require_clean "$root" CoreKarma
        commit=$(git -C "$root" rev-parse --verify HEAD)
        for component in $components; do
            if [ "$(git -C "$root" cat-file -t "$commit:$component")" != tree ]; then
                echo "Expected a tracked directory for $component" >&2
                exit 1
            fi
            printf '%s %s\n' "$component" "$commit"
        done
        return
    fi
    for component in $components; do
        repo=$root/$component
        top=$(git -C "$repo" rev-parse --show-toplevel)
        if [ "$top" != "$repo" ]; then
            echo "Expected an independent Git checkout in $repo" >&2
            exit 1
        fi
        require_clean "$repo" "$component"
        commit=$(git -C "$repo" rev-parse --verify HEAD)
        printf '%s %s\n' "$component" "$commit"
    done
}

snapshot > "$stage/revisions"
# Clone the reviewed commit so ignored assets and build products cannot affect checks.
reviewed=$stage/source
if [ "$monorepo_top" = "$root" ]; then
    read -r name commit < "$stage/revisions"
    git clone --quiet --local --no-hardlinks --no-checkout --no-tags "$root" "$reviewed"
    git -C "$reviewed" checkout --quiet --detach "$commit"
else
    mkdir "$reviewed"
    while read -r name commit; do
        git clone --quiet --local --no-hardlinks --no-checkout --no-tags "$root/$name" "$reviewed/$name"
        git -C "$reviewed/$name" checkout --quiet --detach "$commit"
    done < "$stage/revisions"
fi
for component in $components; do
    (cd "$reviewed/$component" && python3 scripts/check_docs.py) >&2
done

(
    cd "$reviewed/server"
python3 scripts/check_migrations.py
    sh scripts/sync-protocol.sh --check ../client
    # Test synthetic releases only. Never inherit a real engine import target.
    unset COMPUTE_POOL_BUNDLE_TEST_CONTEXT
    python3 -E -s -B scripts/test-release-manifest.py
    python3 -E -s -B scripts/test-package-container.py
    python3 -E -s -B ../client/scripts/test-offline-image.py \
        Export.test_provider_checkout_match_before_staging \
        Export.test_arm64_provider_kit_rejects_the_wrong_architecture \
        Export.test_desktop_checkout_match \
        Export.test_desktop_kit_checks_every_arch_and_ignores_detached_metadata
    python3 ../client/scripts/check-desktop-host.py --with-server . --pack ../CKHOST.ZIP
    python3 -I -m zipfile -e ../CKHOST.ZIP ../host-checks
    for script in check-cpu-mcp.py test-cpu-mcp.py; do
        cmp "scripts/$script" "../host-checks/scripts/$script"
    done
    for script in check-desktop-host.py package-installer.py install_desktop.py release_manifest.py desktop_kit.py; do
        cmp "../client/scripts/$script" "../host-checks/scripts/$script"
    done
    cmp ../client/examples/cpu.json ../host-checks/examples/cpu.json
    cmp LICENSE ../host-checks/SERVER-LICENSE
    cd ../host-checks
    # The extracted runner checks every packaged file and runs both offline suites.
    python3 -E -s -B scripts/check-desktop-host.py --bundle
) >&2
for side in server client; do
    (
        cd "$reviewed/$side-ui"
        sh scripts/sync-embedded.sh --check "../$side"
        cd frontend
        npm ci --ignore-scripts --no-audit --no-fund
        npm run check
        npm run check:bundle
    ) >&2
    digest=$(cd "$reviewed/$side" && python3 scripts/build_inputs.py)
    case "$digest" in
        *[!0-9a-f]*) echo "Invalid $side build digest" >&2; exit 1 ;;
    esac
    if [ "${#digest}" -ne 64 ]; then
        echo "Expected one SHA-256 build digest for $side" >&2
        exit 1
    fi
    printf '%s-build-inputs-sha256 %s\n' "$side" "$digest" >> "$stage/builds"
done
snapshot > "$stage/after"
cmp "$stage/revisions" "$stage/after" >&2
cat "$stage/revisions" "$stage/builds"
