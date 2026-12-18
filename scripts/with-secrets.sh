#!/usr/bin/env bash
# Usage: with-secrets.sh REASON COMMAND...
# Runs COMMAND with the optional secrets in secretspec.toml. Without SecretSpec
# installed, or with no provider chosen, it never prompts: COMMAND runs with
# whatever secrets the environment already holds.
set -euo pipefail

reason=$1
shift
if ! command -v secretspec >/dev/null; then
    exec "$@"
fi
if [[ -z ${SECRETSPEC_PROVIDER:-} ]] &&
    ! secretspec config global show 2>/dev/null | grep -q '^Provider: [^(]'; then
    export SECRETSPEC_PROVIDER=env
fi
# A global profile chosen for another project would not exist here.
exec secretspec run --profile "${SECRETSPEC_PROFILE:-default}" --reason "$reason" -- "$@"
