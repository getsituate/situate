#!/usr/bin/env bash
set -euo pipefail

printf '%s\n' 'Preparing iOS build tools and locating the simulator.'
source "$(dirname "$0")/ios-build-tools.sh"

simulator_id=$(xcodebuildmcp simulator-management list --enabled --output json | jq -er '
  if .didError == false then .data.simulators else error("Simulator inventory unavailable") end
  | [.[] | select(.isAvailable and .state == "Shutdown"
    and .runtime == "iOS 27.2" and .name == "iPad (A16)") | .simulatorId]
  | if length == 1 then .[0] else error("Expected one available, shut-down iPad (A16) on iOS 27.2") end
')

printf '%s\n' 'Preparing the Rust toolchain for the iOS Simulator.'
rustup toolchain install "$ios_toolchain" --profile minimal --target aarch64-apple-ios-sim
printf '%s\n' 'Installing client dependencies.'
node tools/npm-ci.mjs client
printf '%s\n' 'Building the iOS Simulator shell kit.'
kit=$(node tools/run-coordinated.mjs --resource build -- bash client/scripts/build-ios-shell-preview.sh "$simulator_id")
printf '%s\n' 'Running the iOS Simulator smoke test.'
node client/scripts/test-native-ios.mjs --simulator-id "$simulator_id" --shell-kit "$kit" --shell-worker --timeout 3600
