#!/usr/bin/env bash
set -euo pipefail

if [[ $(uname -m) != arm64 || ! -d ${DEVELOPER_DIR:?Set DEVELOPER_DIR to a full Xcode installation}/Platforms/iPhoneSimulator.platform ]]; then
  echo 'iOS verification requires Apple Silicon and the Xcode iOS Simulator SDK.' >&2
  exit 1
fi

tools=$(mktemp -d "${RUNNER_TEMP:?}/situate-ios.XXXXXX")
trap 'rm -rf -- "$tools"' EXIT

fetch_tool() {
  local url=$1 archive=$2 sha256=$3
  curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
    --output "$archive" "$url"
  printf '%s  %s\n' "$sha256" "$archive" | shasum -a 256 --check
}

fetch_tool https://github.com/yonaskolb/XcodeGen/releases/download/2.45.4/xcodegen.zip \
  "$tools/xcodegen.zip" 090ec29491aad50aec10631bf6e62253fed733c50f3aab0f5ffc86bc170bdbef
unzip -q "$tools/xcodegen.zip" -d "$tools"

mcp=xcodebuildmcp-2.7.0-darwin-arm64
fetch_tool "https://github.com/getsentry/MobileBuildMCP/releases/download/v2.7.0/$mcp.tar.gz" \
  "$tools/$mcp.tar.gz" bd724a2c0e6ffe027b3f46257e66d626149a64cd045f4867124bd683b3cf081a
tar -xzf "$tools/$mcp.tar.gz" -C "$tools"
export PATH="${VOLTA_HOME:?}/bin:$tools/xcodegen/bin:$tools/$mcp/bin:$PATH"

simulator_id=$(xcodebuildmcp simulator-management list --enabled --output json | jq -er '
  if .didError == false then .data.simulators else error("Simulator inventory unavailable") end
  | [.[] | select(.isAvailable and .state == "Shutdown"
    and .runtime == "iOS 26.5" and .name == "iPad (A16)") | .simulatorId]
  | if length == 1 then .[0] else error("Expected one available, shut-down iPad (A16) on iOS 26.5") end
')

toolchain=$(python3 -c 'import sys, tomllib; print(tomllib.load(sys.stdin.buffer)["toolchain"]["channel"])' < client/rust-toolchain.toml)
if [[ ! $toolchain =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo 'Expected a pinned Client Rust toolchain.' >&2
  exit 1
fi
rustup toolchain install "$toolchain" --profile minimal --target aarch64-apple-ios-sim
node tools/npm-ci.mjs client
node client/scripts/test-native-ios.mjs --simulator-id "$simulator_id" --timeout 1500
