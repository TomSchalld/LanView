#!/bin/sh
# assets/icon-1024.png -> assets/AppIcon.icns (macOS built-in sips + iconutil only)
set -eu
cd "$(dirname "$0")/.."
set_dir=$(mktemp -d)/AppIcon.iconset
mkdir -p "$set_dir"
for s in 16 32 128 256 512; do
  sips -z $s $s assets/icon-1024.png --out "$set_dir/icon_${s}x${s}.png" >/dev/null
  d=$((s*2))
  sips -z $d $d assets/icon-1024.png --out "$set_dir/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$set_dir" -o assets/AppIcon.icns
echo "wrote assets/AppIcon.icns"
