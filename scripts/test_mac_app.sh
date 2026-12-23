#!/bin/bash
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
scratch="$(mktemp -d "$repo/target/mac-test.XXXXXX")"
trap 'rm -rf "$scratch"' EXIT
ditto -x -k "$repo/dist/Lightspeed-Harness.zip" "$scratch"
app="$scratch/Lightspeed Harness.app"
codesign --verify --deep --strict "$app"

xcrun swiftc -swift-version 6 -D HARNESS_SMOKE_TEST "$repo/macos/Harness.swift" "$repo/macos/HarnessModels.swift" \
    "$repo"/macos/App/*.swift "$repo/macos/HarnessSmokeTest.swift" \
    -o "$scratch/test-harness"
(
    cd "$scratch"
    # Set LSH_BUILD123D_TEST_PYTHON to a Python with build123d to also run the real second engine (CI does).
    env -i PATH=/nonexistent LSH_BUILD123D_TEST_PYTHON="${LSH_BUILD123D_TEST_PYTHON:-}" "$scratch/test-harness" "$app" "$scratch" \
        "$repo/crates/harness-geometry/tests/fixtures/block.stl" "$repo/crates/harness-cli/tests/fixtures"
)
