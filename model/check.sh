#!/bin/bash
# Checks the proofs with AnTT, and nothing from its cache.
#   ANTT        the `antt` executable, built from Rattle's repository with `cargo build --release -p antt`
#   ANTT_HOME   that repository's `antt/` folder, for its libraries
set -euo pipefail
: "${ANTT:=antt}" "${ANTT_HOME:?set ANTT_HOME to the antt/ folder of the Rattle repository}"
here=$(dirname "$(realpath "$0")") work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp -r "$here/src" "$work/src"
sed "s|ANTT/|$(realpath "$ANTT_HOME")/|g" "$here/antt-project.json" > "$work/antt-project.json"
if grep -RnE '^ *(axiom|pub axiom)|\?[a-z]' "$work/src"; then echo "an axiom or a hole" >&2; exit 1; fi
"$ANTT" check --no-cache "$@" "$work/src"
