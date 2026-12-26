#!/bin/sh
# Use the verifier from a trusted source checkout before extracting a release.
exec python3 "$(dirname "$0")/release-manifest.py" verify "$@"
