#!/usr/bin/env bash

if [[ $(uname -m) != arm64 || ! -d ${DEVELOPER_DIR:?Set DEVELOPER_DIR to a full Xcode installation}/Platforms/iPhoneOS.platform ]]; then
  echo 'iOS builds require Apple Silicon and the Xcode iOS SDK.' >&2
  exit 1
fi

ios_tools=$(mktemp -d "${RUNNER_TEMP:?}/situate-ios.XXXXXX")
trap 'rm -rf -- "$ios_tools"' EXIT

fetch_ios_tool() {
  local url=$1 archive=$2 sha256=$3
  curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
    --retry 3 --retry-all-errors --retry-max-time 180 --connect-timeout 15 --max-time 120 \
    --output "$archive" "$url"
  printf '%s  %s\n' "$sha256" "$archive" | shasum -a 256 --check
}

fetch_ios_tool https://github.com/yonaskolb/XcodeGen/releases/download/2.45.4/xcodegen.zip \
  "$ios_tools/xcodegen.zip" 090ec29491aad50aec10631bf6e62253fed733c50f3aab0f5ffc86bc170bdbef
unzip -q "$ios_tools/xcodegen.zip" -d "$ios_tools"

mcp=xcodebuildmcp-2.7.0-darwin-arm64
fetch_ios_tool "https://github.com/getsentry/MobileBuildMCP/releases/download/v2.7.0/$mcp.tar.gz" \
  "$ios_tools/$mcp.tar.gz" bd724a2c0e6ffe027b3f46257e66d626149a64cd045f4867124bd683b3cf081a
tar -xzf "$ios_tools/$mcp.tar.gz" -C "$ios_tools"
export PATH="${VOLTA_HOME:?}/bin:$ios_tools/xcodegen/bin:$ios_tools/$mcp/bin:$PATH"

ios_toolchain=$(python3 -c 'import sys, tomllib; print(tomllib.load(sys.stdin.buffer)["toolchain"]["channel"])' < client/rust-toolchain.toml)
if [[ ! $ios_toolchain =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo 'Expected a pinned Client Rust toolchain.' >&2
  exit 1
fi
