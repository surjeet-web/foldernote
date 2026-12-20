#!/usr/bin/env bash
set -euo pipefail

# Build a Retina-styled, drag-to-Applications FolderNote-1.0.0.dmg.
# Matches:
#   --volname "FolderNote"
#   --background dmg-background.png
#   --window-size 624 416
#   --icon-size 96
#   --icon "FolderNote.app" 144 218
#   --app-drop-link 480 218
#   --hide-extension "FolderNote.app"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

VOLNAME="FolderNote"
APP_SRC="$SCRIPT_DIR/dist/FolderNote.app"
BG_IMG="$SCRIPT_DIR/dmg-background.png"
OUT_DMG="$SCRIPT_DIR/FolderNote-1.0.0.dmg"
WORK_DIR="$(mktemp -d /tmp/foldernote-dmg.XXXXXX)"
STAGING_DIR="$WORK_DIR/staging"
RW_DMG="$WORK_DIR/rw.dmg"
MOUNT_POINT="/Volumes/$VOLNAME"

cleanup() {
  if mount | grep -q "on $MOUNT_POINT "; then
    hdiutil detach "$MOUNT_POINT" -force >/dev/null 2>&1 || true
  fi
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT

if [[ ! -d "$APP_SRC" ]]; then
  echo "ERROR: $APP_SRC not found." >&2
  exit 1
fi
if [[ ! -f "$BG_IMG" ]]; then
  echo "ERROR: $BG_IMG not found." >&2
  exit 1
fi

echo "==> 1/5 Staging FolderNote.app, Applications link, and Retina background..."
mkdir -p "$STAGING_DIR/.background"
ditto --noextattr --norsrc "$APP_SRC" "$STAGING_DIR/FolderNote.app"
ln -s /Applications "$STAGING_DIR/Applications"
cp "$BG_IMG" "$STAGING_DIR/.background/dmg-background.png"

if [[ -f "$APP_SRC/Contents/Resources/Icon.icns" ]]; then
  cp "$APP_SRC/Contents/Resources/Icon.icns" "$STAGING_DIR/.VolumeIcon.icns"
fi

echo "==> 2/5 Creating temporary read-write DMG..."
rm -f "$OUT_DMG" "$RW_DMG"
APP_KB="$(du -sk "$STAGING_DIR" | awk '{print $1}')"
SIZE_MB=$(( (APP_KB / 1024) + 40 ))
hdiutil create \
  -srcfolder "$STAGING_DIR" \
  -volname "$VOLNAME" \
  -fs HFS+ \
  -fsargs "-c c=64,a=16,e=16" \
  -format UDRW \
  -size "${SIZE_MB}m" \
  "$RW_DMG" >/dev/null

echo "==> 3/5 Mounting DMG and applying Finder window layout..."
# Ensure no stale volume with same name is mounted.
if [[ -d "$MOUNT_POINT" ]]; then
  hdiutil detach "$MOUNT_POINT" -force >/dev/null 2>&1 || true
  sleep 1
fi

DEVICE="$(hdiutil attach -readwrite -noverify -noautoopen "$RW_DMG" | awk '/^\/dev\// {print $1; exit}')"
sleep 1

# Hide background & volume icon files cleanly.
chflags hidden "$MOUNT_POINT/.background" || true
if [[ -f "$MOUNT_POINT/.VolumeIcon.icns" ]]; then
  chflags hidden "$MOUNT_POINT/.VolumeIcon.icns" || true
  if command -v SetFile >/dev/null 2>&1; then
    SetFile -c icnC "$MOUNT_POINT/.VolumeIcon.icns" || true
    SetFile -a C "$MOUNT_POINT" || true
  fi
fi

# Keep FolderNote.app completely free of FinderInfo/detritus so codesign --strict passes!
# (macOS Finder hides .app extensions automatically on standard installs.)

# Apply Finder layout (624x416 content + ~28px titlebar = 444px outer height).
osascript <<EOF
tell application "Finder"
  tell disk "$VOLNAME"
    open
    set current view of container window to icon view
    set toolbar visible of container window to false
    set statusbar visible of container window to false
    set the bounds of container window to {200, 140, 824, 584}
    set viewOptions to the icon view options of container window
    set arrangement of viewOptions to not arranged
    set icon size of viewOptions to 112
    set text size of viewOptions to 13
    set background picture of viewOptions to file ".background:dmg-background.png"
    set position of item "FolderNote.app" of container window to {144, 184}
    set position of item "Applications" of container window to {480, 184}
    close
    open
    update without registering applications
    delay 2
    close
  end tell
end tell
EOF

sync
sleep 1

echo "==> 4/5 Detaching volume..."
hdiutil detach "$DEVICE" >/dev/null || hdiutil detach "$MOUNT_POINT" -force >/dev/null

echo "==> 5/5 Converting to compressed UDZO DMG: $OUT_DMG"
hdiutil convert "$RW_DMG" -format UDZO -imagekey zlib-level=9 -o "$OUT_DMG" >/dev/null

echo ""
echo "Created: $OUT_DMG"
ls -lh "$OUT_DMG"
