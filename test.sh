#!/bin/bash
# Runs every check that this machine can. Set ANTT and ANTT_HOME for the proofs, and CABASA_MCP_PYTHON for MCP.
set -euo pipefail
cd "$(dirname "$0")"
cargo fmt --all --check
cargo clippy --workspace --all-targets --quiet -- -D warnings
cargo test --workspace --quiet
kernel/to_rust.sh --check
if [ -n "${ANTT:-}" ]; then model/check.sh; else echo "skipped the proofs: ANTT isn't set"; fi
