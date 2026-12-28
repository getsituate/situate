---
name: bash-best-practices
description: Use for writing, changing or reviewing Bash scripts and non-trivial shell automation on macOS and Linux CI, not for running routine terminal commands.
---

# Bash scripts

Follow repository conventions first. Linux CI support does not imply Linux desktop support. Use Volta for Node/npm and coordinated commands for artifact-writing tests and builds. Read `.env` only through the repository's data parser. Never source or evaluate it, trace credentials, or add secret-manager CLI dependencies.

Choose another language for more than about 200 lines of logic, complex nested data, parallel execution requiring error handling, or designs that would require evaluating user input. Never use `eval` on user input.

## Script structure

Start every script with the Bash shebang and strict mode. Put the main logic in `main`, called last. Provide `--help`, validate argument count and types early, and check required tools before doing work. Use distinct exit codes for usage, missing dependencies and runtime failures. For example:

```bash
#!/usr/bin/env bash
set -euo pipefail

readonly EXIT_USAGE=64 EXIT_DEPENDENCY=65 EXIT_RUNTIME=66

die() { printf '%s\n' "$2" >&2; exit "$1"; }
require() {
  command -v "$1" >/dev/null 2>&1 || die "$EXIT_DEPENDENCY" "Missing dependency: $1"
}

main() {
  local usage="Usage: ${0##*/} DIRECTORY"
  if [[ "${1:-}" == "--help" ]]; then
    printf '%s\n' "$usage"
    return 0
  fi
  [[ $# == 1 && -d "${1:-}" ]] || die "$EXIT_USAGE" "$usage"
  require find
  cd -- "$1" || die "$EXIT_RUNTIME" "Cannot enter directory"
  find . -type f || die "$EXIT_RUNTIME" "Cannot list files"
}

main "$@"
```

Prefer `return` in functions so the caller can decide how to recover. Send errors to stderr. Use `snake_case` for variables, `local` inside functions and `readonly UPPER_SNAKE_CASE` for constants.

## Preserve failures and argument boundaries

- Check critical commands explicitly. Bash suppresses `-e` in some contexts, including functions used as conditions. Neither strict mode nor `pipefail` propagates a failed producer's status through process substitution.
- Initialize `local -r` on the declaration line. For fallible substitutions, declare first and check the assignment separately: `local filename; filename="$(basename "$1")" || return`. A declaration such as `local -r filename="$(...)"` returns the declaration status and can hide failure. The same applies to `readonly`.
- Double-quote expansions including `"$@"`; use single quotes for literals. Prefer `[[ ]]` to `[ ]`. Arithmetic and conditional expressions do not require quotes to prevent splitting; quote the right side of `==` for literal comparison.
- Use globs with an explicit no-match policy or `while IFS= read -r line` for line records, never `for f in $(command)`. Use NUL delimiters for arbitrary filenames.
- Register an `EXIT` trap as soon as the script owns temporary resources. Clean only paths it created, on success, failure and Ctrl+C. Keep variables available until the trap runs. For example, at script scope:

```bash
work_dir="$(mktemp -d)" || die "$EXIT_RUNTIME" "Cannot create temporary directory"
cleanup() {
  [[ -z "$work_dir" ]] || rm -rf -- "$work_dir"
}
trap cleanup EXIT
```

## Verification

Run [ShellCheck](https://www.shellcheck.net/) with `shellcheck -x script.sh` on every script. Integrate it into CI or pre-commit hooks within authorized scope. Check argument handling with spaces and missing inputs, and force a failing command to verify the exit status and cleanup.

Consult [common mistakes](references/anti-patterns.md) for shell pitfalls and [macOS/Linux differences](references/cross-platform.md) before relying on Bash versions or BSD/GNU options for `sed -i`, `date`, `find`, `readlink`, `grep`, `xargs` or `mktemp`.
