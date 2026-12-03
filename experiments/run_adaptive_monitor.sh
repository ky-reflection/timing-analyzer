#!/bin/sh
set -eu

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
trial=$(mktemp -d "${TMPDIR:-/tmp}/timing-adaptive.XXXXXX")
trap 'rm -rf -- "$trial"' EXIT
cp -R "$root/Cargo.toml" "$root/Cargo.lock" "$root/src" "$trial/"
ln -s "$root/benchmark" "$trial/benchmark"
ln -s "$root/tests" "$trial/tests"
cd "$trial"
patch -s -p1 < "$root/experiments/adaptive_monitor.patch"
CARGO_TARGET_DIR="$trial/target" cargo run --release --locked --offline \
    --features experimental-adaptive-monitor --bin bench_audio -- "$@"
