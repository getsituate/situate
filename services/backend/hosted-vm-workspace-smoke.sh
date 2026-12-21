#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
exec node client/scripts/hosted-vm-workspace-smoke.mjs "$@"
