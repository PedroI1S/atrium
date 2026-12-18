#!/usr/bin/env bash
# Builds the spike and runs every case. Exits non-zero if a case doesn't give
# its expected result. Arguments go to the runner (`--no-reuse` skips the
# cases that need a whole turn of the pid counter).
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$here"
export CARGO_TARGET_DIR="$here/target"
cargo build --quiet --release --locked --bins
exec "$CARGO_TARGET_DIR/release/cases" "$@"
