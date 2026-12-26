#!/bin/sh
# Keep the existing offline build entry point.
set -eu
exec python3 "$(dirname "$0")/save-desktop-image.py" "$@"
