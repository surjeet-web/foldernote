#!/usr/bin/env bash
set -euo pipefail

# Build, install to /Applications, register the Finder extension, and create a
# drag-to-Applications DMG installer.
#
# Usage:
#   ./install_macos_app.sh
#   CODESIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)" ./install_macos_app.sh

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "ERROR: install_macos_app.sh must be run on macOS." >&2
  exit 1
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

echo "==> Building FolderNote.app..."
./build_macos_app.sh

APP_SRC="$SCRIPT_DIR/dist/FolderNote.app"
APP_DST="/Applications/FolderNote.app"
DMG_PATH="$SCRIPT_DIR/dist/FolderNote-1.0.0.dmg"

echo "==> Stopping any running FolderNote / agent / Finder extension..."
pkill -f 'FolderNote.app/Contents/MacOS/FolderNote' 2>/dev/null || true
pkill -f 'FolderNote.app/Contents/MacOS/fn-agent' 2>/dev/null || true
pkill -f 'FinderSyncExt.appex/Contents/MacOS/FinderSyncExt' 2>/dev/null || true
sleep 1

echo "==> Installing to $APP_DST..."
rm -rf "$APP_DST"
ditto "$APP_SRC" "$APP_DST"

echo "==> Registering Finder extension from /Applications..."
pluginkit -r "$SCRIPT_DIR/dist/FolderNote.app/Contents/PlugIns/FinderSyncExt.appex" >/dev/null 2>&1 || true
pluginkit -r "$APP_DST/Contents/PlugIns/FinderSyncExt.appex" >/dev/null 2>&1 || true
pluginkit -a "$APP_DST/Contents/PlugIns/FinderSyncExt.appex" >/dev/null 2>&1 || true
pluginkit -e use -i com.foldernote.app.FinderSyncExt >/dev/null 2>&1 || true

codesign --verify --deep --strict "$APP_DST" >/dev/null
echo "  [OK] Installed and code-signature verified: $APP_DST"

echo "==> Building drag-to-Applications DMG..."
STAGING="$(mktemp -d)"
trap 'rm -rf "$STAGING"' EXIT
ditto "$APP_SRC" "$STAGING/FolderNote.app"
ln -s /Applications "$STAGING/Applications"
rm -f "$DMG_PATH"
hdiutil create -volname "FolderNote" -srcfolder "$STAGING" -ov -format UDZO "$DMG_PATH" >/dev/null
hdiutil verify "$DMG_PATH" >/dev/null
echo "  [OK] Installer DMG: $DMG_PATH"

echo "==> Launching installed FolderNote..."
open "$APP_DST"

echo ""
echo "Installed. You can also reinstall any time by opening:"
echo "  $DMG_PATH"
echo "and dragging FolderNote into Applications."
echo ""
echo "Note: this local build is ad-hoc signed. To distribute to other Macs, rebuild with a"
echo "Developer ID certificate via CODESIGN_IDENTITY and notarize it with notarytool."
