#!/usr/bin/env bash
set -euo pipefail

# The desktop lanes finish before the two simulator builds share this disk.
if [[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted &&
      ${GITHUB_WORKSPACE:-} -ef . && ! -L client && ! -L client/target ]]; then
  rm -rf -- client/target/debug client/target/native-smoke
fi

printf '%s\n' 'Preparing iOS build tools and locating simulators.'
source "$(dirname "$0")/ios-build-tools.sh"

inventory=$(xcodebuildmcp simulator-management list --enabled --output json)
simulator_id() {
  jq -er --arg model "$1" '
    if .didError == false then .data.simulators else error("Simulator inventory unavailable") end
    | [.[] | select(.isAvailable and .state == "Shutdown" and .name == $model
      and (.runtime == "iOS 27.2" or ($model == "iPhone Duo" and .runtime == "iOS 27.2.iPhone19.4"))) | .simulatorId]
    | if length == 1 and (.[0] | type == "string" and length > 0) then .[0]
      else error("Expected one available, shut-down \($model) on iOS 27.2") end
  ' <<< "$inventory"
}

duo_id=$(simulator_id 'iPhone Duo')

duo_source=https://raw.githubusercontent.com/skarol/duoctl/c6ff3e961a9858fb061907448e702d7d1617dc4a/skills/duoctl/scripts
fetch_ios_tool "$duo_source/duoctl" "$ios_tools/duoctl" 2cac62ae4de41403e94ed879d086e8e2bce4a0722fdef2b70ee51361be0368db
fetch_ios_tool "$duo_source/duoctl-helper.m" "$ios_tools/duoctl-helper.m" be2c6dc803d8488d338fdc8e7930b8a2dfe0d8e25685139b5069a4ca7c1bd6c9
chmod 700 "$ios_tools/duoctl"

printf '%s\n' 'Preparing the Rust toolchain for the iOS Simulator.'
rustup toolchain install "$ios_toolchain" --profile minimal --target aarch64-apple-ios-sim
printf '%s\n' 'Installing client dependencies.'
node tools/npm-ci.mjs client
ipad_id=$(simulator_id 'iPad (A16)')
# ios_tools is private to this verification and removed on exit.
if [[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted ]]; then
  export SITUATE_IOS_FRONTEND_RECEIPT="$ios_tools/frontend.sha256"
fi
printf '%s\n' 'Building the iOS Simulator shell kit.'
kit=$(node tools/run-coordinated.mjs --resource build -- bash client/scripts/build-ios-shell-preview.sh "$ipad_id")
printf '%s\n' 'Running the iPad shell worker journey.'
node client/scripts/test-native-ios.mjs --simulator-id "$ipad_id" --shell-kit "$kit" --shell-worker --timeout 3600

# Keep only one simulator running during the next build and onboarding journey.
xcrun simctl shutdown "$ipad_id"
printf '%s\n' 'Running the iPhone Duo fold cycle.'
PATH="$VOLTA_HOME/bin:$ios_tools:$PATH" node client/scripts/test-native-ios.mjs --simulator-id "$duo_id" --duo --timeout 3600
