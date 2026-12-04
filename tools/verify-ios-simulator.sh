#!/usr/bin/env bash
set -euo pipefail

source "$(dirname "$0")/ios-build-tools.sh"

simulator_id=$(xcodebuildmcp simulator-management list --enabled --output json | jq -er '
  if .didError == false then .data.simulators else error("Simulator inventory unavailable") end
  | [.[] | select(.isAvailable and .state == "Shutdown"
    and .runtime == "iOS 26.5" and .name == "iPad (A16)") | .simulatorId]
  | if length == 1 then .[0] else error("Expected one available, shut-down iPad (A16) on iOS 26.5") end
')

rustup toolchain install "$ios_toolchain" --profile minimal --target aarch64-apple-ios-sim
node tools/npm-ci.mjs client
kit=$(node tools/run-coordinated.mjs --resource build -- bash client/scripts/build-ios-shell-preview.sh "$simulator_id")
node client/scripts/test-native-ios.mjs --simulator-id "$simulator_id" --shell-kit "$kit" --shell-worker --timeout 2400
