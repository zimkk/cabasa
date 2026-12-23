#!/bin/bash
# Runs every check that this machine can. Set ANTT and ANTT_HOME for the proofs, and CABASA_MCP_PYTHON for MCP.
set -euo pipefail
cd "$(dirname "$0")"
cargo fmt --all --check
cargo clippy --workspace --all-targets --quiet -- -D warnings
cargo test --workspace --quiet
kernel/to_rust.sh --check
if [ -d ../rattle/rattle ] && command -v bazel > /dev/null; then
  bazel run //kernel:cabasa_kernel.dev
else
  echo "skipped the proofs of the code: no Bazel, or no Rattle in ../rattle"
fi
if [ -n "${ANTT:-}" ]; then model/check.sh; else echo "skipped the proofs of the model: ANTT isn't set"; fi
