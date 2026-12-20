#!/usr/bin/env bash
# Build FolderNote.app for macOS 14+ on Apple Silicon, Intel, or universal.
#
# Usage:
#   ./build_macos_app.sh                 # universal (x86_64 + arm64) -> dist/FolderNote.app
#   ./build_macos_app.sh x64|arm64|universal
#
# Environment:
#   CODESIGN_IDENTITY  codesign identity (default "-" = ad-hoc)
#   SKIP_SWIFT=1       reuse prebuilt FinderSyncExt slices under build/swift
#
# Output: dist/macos-<variant>/FolderNote.app (universal also copied to dist/FolderNote.app)
set -euo pipefail

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "ERROR: build_macos_app.sh must be run on macOS." >&2
  exit 1
fi

VARIANT="${1:-universal}"
case "$VARIANT" in
  x64) TRIPLES=("x86_64-apple-darwin") ;;
  arm64) TRIPLES=("aarch64-apple-darwin") ;;
  universal) TRIPLES=("x86_64-apple-darwin" "aarch64-apple-darwin") ;;
  *) echo "ERROR: variant must be x64, arm64 or universal" >&2; exit 1 ;;
esac

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$REPO_ROOT"
IDENTITY="${CODESIGN_IDENTITY:--}"
MIN_MACOS="14.0"
BUILD_DIR="$REPO_ROOT/build/macos"
SWIFT_DIR="$REPO_ROOT/build/swift"
mkdir -p "$BUILD_DIR" "$SWIFT_DIR"

SDK_PATH="$(xcrun --sdk macosx --show-sdk-path)"

for triple in "${TRIPLES[@]}"; do
  arch="${triple%%-*}"
  echo "==> [$arch] Building Rust workspace binaries (fn-agent, fnote)"
  cargo build --release --target "$triple" -p fn-agent -p fn-cli --bin fn-agent --bin fnote

  echo "==> [$arch] Building Tauri UI binary"
  cargo build --release --manifest-path fn-ui/src-tauri/Cargo.toml --target "$triple" --bin FolderNote

  if [[ "${SKIP_SWIFT:-0}" != "1" || ! -f "$SWIFT_DIR/FinderSyncExt-$arch" ]]; then
    echo "==> [$arch] Compiling FinderSyncExt.appex"
    swiftc \
      -target "${arch}-apple-macosx${MIN_MACOS}" \
      -sdk "$SDK_PATH" \
      -module-name FinderSyncExt \
      -parse-as-library \
      -Xlinker -e -Xlinker _NSExtensionMain \
      -framework FinderSync \
      -framework Cocoa \
      -o "$SWIFT_DIR/FinderSyncExt-$arch" \
      mac/FinderSyncExt/FinderSync.swift
  fi
done

AGENT_SLICES=(); FNOTE_SLICES=(); UI_SLICES=(); EXT_SLICES=()
for triple in "${TRIPLES[@]}"; do
  arch="${triple%%-*}"
  AGENT_SLICES+=("target/$triple/release/fn-agent")
  FNOTE_SLICES+=("target/$triple/release/fnote")
  UI_SLICES+=("fn-ui/src-tauri/target/$triple/release/FolderNote")
  EXT_SLICES+=("$SWIFT_DIR/FinderSyncExt-$arch")
done

lipo_one() {
  local out="$1"; shift
  if [[ "$#" -eq 1 ]]; then
    cp "$1" "$out"
  else
    lipo -create "$@" -output "$out"
  fi
}

echo "==> Assembling universal/arch slices with lipo"
lipo_one "$BUILD_DIR/fn-agent" "${AGENT_SLICES[@]}"
lipo_one "$BUILD_DIR/fnote" "${FNOTE_SLICES[@]}"
lipo_one "$BUILD_DIR/FolderNote" "${UI_SLICES[@]}"
lipo_one "$BUILD_DIR/FinderSyncExt" "${EXT_SLICES[@]}"

APP_ROOT="$REPO_ROOT/dist/macos-$VARIANT"
APP_DIR="$APP_ROOT/FolderNote.app"
APPEX_DIR="$APP_DIR/Contents/PlugIns/FinderSyncExt.appex"
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources" "$APPEX_DIR/Contents/MacOS"

cp mac/Info.plist "$APP_DIR/Contents/Info.plist"
cp fn-ui/src-tauri/icons/icon.icns "$APP_DIR/Contents/Resources/Icon.icns"
cp "$BUILD_DIR/fn-agent" "$APP_DIR/Contents/MacOS/fn-agent"
cp "$BUILD_DIR/fnote" "$APP_DIR/Contents/MacOS/fnote"
cp "$BUILD_DIR/FolderNote" "$APP_DIR/Contents/MacOS/FolderNote"
cp "$BUILD_DIR/FinderSyncExt" "$APPEX_DIR/Contents/MacOS/FinderSyncExt"
sed 's/\$(PRODUCT_MODULE_NAME)/FinderSyncExt/g' \
  mac/FinderSyncExt/Info.plist > "$APPEX_DIR/Contents/Info.plist"
chmod +x "$APP_DIR/Contents/MacOS/FolderNote" "$APP_DIR/Contents/MacOS/fn-agent" \
  "$APP_DIR/Contents/MacOS/fnote" "$APPEX_DIR/Contents/MacOS/FinderSyncExt"

# Each variant gets its own Info.plist; the extension reads its bundle ID from
# the containing app. Universal builds are verified to contain both slices.
if [[ "$VARIANT" == "universal" ]]; then
  for bin in "$APP_DIR/Contents/MacOS/FolderNote" "$APP_DIR/Contents/MacOS/fn-agent" \
             "$APP_DIR/Contents/MacOS/fnote" "$APPEX_DIR/Contents/MacOS/FinderSyncExt"; do
    lipo "$bin" -verify_arch x86_64 arm64 || { echo "ERROR: $bin is not universal" >&2; exit 1; }
  done
fi

echo "==> Code-signing inside-out with identity: $IDENTITY"
for helper in fn-agent fnote; do
  codesign --force --options runtime \
    -i "com.foldernote.app.$helper" \
    -r="designated => identifier \"com.foldernote.app.$helper\"" \
    --sign "$IDENTITY" "$APP_DIR/Contents/MacOS/$helper"
done
codesign --force --options runtime \
  --entitlements mac/FinderSyncExt/FinderSyncExt.entitlements \
  -r="designated => identifier \"com.foldernote.app.FinderSyncExt\"" \
  --sign "$IDENTITY" "$APPEX_DIR"
codesign --force --options runtime \
  --entitlements mac/FolderNote.entitlements \
  -r="designated => identifier \"com.foldernote.app\"" \
  --sign "$IDENTITY" "$APP_DIR"
codesign --verify --deep --strict --verbose=2 "$APP_DIR"

if [[ "$VARIANT" == "universal" ]]; then
  rm -rf "$REPO_ROOT/dist/FolderNote.app"
  ditto "$APP_DIR" "$REPO_ROOT/dist/FolderNote.app"
fi
echo "Built: $APP_DIR"
echo "Note: pass CODESIGN_IDENTITY='Developer ID Application: … (TEAMID)' for notarizable builds."
