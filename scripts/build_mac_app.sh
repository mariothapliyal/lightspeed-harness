#!/bin/bash
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
if [[ "$(uname -s)" != Darwin || "$(uname -m)" != arm64 ]]; then
    echo "Build this package on an Apple silicon Mac." >&2
    exit 1
fi

export MACOSX_DEPLOYMENT_TARGET=13.0
version=0.68.0
web="solidcraft-web-$version"
cli="solidcraft-cli-$version-macos-aarch64"
cache="$repo/target/solidcraft-$version"
mkdir -p "$cache"

fetch_pinned() {
    local name="$1" hash="$2" file="$cache/$1.zip" download
    if [[ ! -f "$file" ]]; then
        download="$(mktemp "$cache/$name.XXXXXX")"
        if ! curl --fail --silent --show-error --location \
            "https://github.com/tangency-labs/solidcraft/releases/download/v$version/$name.zip" -o "$download" ||
            ! printf '%s  %s\n' "$hash" "$download" | shasum -a 256 -c; then
            rm -f "$download"
            return 1
        fi
        mv "$download" "$file"
    else
        printf '%s  %s\n' "$hash" "$file" | shasum -a 256 -c
    fi
}

fetch_pinned "$web" 4e26450dbf7bd565e1c54c09cfb153b0c1f7db1e071248c60e2f1d66ead033aa
fetch_pinned "$cli" 602c8619918b3b72e3aa7ec4f954a66225a05166e083313bd70944c2b0e92a3c

cargo build --manifest-path "$repo/Cargo.toml" --target-dir "$repo/target" \
    --locked --release -p harness-cli --target aarch64-apple-darwin

mkdir -p "$repo/dist"
staging="$(mktemp -d "$repo/target/mac-app.XXXXXX")"
trap 'rm -rf "$staging"' EXIT
app="$staging/Lightspeed Harness.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$repo/macos/Info.plist" "$app/Contents/Info.plist"
update_public_key=""
if [[ -n "${LIGHTSPEED_UPDATE_SIGNING_KEY:-}" ]]; then
    update_public_key="$(xcrun swift "$repo/scripts/sign_mac_update.swift" public-key)"
fi
if [[ "${GITHUB_REF_TYPE:-}" == tag ]]; then
    if [[ ! "${GITHUB_REF_NAME:-}" =~ ^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]; then
        echo "Tag a Lightspeed Mac release as vMAJOR.MINOR.PATCH." >&2
        exit 1
    fi
    if [[ -z "$update_public_key" ]]; then
        echo "Set LIGHTSPEED_UPDATE_SIGNING_KEY (base64 32-byte Ed25519 private key) for tagged releases." >&2
        exit 1
    fi
    release_version="${GITHUB_REF_NAME#v}"
    /usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $release_version" \
        -c "Set :CFBundleVersion $release_version" \
        -c "Add :LightspeedReleaseBuild bool true" \
        -c "Add :LightspeedUpdatePublicKey string $update_public_key" "$app/Contents/Info.plist"
fi
cp "$repo/target/aarch64-apple-darwin/release/lsh" "$app/Contents/MacOS/lsh"
cp "$repo/crates/harness-geometry/tests/fixtures/plate_with_hole.step" "$app/Contents/Resources/"
cp "$repo/crates/harness-geometry/tests/fixtures/l_bracket.step" "$app/Contents/Resources/"
unzip -q "$cache/$web.zip" -d "$staging"
unzip -q "$cache/$cli.zip" -d "$staging"
mv "$staging/$web" "$app/Contents/Resources/DesignEditor"
mv "$staging/$cli" "$app/Contents/Resources/DesignWorker"
cp "$repo/python/workers/solidcraft_worker.py" "$app/Contents/Resources/DesignWorker/"
printf '%s  %s\n' 32423c586c61f6175922da59cd50da5adc6e9e8264a887c6059d44748143ecdf \
    "$app/Contents/Resources/DesignWorker/solidcraft-cli" | shasum -a 256 -c

xcrun swiftc -O -swift-version 6 -target arm64-apple-macosx13.0 -parse-as-library \
    "$repo/macos/Harness.swift" "$repo/macos/HarnessModels.swift" "$repo"/macos/App/*.swift \
    -o "$app/Contents/MacOS/LightspeedHarness"

codesign_identity="${CODESIGN_IDENTITY:--}"
codesign --force --sign "$codesign_identity" "$app/Contents/MacOS/lsh"
codesign --force --sign "$codesign_identity" "$app"
codesign --verify --deep --strict "$app"
ditto -c -k --keepParent "$app" "$staging/Lightspeed-Harness.zip"
if [[ -n "$update_public_key" ]]; then
    xcrun swift "$repo/scripts/sign_mac_update.swift" sign \
        "$staging/Lightspeed-Harness.zip" "$staging/Lightspeed-Harness.zip.sig"
    xcrun swift "$repo/scripts/sign_mac_update.swift" verify \
        "$staging/Lightspeed-Harness.zip" "$staging/Lightspeed-Harness.zip.sig" "$update_public_key"
    mv "$staging/Lightspeed-Harness.zip.sig" "$repo/dist/Lightspeed-Harness.zip.sig"
else
    rm -f "$repo/dist/Lightspeed-Harness.zip.sig"
fi
mv "$staging/Lightspeed-Harness.zip" "$repo/dist/Lightspeed-Harness.zip"
printf 'Built %s\n' "$repo/dist/Lightspeed-Harness.zip"
