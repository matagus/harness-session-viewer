# Contributing

## Pre-commit hooks

Local gates mirror CI (fmt, clippy, MSRV 1.92 check, `cargo audit`,
`cargo deny`). On **push**, a coverage gate runs the test suite once and
fails if total line coverage drops below the floor pinned in
`scripts/coverage-gate.sh` or any function's CRAP score rises above
`.cargo-crap-baseline.json` (same regression rule as the CRAP workflow).
One-time setup:

```sh
pip install pre-commit          # or: brew install pre-commit
rustup toolchain install 1.92 --profile minimal
rustup component add llvm-tools-preview
cargo install cargo-audit cargo-llvm-cov cargo-crap --locked
pre-commit install --install-hooks --hook-type pre-push
```

Run all hooks manually with `pre-commit run --all-files` (coverage gate:
`pre-commit run coverage-gate --hook-stage pre-push --all-files`); refresh
pinned versions with `pre-commit autoupdate`. After intentionally improving
coverage, regenerate the baseline and bump the floor as described at the
top of `scripts/coverage-gate.sh`.
