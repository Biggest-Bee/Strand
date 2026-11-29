#!/bin/sh
# Launch the Strand GUI built from this repo's current source.
# Checks for updates first: fetches origin, reports how far behind
# local is, fast-forwards if possible, then builds and launches.
cd "$(dirname "$0")"
if ! command -v cargo >/dev/null 2>&1; then
    echo "cargo not found - install Rust from https://rustup.rs first" >&2
    exit 1
fi
# Version check: count commits remote is ahead of local HEAD.
git fetch origin >/dev/null 2>&1 || true
behind=$(git rev-list --count HEAD..@{u} 2>/dev/null)
[ -z "$behind" ] && behind=0
if [ "$behind" -gt 0 ] 2>/dev/null; then
    echo "Update found: $behind new commit(s) - pulling latest..."
    git pull --ff-only >/dev/null 2>&1 || \
        echo "Could not fast-forward (local changes or diverged) - running local checkout."
fi
echo "Building Strand GUI - first launch after an update can take a few minutes..."
cargo build --release -p strand-gui || exit 1
if command -v setsid >/dev/null 2>&1; then
    setsid ./target/release/strand-gui "$@" >/dev/null 2>&1 &
else
    nohup ./target/release/strand-gui "$@" >/dev/null 2>&1 &
fi
