# Sourced by the Linux provider launchers after docker-local.sh.
load_offline_provider() {
    # Both entry points require a native supervisor, even if Docker can
    # emulate the packaged poller or runs inside a different Linux VM.
    case "$(uname -s)/$(uname -m)" in
        Linux/x86_64|Linux/amd64) host_arch=amd64 ;;
        Linux/aarch64|Linux/arm64) host_arch=arm64 ;;
        *) echo 'The host supervisor requires Linux amd64 or arm64.' >&2; return 1 ;;
    esac
    if [ ! -f provider-image.sha256 ] || [ ! -f provider-image.ids ]; then
        echo "Incomplete offline kit: missing image verification files. Extract the verified provider archive again." >&2
        return 1
    fi
 case "$(local_docker info --format '{{.OSType}}/{{.Architecture}}')" in
  linux/x86_64|linux/amd64) engine_arch=amd64 ;;
  linux/aarch64|linux/arm64) engine_arch=arm64 ;;
  *) echo 'The offline provider kit requires a Linux amd64 or arm64 Docker engine.' >&2; return 1 ;;
 esac
 # Earlier provider kits were exclusively amd64 and lack the architecture record.
 provider_arch=amd64
 if [ -e provider-image.arch ] || [ -L provider-image.arch ]; then
  if [ ! -f provider-image.arch ] || [ -L provider-image.arch ]; then
   echo 'Invalid provider kit architecture file.' >&2; return 1
  fi
  provider_arch=$(cat provider-image.arch) || return 1
 fi
 case "$provider_arch" in
  amd64|arm64) ;;
  *) echo 'Invalid provider kit architecture.' >&2; return 1 ;;
 esac
    if [ "$provider_arch" != "$engine_arch" ] || [ "$provider_arch" != "$host_arch" ]; then
  echo "The provider kit is for Linux $provider_arch. Select the kit matching the host and Docker engine." >&2
  return 1
 fi
 provider_tag=compute-pool-provider:offline-$provider_arch
    if ! expected_checksum=$(cat provider-image.sha256) ||
        ! actual_checksum=$(sha256sum provider-image.tar.gz) ||
        [ -z "$actual_checksum" ] || [ "$actual_checksum" != "$expected_checksum" ]; then
        echo "Provider image checksum mismatch. Verify and extract the kit again." >&2
        return 1
    fi
    # Startup can reuse an installed image; staging also exercises the archive import.
    if [ "${1:-}" = reuse ] &&
  POOL_PROVIDER_IMAGE=$(local_offline_image_id "$provider_tag" provider-image.ids 2>/dev/null); then
        export POOL_PROVIDER_IMAGE
        return 0
    fi
    local_docker image load --input provider-image.tar.gz >/dev/null || return 1
 POOL_PROVIDER_IMAGE=$(local_offline_image_id "$provider_tag" provider-image.ids) || return 1
    export POOL_PROVIDER_IMAGE
}
