#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
if [[ $(uname -s) != Linux || $(uname -m) != x86_64 || $# != 2 ]]; then
  echo "Usage on Linux x86_64: bash scripts/package-gpui-linux.sh <binary-directory> <appimagetool>" >&2
  exit 1
fi
bin=$(realpath "$1")
tool=$(realpath "$2")
version=$(node -p "require('./package.json').version")
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[a-zA-Z0-9.]+)?$ ]]
for executable in emc2-gpui-prototype emc2-mail-service; do
  readelf -h "$bin/$executable" | grep -E 'Machine:.*(X86-64|x86-64)' > /dev/null
done

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
appdir="$work/Emc2.AppDir"
install -d "$appdir/usr/bin" release
install -m 755 "$bin/emc2-gpui-prototype" "$bin/emc2-mail-service" "$appdir/usr/bin/"
install -m 755 desktop/gpui-prototype/linux/AppRun "$appdir/AppRun"
install -m 644 desktop/gpui-prototype/linux/emc2.desktop "$appdir/emc2.desktop"
install -m 644 build/icon.png "$appdir/emc2.png"
ln -s emc2.png "$appdir/.DirIcon"
# Reuse the pinned tool's x86_64 AppImage runtime; do not download a moving runtime.
head -c "$("$tool" --appimage-offset)" "$tool" > "$work/runtime"
output="release/Emc2-${version}-linux-x86_64.AppImage"
APPIMAGE_EXTRACT_AND_RUN=1 ARCH=x86_64 "$tool" --no-appstream \
  --runtime-file "$work/runtime" "$appdir" "$work/Emc2.AppImage"
mv "$work/Emc2.AppImage" "$output"
echo "Packaged $output"
