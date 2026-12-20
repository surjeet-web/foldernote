#!/usr/bin/env bash
set -euo pipefail

# Build, bundle, and sign FolderNote.app + FinderSyncExt.appex on macOS.
# Works WITHOUT `cargo-tauri` and WITHOUT an Xcode project (uses cargo + swiftc + codesign).
#
# Usage:
#   ./build_macos_app.sh
#   CODESIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)" ./build_macos_app.sh

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "ERROR: build_macos_app.sh must be run on macOS." >&2
  exit 1
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

IDENTITY="${CODESIGN_IDENTITY:--}"
APP_DIR="$SCRIPT_DIR/dist/FolderNote.app"
APPEX_DIR="$APP_DIR/Contents/PlugIns/FinderSyncExt.appex"

echo "==> 1/5 Building core Rust workspace binaries (fn-agent, fnote)..."
cargo build --workspace --release

echo "==> 2/5 Building Tauri 2 UI binary (no cargo-tauri required)..."
cargo build --release --manifest-path fn-ui/src-tauri/Cargo.toml

echo "==> 3/5 Compiling FinderSyncExt.appex with swiftc..."
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"
mkdir -p "$APPEX_DIR/Contents/MacOS"

SDK_PATH="$(xcrun --sdk macosx --show-sdk-path)"
ARCH="$(uname -m)"
swiftc \
  -target "${ARCH}-apple-macosx13.0" \
  -sdk "$SDK_PATH" \
  -module-name FinderSyncExt \
  -parse-as-library \
  -Xlinker -e -Xlinker _NSExtensionMain \
  -framework FinderSync \
  -framework Cocoa \
  -o "$APPEX_DIR/Contents/MacOS/FinderSyncExt" \
  mac/FinderSyncExt/FinderSync.swift

echo "==> 4/5 Assembling FolderNote.app bundle..."
cp mac/Info.plist "$APP_DIR/Contents/Info.plist"
cp fn-ui/src-tauri/icons/icon.icns "$APP_DIR/Contents/Resources/Icon.icns"
cp target/release/fn-agent "$APP_DIR/Contents/MacOS/fn-agent"
cp target/release/fnote "$APP_DIR/Contents/MacOS/fnote"
cp fn-ui/src-tauri/target/release/FolderNote "$APP_DIR/Contents/MacOS/FolderNote"

# Resolve $(PRODUCT_MODULE_NAME) inside the extension Info.plist
sed 's/\$(PRODUCT_MODULE_NAME)/FinderSyncExt/g' \
  mac/FinderSyncExt/Info.plist > "$APPEX_DIR/Contents/Info.plist"

chmod +x \
  "$APP_DIR/Contents/MacOS/FolderNote" \
  "$APP_DIR/Contents/MacOS/fn-agent" \
  "$APP_DIR/Contents/MacOS/fnote" \
  "$APPEX_DIR/Contents/MacOS/FinderSyncExt"

echo "==> 5/5 Code-signing inside-out with identity: $IDENTITY"
# Ad-hoc signatures default to a cdhash-only designated requirement, which changes
# on every rebuild and makes macOS TCC (Accessibility, etc.) reject the stored
# permission ("Failed to match existing code requirement"). Pin a stable
# identifier-based requirement so grants survive rebuilds and reinstalls.
for helper in fn-agent fnote; do
  codesign --force --options runtime \
    -i "com.foldernote.app.$helper" \
    -r="designated => identifier \"com.foldernote.app.$helper\"" \
    --sign "$IDENTITY" "$APP_DIR/Contents/MacOS/$helper"
done

codesign --force --options runtime \
  --entitlements mac/FinderSyncExt/FinderSyncExt.entitlements \
  -r="designated => identifier \"com.foldernote.app.FinderSyncExt\"" \
  --sign "$IDENTITY" \
  "$APPEX_DIR"

codesign --force --options runtime \
  --entitlements mac/FolderNote.entitlements \
  -r="designated => identifier \"com.foldernote.app\"" \
  --sign "$IDENTITY" \
  "$APP_DIR"

codesign --verify --deep --strict --verbose=2 "$APP_DIR"

echo ""
echo "Built and signed: $APP_DIR"
echo "Note: For App Group sharing (group.com.foldernote.shared) on Gatekeeper/distribution builds,"
echo "      pass a real Developer ID certificate via CODESIGN_IDENTITY and an embedded provisioning profile."
