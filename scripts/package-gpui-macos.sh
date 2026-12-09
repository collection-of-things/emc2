#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
case "${1:-}" in
  aarch64-apple-darwin) arch=arm64 ;;
  x86_64-apple-darwin) arch=x64 ;;
  *) echo "Usage: bash scripts/package-gpui-macos.sh <aarch64-apple-darwin|x86_64-apple-darwin>" >&2; exit 2 ;;
esac
target="$1"
version="$(node -p 'require("./package.json").version')"
release="$root/release"
gpui="$root/desktop/gpui-prototype"
service="$root/server-rs"
shipped_arch=arm64
if [[ "$arch" == x64 ]]; then shipped_arch=x86_64; fi

cargo build --manifest-path "$gpui/Cargo.toml" --target-dir "$gpui/target" --target "$target" --release --locked --bin emc2-gpui-prototype
cargo build --manifest-path "$service/Cargo.toml" --target-dir "$service/target" --target "$target" --release --locked --bin emc2-mail-service

mkdir -p "$release"
stage="$(mktemp -d "$release/.gpui-macos.XXXXXXXX")"
trap 'rm -rf "$stage"' EXIT
source="$stage/image"
app="$source/Emc².app"
bin="$app/Contents/MacOS"
resources="$app/Contents/Resources"
mkdir -p "$bin" "$resources"
install -m 755 "$gpui/target/$target/release/emc2-gpui-prototype" "$bin/Emc2"
install -m 755 "$service/target/$target/release/emc2-mail-service" "$bin/emc2-mail-service"
cp "$root/build/icon.icns" "$resources/icon.icns"
cp "$gpui/Info.plist" "$app/Contents/Info.plist"
plutil -replace CFBundleShortVersionString -string "${version%%-*}" "$app/Contents/Info.plist"
plutil -replace CFBundleVersion -string "${version%%-*}" "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
lipo "$bin/Emc2" -verify_arch "$shipped_arch"
lipo "$bin/emc2-mail-service" -verify_arch "$shipped_arch"
codesign --force --sign - "$bin/emc2-mail-service"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"

# Apple silicon runs the x64 startup check under Rosetta; releases require it.
if [[ "$(uname -m)" == "$shipped_arch" ]] || arch "-$shipped_arch" /usr/bin/true 2>/dev/null; then
  "$bin/Emc2" --check-startup "$stage/synthetic-profile"
elif [[ "${EMC2_REQUIRE_STARTUP_CHECK:-}" == 1 ]]; then
  echo "This Mac cannot run $shipped_arch binaries; install Rosetta to run the required startup check." >&2
  exit 1
else
  echo "Skipping startup check: this Mac cannot run $shipped_arch binaries." >&2
fi

ln -s /Applications "$source/Applications"
dmg="Emc2-$version-mac-$arch-gpui.dmg"
for attempt in 1 2 3; do
  if hdiutil create -ov -format UDZO -volname "Emc²" -srcfolder "$source" "$stage/$dmg"; then
    hdiutil verify "$stage/$dmg"
    mv -f "$stage/$dmg" "$release/$dmg"
    echo "PASS: packaged release/$dmg"
    exit 0
  fi
  echo "hdiutil DMG attempt $attempt failed" >&2
  if [[ "$attempt" != 3 ]]; then sleep "$((attempt * 5))"; fi
done
exit 1
