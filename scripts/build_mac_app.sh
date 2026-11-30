#!/bin/bash
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
if [[ "$(uname -s)" != Darwin || "$(uname -m)" != arm64 ]]; then
    echo "Build this package on an Apple silicon Mac." >&2
    exit 1
fi

export MACOSX_DEPLOYMENT_TARGET=13.0
cargo build --manifest-path "$repo/Cargo.toml" --target-dir "$repo/target" \
    --locked --release -p harness-cli --target aarch64-apple-darwin

mkdir -p "$repo/dist"
staging="$(mktemp -d "$repo/target/mac-app.XXXXXX")"
trap 'rm -rf "$staging"' EXIT
app="$staging/image/Lightspeed Harness.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$repo/macos/Info.plist" "$app/Contents/Info.plist"
cp "$repo/target/aarch64-apple-darwin/release/lsh" "$app/Contents/MacOS/lsh"
cp "$repo/crates/harness-geometry/tests/fixtures/plate_with_hole.step" "$app/Contents/Resources/"

xcrun swiftc -O -swift-version 6 -target arm64-apple-macosx13.0 \
    "$repo/macos/Harness.swift" "$repo/macos/LightspeedHarness.swift" \
    -o "$app/Contents/MacOS/LightspeedHarness"

codesign --force --sign - "$app/Contents/MacOS/lsh"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
ln -s /Applications "$staging/image/Applications"
hdiutil create -quiet -fs HFS+ -format UDZO -volname "Lightspeed Harness" \
    -srcfolder "$staging/image" "$staging/Lightspeed Harness.dmg"
mv "$staging/Lightspeed Harness.dmg" "$repo/dist/Lightspeed Harness.dmg"
printf 'Built %s\n' "$repo/dist/Lightspeed Harness.dmg"
