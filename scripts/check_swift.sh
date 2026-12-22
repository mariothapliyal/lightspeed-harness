#!/usr/bin/env bash
# Checks the Mac app's Swift on Linux, in about two minutes and without a Mac:
#
#   bash scripts/check_swift.sh           parse every file; build and run the client smoke test
#   bash scripts/check_swift.sh --fast    parse every file; check the types of the client and the models
#
# It needs swiftc 6 on the PATH (or SWIFTC set to it) and openssl. It cannot check the types in
# macos/App/, which needs SwiftUI: only the Mac app workflow builds and runs those. Apple's modules
# that the client uses are stood in for by scripts/swift_on_linux/, which is never part of the app.
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
swiftc="${SWIFTC:-swiftc}"
command -v "$swiftc" >/dev/null || {
  echo "no swiftc: install Swift 6 for Linux (https://www.swift.org/install/linux/), or set SWIFTC" >&2
  exit 2
}
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
modules=(CryptoKit Darwin CoreGraphics UniformTypeIdentifiers)
client=("$repo/macos/Harness.swift" "$repo/macos/HarnessModels.swift")

echo "== parse every Swift file"
"$swiftc" -frontend -parse -swift-version 6 -D HARNESS_SMOKE_TEST "$repo"/macos/*.swift "$repo"/macos/App/*.swift

mkdir "$scratch/modules"
for module in "${modules[@]}"; do
  "$swiftc" -emit-library -static -emit-module -parse-as-library -module-name "$module" \
    -emit-module-path "$scratch/modules/$module.swiftmodule" -o "$scratch/modules/lib$module.a" \
    "$repo/scripts/swift_on_linux/$module.swift"
done
flags=(-swift-version 6 -I "$scratch/modules")

if [ "${1:-}" = "--fast" ]; then
  echo "== check the types of the client and the models"
  "$swiftc" -typecheck "${flags[@]}" "${client[@]}"
  exit 0
fi

echo "== build the client smoke test"
"$swiftc" "${flags[@]}" -L "$scratch/modules" "${client[@]}" "$repo/macos/HarnessSmokeTest.swift" \
  "${modules[@]/#/-l}" -o "$scratch/smoke"

echo "== run it"
lsh="${LSH_BIN:-$repo/target/debug/lsh}"
[ -x "$lsh" ] || {
  echo "no lsh at $lsh: run cargo build -p harness-cli --locked, or set LSH_BIN" >&2
  exit 2
}
# What the test reads of the packaged app: lsh and the sample part.
app="$scratch/Lightspeed Harness.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$scratch/work"
cp "$lsh" "$app/Contents/MacOS/lsh"
cp "$repo/crates/harness-geometry/tests/fixtures/plate_with_hole.step" "$app/Contents/Resources/"
"$scratch/smoke" "$app" "$scratch/work" "$repo/crates/harness-geometry/tests/fixtures/block.stl" \
  "$repo/crates/harness-cli/tests/fixtures"
