#!/bin/sh
# Retain the POSIX entrypoint used by the offline image qualification workflow.
exec python3 "$(dirname "$0")/check-desktop-kit.py" "$@"
