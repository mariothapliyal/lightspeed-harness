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
    env -i PATH=/nonexistent "$scratch/test-harness" "$app" "$scratch" \
        "$repo/crates/harness-geometry/tests/fixtures/block.stl" "$repo/crates/harness-cli/tests/fixtures"
)

test_key="$(openssl rand -base64 32)"
other_key="$(openssl rand -base64 32)"
test_pub="$(LIGHTSPEED_UPDATE_SIGNING_KEY="$test_key" xcrun swift "$repo/scripts/sign_mac_update.swift" public-key)"
other_pub="$(LIGHTSPEED_UPDATE_SIGNING_KEY="$other_key" xcrun swift "$repo/scripts/sign_mac_update.swift" public-key)"
LIGHTSPEED_UPDATE_SIGNING_KEY="$test_key" xcrun swift "$repo/scripts/sign_mac_update.swift" sign \
    "$repo/dist/Lightspeed-Harness.zip" "$scratch/test.sig"
xcrun swift "$repo/scripts/sign_mac_update.swift" verify \
    "$repo/dist/Lightspeed-Harness.zip" "$scratch/test.sig" "$test_pub"
if xcrun swift "$repo/scripts/sign_mac_update.swift" verify \
    "$repo/dist/Lightspeed-Harness.zip" "$scratch/test.sig" "$other_pub" 2>/dev/null; then
    echo "Expected sign_mac_update.swift verify to reject a mismatched public key." >&2
    exit 1
fi
