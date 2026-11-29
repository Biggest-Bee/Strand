#!/bin/sh
# Launch the Strand GUI built from this repo's current source.
# Pulls latest main first (best-effort), rebuilds only on source
# changes, then starts the GUI detached from this shell.
cd "$(dirname "$0")"
if ! command -v cargo >/dev/null 2>&1; then
    echo "cargo not found - install Rust from https://rustup.rs first" >&2
    exit 1
fi
git pull --ff-only >/dev/null 2>&1 || true
echo "Building Strand GUI - first launch after an update can take a few minutes..."
cargo build --release -p strand-gui || exit 1
if command -v setsid >/dev/null 2>&1; then
    setsid ./target/release/strand-gui "$@" >/dev/null 2>&1 &
else
    nohup ./target/release/strand-gui "$@" >/dev/null 2>&1 &
fi
