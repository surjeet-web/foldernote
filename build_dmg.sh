#!/usr/bin/env bash
# Build all three macOS DMGs from source:
#   release/FolderNote-macos-x64.dmg
#   release/FolderNote-macos-arm64.dmg
#   release/FolderNote-macos-universal.dmg
#
# Usage: ./build_dmg.sh [x64|arm64|universal|all]
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"

WANT="${1:-all}"
case "$WANT" in
  all) VARIANTS=(x64 arm64 universal) ;;
  x64|arm64|universal) VARIANTS=("$WANT") ;;
  *) echo "usage: $0 [x64|arm64|universal|all]" >&2; exit 1 ;;
esac

mkdir -p release
for v in "${VARIANTS[@]}"; do
  ./build_macos_app.sh "$v"
  ./scripts/make_dmg.sh "dist/macos-$v/FolderNote.app" "release/FolderNote-macos-$v.dmg"
done
echo "DMGs written to release/"
