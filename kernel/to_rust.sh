#!/bin/bash
# Writes rust/lib.rs from src/lib.rt by leaving out what only Rattle reads: contracts and marks.
# With --check, it only fails if the file is out of date.
set -euo pipefail
cd "$(dirname "$0")"
without_contracts() {
  echo "// Written by to_rust.sh from ../src/lib.rt. Don't edit it."
  awk '/^#!\[(targets|total)/ { next } /^ *(requires|ensures)( [a-z_]+)? \{.*\}$/ { next } { print }' src/lib.rt | cat -s
}
out=$(without_contracts | rustfmt --edition 2024 --config-path ..)
if [ "${1:-}" = --check ]; then
  diff <(echo "$out") rust/lib.rs || { echo "run kernel/to_rust.sh" >&2; exit 1; }
else
  echo "$out" > rust/lib.rs
fi
