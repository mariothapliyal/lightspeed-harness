#!/bin/bash
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
scratch="$(mktemp -d "$repo/target/mac-test.XXXXXX")"
mount="$scratch/image"
mkdir "$mount"
trap 'hdiutil detach -quiet "$mount"; rm -rf "$scratch"' EXIT
hdiutil attach -quiet -nobrowse -readonly -mountpoint "$mount" "$repo/dist/Lightspeed Harness.dmg"
app="$scratch/Lightspeed Harness.app"
ditto "$mount/Lightspeed Harness.app" "$app"
codesign --verify --deep --strict "$app"

xcrun swiftc -swift-version 6 "$repo/macos/Harness.swift" "$repo/macos/HarnessSmokeTest.swift" \
    -o "$scratch/test-harness"
(
    cd "$scratch"
    env -i PATH=/nonexistent "$scratch/test-harness" "$app" "$scratch" \
        "$repo/crates/harness-geometry/tests/fixtures/block.stl"
)
