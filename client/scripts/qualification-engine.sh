# Source from a disposable Linux qualification script before creating fixtures.
# The cgroups and canaries belong to the machine running the supervisor.
. "$(dirname "$0")/../docker-local.sh"
require_provider_engine
if ! controls=$(local_docker info --format '{{.CgroupDriver}} {{.CgroupVersion}}') ||
    [ "$controls" != 'cgroupfs 2' ]; then
    echo 'Use the local provider engine with cgroupfs and cgroup v2.' >&2
    exit 1
fi

require_probe_image() {
    # Reject options, whitespace, unpinned tags and ambiguous digest suffixes.
    case "$1" in
        -*|*[!a-zA-Z0-9./_:@-]*|@*|*@*@*) return 2 ;;
        *@sha256:*) valid_image_id "${1#*@}" || return 2 ;;
        *) return 2 ;;
    esac
    case "$2" in
        cpu-profile-probe|cpu-meter-probe) ;;
        *) return 2 ;;
    esac
    config=$(local_docker image inspect --format '{{if .Config.Volumes}}yes{{else}}no{{end}} {{json .Config.Entrypoint}}' -- "$1") || {
        echo 'Load the reviewed probe by digest on the provider engine first.' >&2
        return 1
    }
    if [ "${config%% *}" != no ]; then
        echo 'Use a probe without image-declared volumes.' >&2
        return 1
    fi
    if [ "$config" != "no [\"/work/$2\"]" ]; then
        echo "Use the reviewed $2 digest with entrypoint /work/$2." >&2
        return 1
    fi
}
