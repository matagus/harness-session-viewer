#!/usr/bin/env bash
# Pre-push coverage gates, mirroring the CRAP workflow's regression check:
#   1. total line coverage must not drop below the floor pinned here;
#   2. no function's CRAP score may rise above .cargo-crap-baseline.json.
# Both share a single `cargo llvm-cov` test run.
#
# After intentionally raising coverage / lowering CRAP scores, refresh:
#   cargo llvm-cov --workspace --locked --lcov --output-path target/lcov.info
#   cargo crap --lcov target/lcov.info --format json --all-rows --sort file \
#     --output .cargo-crap-baseline.json
# then bump LINE_FLOOR below to the new TOTAL lines % (see report) and commit.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

# Current TOTAL line coverage at the time of pinning: 97.23%.
# Raised from 57.35% with the drill-down navigation work: the old floor
# was pinned on macOS where widget tests skip; this one is measured under
# Xvfb (Linux CI), where they run. Repinned after merging the appearance
# work (#40).
LINE_FLOOR=97.23

# cargo-llvm-cov needs rustup's toolchain (llvm-tools); a Homebrew cargo/rustc
# first on PATH breaks it, so prefer the rustup shims.
export PATH="$HOME/.cargo/bin:$PATH"

LCOV=target/pre-push-lcov.info

# Widget tests need a display. On headless Linux CI, wrap in xvfb-run.
# On macOS they skip themselves (GTK init needs the process main thread,
# which cargo test never provides), so the full gate can only run where
# they execute: detect that and defer to CI instead of failing on a
# measurement that structurally cannot reach the floor here.
RUN=(cargo)
if [[ "$(uname)" != "Darwin" ]] && command -v xvfb-run >/dev/null 2>&1; then
  RUN=(xvfb-run -a cargo)
fi

"${RUN[@]}" llvm-cov --workspace --locked --lcov --output-path "$LCOV"

TOTAL=$("${RUN[@]}" llvm-cov report --summary-only | awk '/^TOTAL/ { for (i = 1; i <= NF; i++) if ($i ~ /%$/) { print substr($i, 1, length($i) - 1); exit } }')
echo "Line coverage: ${TOTAL}% (floor: ${LINE_FLOOR}%)"
if [[ "$(uname)" == "Darwin" ]]; then
  echo "macOS: widget tests skip on worker threads; deferring the coverage gate to Linux CI (Xvfb)."
  exit 0
fi
awk -v t="$TOTAL" -v f="$LINE_FLOOR" 'BEGIN { exit !(t >= f) }' || {
  echo "FAIL: line coverage ${TOTAL}% dropped below the ${LINE_FLOOR}% floor." >&2
  echo "Add tests, or if the drop is intentional update LINE_FLOOR in scripts/coverage-gate.sh." >&2
  exit 1
}

cargo crap --lcov "$LCOV" --baseline .cargo-crap-baseline.json --fail-regression
