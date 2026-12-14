#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
binary=$(realpath -- "${1:?Pass the Release executable}")
version=${2:?Pass the Cargo version}
linuxdeploy=$(realpath -- "${3:?Pass the linuxdeploy AppImage}")
output=${4:-dist}
mkdir -p -- "$output"
output=$(realpath -- "$output")
base="DevKit-v$version-linux-x64"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

test -s "$binary"
test -x "$binary"
libraries=$(ldd "$binary")
printf '%s\n' "$libraries"
if [[ "$libraries" == *"not found"* ]]; then
  echo "The Linux executable has unresolved dependencies." >&2
  exit 1
fi

staging="$work/debian/devkit"
install -Dm755 "$binary" "$staging/usr/bin/devkit"
install -Dm644 "$root/LICENSE" "$staging/usr/share/doc/devkit/copyright"
install -Dm644 "$root/packaging/linux/devkit.desktop" "$staging/usr/share/applications/devkit.desktop"
install -Dm644 "$root/assets/devkit.png" "$staging/usr/share/icons/hicolor/256x256/apps/devkit.png"
desktop-file-validate "$staging/usr/share/applications/devkit.desktop"
tar -czf "$work/$base.tar.gz" -C "$staging/usr/bin" devkit -C "$root" LICENSE

# dpkg-shlibdeps reads source-package metadata from its working directory.
cd "$work"
cat > debian/control <<'EOF'
Source: devkit
Section: devel
Priority: optional
Maintainer: DevKit maintainers <kse-music@users.noreply.github.com>

Package: devkit
Architecture: amd64
Description: Local developer workbench
EOF
mkdir "$staging/DEBIAN"
cat > "$staging/DEBIAN/control" <<EOF
Package: devkit
Version: ${version/-/\~}
Architecture: amd64
Section: devel
Priority: optional
Maintainer: DevKit maintainers <kse-music@users.noreply.github.com>
Description: Local developer workbench
EOF
dependencies=$(dpkg-shlibdeps -O -e debian/devkit/usr/bin/devkit)
dependencies=${dependencies#shlibs:Depends=}
if [[ "$dependencies" != *libvulkan1* ]]; then
  # GPUI loads the Vulkan loader dynamically.
  dependencies="libvulkan1${dependencies:+, $dependencies}"
fi
printf 'Depends: %s\n' "$dependencies" >> "$staging/DEBIAN/control"
dpkg-deb --root-owner-group --build "$staging" "$work/$base.deb"

install -Dm755 "$binary" "$work/AppDir/usr/bin/devkit"
install -Dm644 "$root/LICENSE" "$work/AppDir/usr/share/doc/devkit/copyright"
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 LINUXDEPLOY_OUTPUT_VERSION="$version" \
  LDAI_OUTPUT="$work/$base.AppImage" "$linuxdeploy" --appdir "$work/AppDir" \
    --desktop-file "$root/packaging/linux/devkit.desktop" --icon-file "$root/assets/devkit.png" \
    --output appimage
"$work/$base.AppImage" --appimage-extract usr/bin/devkit
test -x "$work/squashfs-root/usr/bin/devkit"
mv -f -- "$work/$base.tar.gz" "$work/$base.deb" "$work/$base.AppImage" "$output/"
