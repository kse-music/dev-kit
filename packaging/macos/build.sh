#!/usr/bin/env bash
set -euo pipefail
trap 'printf "macOS packaging failed on line %d (exit %d): %s\n" "$LINENO" "$?" "$BASH_COMMAND" >&2' ERR

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
binary="$(cd -- "$(dirname -- "${1:?Pass the Release executable}")" && pwd)/$(basename -- "$1")"
version=${2:?Pass the Cargo version}
arch=${3:?Pass arm64 or x86_64}
case "$arch" in
  arm64) platform=macos-arm64 ;;
  x86_64) platform=macos-x64 ;;
  *) echo "Unsupported macOS architecture: $arch" >&2; exit 1 ;;
esac
output=${4:-dist}
mkdir -p -- "$output"
output=$(cd -- "$output" && pwd)
base="DevKit-v$version-$platform"
bundle_version=${version%%[-+]*}
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

disk="$work/disk"
app="$disk/DevKit.app"
resources="$app/Contents/Resources"
mkdir -p "$resources" "$app/Contents/MacOS"
install -m 755 "$binary" "$app/Contents/MacOS/devkit"
install -m 644 "$root/LICENSE" "$resources/LICENSE"
lipo "$app/Contents/MacOS/devkit" -verify_arch "$arch"

iconset="$work/DevKit.iconset"
mkdir "$iconset"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$root/assets/devkit.png" --out "$iconset/icon_${size}x${size}.png" >/dev/null
  retina=$((size * 2))
  sips -z "$retina" "$retina" "$root/assets/devkit.png" --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns -o "$resources/DevKit.icns" "$iconset"

cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>local.devkit.Desktop</string>
  <key>CFBundleName</key><string>DevKit</string>
  <key>CFBundleDisplayName</key><string>DevKit</string>
  <key>CFBundleExecutable</key><string>devkit</string>
  <key>CFBundleIconFile</key><string>DevKit.icns</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$bundle_version</string>
  <key>CFBundleVersion</key><string>$bundle_version</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
EOF
plutil -lint "$app/Contents/Info.plist"
icon=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIconFile' "$app/Contents/Info.plist")
test -s "$resources/$icon"
codesign --force --sign - "$app"
codesign --verify --strict --verbose "$app"

ditto -c -k --keepParent "$app" "$work/$base.zip"
ln -s /Applications "$disk/Applications"
dmg="$work/$base.dmg"
# hdiutil can underestimate the space needed for the app and filesystem metadata.
payload_mib=$(du -sm "$disk" | awk '{print $1}')
image_mib=$((payload_mib + 64))
echo "DMG payload: $payload_mib MiB, volume: $image_mib MiB"
df -h "$work"
for attempt in 1 2 3 4 5; do
  if message=$(LC_ALL=C hdiutil create -ov -volname DevKit -srcfolder "$disk" \
        -size "${image_mib}m" -format UDZO "$dmg" 2>&1); then
    printf '%s\n' "$message"
    break
  else
    status=$?
  fi
  printf 'hdiutil create (attempt %d/5, exit %d)\n%s\n' "$attempt" "$status" "$message" >&2
  if [[ "$message" != *"Resource busy"* || "$attempt" == 5 ]]; then
    exit "$status"
  fi
  sleep "$((attempt * 2))"
done
hdiutil verify "$dmg"
mv -f -- "$work/$base.zip" "$dmg" "$output/"
