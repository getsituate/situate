#!/usr/bin/env bash
set -euo pipefail

signing_inputs=(APPLE_TEAM_ID APPLE_IOS_DISTRIBUTION_P12_BASE64 APPLE_IOS_DISTRIBUTION_P12_PASSWORD \
  APPLE_IOS_APP_PROFILE_BASE64 APPLE_IOS_WORKER_PROFILE_BASE64)
export -n "${signing_inputs[@]}"
source "$(dirname "$0")/ios-build-tools.sh"
rustup toolchain install "$ios_toolchain" --profile minimal --target aarch64-apple-ios
kit=$(node tools/run-coordinated.mjs --resource build -- bash client/scripts/build-ios-shell-preview.sh --device)
export "${signing_inputs[@]}"
node tools/run-coordinated.mjs --resource build -- node tools/actions-ios-release.mjs build "$kit"
