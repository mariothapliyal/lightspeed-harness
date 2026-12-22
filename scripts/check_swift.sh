#!/usr/bin/env bash
# Checks the Mac app's Swift on Linux, in about four minutes and without a Mac:
#
#   bash scripts/check_swift.sh           parse every file; check the app's screens and the app's own test up
#                                         to the compiler's data-race checks; build and run the client smoke test
#   bash scripts/check_swift.sh --fast    parse every file; check the types of all of it
#
# It needs swiftc 6 on the PATH (or SWIFTC set to it), and openssl to run the smoke test. Apple's modules
# are stood in for by scripts/swift_on_linux/, which is never part of the app. The ones in its apple/ folder
# hold declarations only: scripts/swift_on_linux/apple/README.md says what a pass here proves, what only the
# Mac app workflow proves, and how to add a declaration that is missing.
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
swiftc="${SWIFTC:-swiftc}"
command -v "$swiftc" >/dev/null || {
  echo "no swiftc: install Swift 6 for Linux (https://www.swift.org/install/linux/), or set SWIFTC" >&2
  exit 2
}
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
stand_ins="$repo/scripts/swift_on_linux"
modules=(CryptoKit Darwin CoreGraphics UniformTypeIdentifiers)
client=("$repo/macos/Harness.swift" "$repo/macos/HarnessModels.swift")
app=("$repo"/macos/App/*.swift)
tests=("$repo/macos/HarnessSmokeTest.swift" "$repo/macos/HarnessAppTest.swift")
fast=0
[ "${1:-}" = "--fast" ] && fast=1

echo "== parse every Swift file"
"$swiftc" -frontend -parse -swift-version 6 -D HARNESS_SMOKE_TEST "$repo"/macos/*.swift "${app[@]}"

echo "== check the app's screens and their test against stand-ins for Apple's modules"
# Each module is built after the ones it imports.
apple=(CoreGraphics Darwin UniformTypeIdentifiers LocalAuthentication Security CryptoKit AppKit SwiftUI Charts WebKit)
# Modules that Swift for Linux has itself.
ours=(Foundation Dispatch)
missing=0
for module in $(sed -nE 's/^(@preconcurrency )?import ([A-Za-z]+).*/\2/p' "${client[@]}" "${app[@]}" "${tests[@]}" | sort -u); do
  case " ${apple[*]} ${ours[*]} " in
    *" $module "*) ;;
    *)
      echo "macos/ imports $module, which has no stand-in: add it to scripts/swift_on_linux/apple/ and to the list in $0" >&2
      missing=1
      ;;
  esac
done
[ "$missing" = 0 ] || exit 1
mkdir "$scratch/apple"
for module in "${apple[@]}"; do
  sources=()
  for file in "$stand_ins/$module.swift" "$stand_ins/apple/$module.swift" "$stand_ins/apple/$module"/*.swift; do
    [ -f "$file" ] && sources+=("$file")
  done
  "$swiftc" -emit-module -parse-as-library -swift-version 6 -module-name "$module" -I "$scratch/apple" \
    -emit-module-path "$scratch/apple/$module.swiftmodule" "${sources[@]}"
done
check_app() {
  "$swiftc" -frontend -swift-version 6 -suppress-warnings -I "$scratch/apple" -module-name LightspeedHarness "$@" \
    "${client[@]}" "${app[@]}"
}
app_does_not_compile() {
  cat >&2 <<'NOTE'

The app does not compile against the stand-ins for Apple's modules. If an error above is about the app's own
code, it stops the app on a Mac too: mend it there. If it says that one of Apple's names cannot be found, has no
such member or takes other arguments, the stand-in for it is missing: add it to scripts/swift_on_linux/apple/, as
Apple's documentation gives it (README.md there says how).
NOTE
  exit 1
}
if [ "$fast" = 1 ]; then
  check_app -typecheck -D HARNESS_SMOKE_TEST "${tests[@]}" || app_does_not_compile
  exit 0
fi
# The app as it ships, without the test's files. Then with them, past the types to the compiler's checks for
# data races and for values used before they are set.
check_app -typecheck -parse-as-library || app_does_not_compile
check_app -emit-sil -o /dev/null -D HARNESS_SMOKE_TEST "${tests[@]}" || app_does_not_compile


echo "== build the client smoke test"
mkdir "$scratch/modules"
for module in "${modules[@]}"; do
  "$swiftc" -emit-library -static -emit-module -parse-as-library -module-name "$module" \
    -emit-module-path "$scratch/modules/$module.swiftmodule" -o "$scratch/modules/lib$module.a" \
    "$stand_ins/$module.swift"
done
"$swiftc" -swift-version 6 -I "$scratch/modules" -L "$scratch/modules" "${client[@]}" "$repo/macos/HarnessSmokeTest.swift" \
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
