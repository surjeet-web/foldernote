#!/usr/bin/env bash
# Package a built FolderNote.app into a compressed drag-to-Applications DMG.
# Usage: scripts/make_dmg.sh <path/to/FolderNote.app> <output.dmg>
set -euo pipefail

APP_SRC="${1:?usage: make_dmg.sh <FolderNote.app> <out.dmg>}"
OUT_DMG="${2:?usage: make_dmg.sh <FolderNote.app> <out.dmg>}"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BG_IMG="$REPO_ROOT/dmg-background.png"

[[ -d "$APP_SRC" ]] || { echo "ERROR: $APP_SRC not found" >&2; exit 1; }
mkdir -p "$(dirname "$OUT_DMG")"

VOLNAME="FolderNote"
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/foldernote-dmg.XXXXXX")"
STAGING_DIR="$WORK_DIR/staging"
RW_DMG="$WORK_DIR/rw.dmg"
MOUNT_POINT="/Volumes/$VOLNAME"
DEVICE=""

cleanup() {
  if [[ -n "$DEVICE" ]] || mount | grep -q "on $MOUNT_POINT "; then
    hdiutil detach "$MOUNT_POINT" -force >/dev/null 2>&1 || true
  fi
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT

mkdir -p "$STAGING_DIR"
ditto --noextattr --norsrc "$APP_SRC" "$STAGING_DIR/FolderNote.app"
ln -s /Applications "$STAGING_DIR/Applications"
if [[ -f "$BG_IMG" ]]; then
  mkdir -p "$STAGING_DIR/.background"
  cp "$BG_IMG" "$STAGING_DIR/.background/dmg-background.png"
fi
if [[ -f "$APP_SRC/Contents/Resources/Icon.icns" ]]; then
  cp "$APP_SRC/Contents/Resources/Icon.icns" "$STAGING_DIR/.VolumeIcon.icns"
fi

rm -f "$RW_DMG" "$OUT_DMG"
APP_KB="$(du -sk "$STAGING_DIR" | awk '{print $1}')"
SIZE_MB=$(( APP_KB / 1024 + 48 ))
hdiutil create -srcfolder "$STAGING_DIR" -volname "$VOLNAME" -fs HFS+ \
  -fsargs "-c c=64,a=16,e=16" -format UDRW -size "${SIZE_MB}m" "$RW_DMG" >/dev/null

if [[ -d "$MOUNT_POINT" ]]; then
  hdiutil detach "$MOUNT_POINT" -force >/dev/null 2>&1 || true
  sleep 1
fi
DEVICE="$(hdiutil attach -readwrite -noverify -noautoopen "$RW_DMG" | awk '/^\/dev\// {print $1; exit}')"
sleep 1

if [[ -d "$MOUNT_POINT/.background" ]]; then
  chflags hidden "$MOUNT_POINT/.background" || true
  # Finder layout is best-effort: headless CI sessions may not script Finder.
  osascript <<OSA >/dev/null 2>&1 || true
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
OSA
fi
sync
sleep 1
hdiutil detach "$DEVICE" >/dev/null || hdiutil detach "$MOUNT_POINT" -force >/dev/null
DEVICE=""
hdiutil convert "$RW_DMG" -format UDZO -imagekey zlib-level=9 -o "$OUT_DMG" >/dev/null
echo "Created: $OUT_DMG ($(du -h "$OUT_DMG" | awk '{print $1}'))"
