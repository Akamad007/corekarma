#!/bin/sh
cd "$(dirname "$0")" || exit 1
./start.sh
code=$?
printf '\nPress Return to close this window. '
read -r _
exit "$code"
