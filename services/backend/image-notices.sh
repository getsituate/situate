#!/usr/bin/env bash
set -euo pipefail

main() {
  local root=$PWD/notices rust crate name version
  local sources
  rust=$(rustc --print sysroot)/share/doc/rust
  mkdir -p "$root/rust"
  cp LICENSE "$root/"
  cp -R "$rust/COPYRIGHT-library.html" "$rust/licenses" "$root/rust/"

  # Select the target graph, not unrelated crates from the builder's cache.
  cargo tree --locked --no-dedupe --prefix none --edges normal,build --format '{p} {l}' |
    LC_ALL=C sort -u > "$root/packages.txt"
  while read -r name version _; do
    case "$name" in
      situate-backend|situate-sync-protocol) continue ;;
    esac
    crate="$name-${version#v}"
    sources=("$CARGO_HOME"/registry/src/*/"$crate")
    if [[ ${#sources[@]} != 1 || ! -d ${sources[0]} ]]; then
      printf 'Expected one registry source for %s.\n' "$crate" >&2
      exit 1
    fi
    (
      cd "${sources[0]}"
      mkdir -p "$root/$crate"
      find . -type f \( -iname 'license*' -o -iname 'licence*' -o -iname 'copying*' \
        -o -iname 'copyright*' -o -iname 'notice*' -o -iname 'unlicense*' \
        -o -iname 'authors' -o -iname 'third-party*' \) \
        -exec cp --parents -t "$root/$crate" -- {} +
      if [[ -z $(find "$root/$crate" -type f -size +0c ! -iname authors -print -quit) ]]; then
        printf 'Missing license notices for %s.\n' "$crate" >&2
        exit 1
      fi
    )
  done < "$root/packages.txt"
}

main
