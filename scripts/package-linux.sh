#!/usr/bin/env bash
set -euo pipefail
version="2.0.0"
revision="${GITHUB_RUN_NUMBER:-1}"
arch=$(uname -m)
case "$arch" in
  x86_64)
    deb_arch=amd64
    elf_machine='Advanced Micro Devices X86-64'
    appimagetool_sha256=b90f4a8b18967545fda78a445b27680a1642f1ef9488ced28b65398f2be7add2
    ;;
  aarch64)
    deb_arch=arm64
    elf_machine=AArch64
    appimagetool_sha256=a48972e5ae91c944c5a7c80214e7e0a42dd6aa3ae979d8756203512a74ff574d
    ;;
  *)
    printf 'Unsupported Linux package architecture: %s\n' "$arch" >&2
    exit 1
    ;;
esac
drill=target/release/drill
deb="dist/Drill-linux-$deb_arch.deb"
appimage="dist/Drill-linux-$arch.AppImage"
arch_package="dist/Drill-linux-$arch.pkg.tar.zst"

verify_elf_machine() {
  if ! LC_ALL=C readelf -h "$1" | grep -E "^[[:space:]]*Machine:[[:space:]]+$elf_machine$" >/dev/null; then
    printf 'Expected %s ELF executable: %s\n' "$elf_machine" "$1" >&2
    return 1
  fi
}

verify_elf_machine "$drill"
for stage in build/package build/appdir build/arch; do
  install -Dm644 LICENSE "$stage/usr/share/licenses/drill/LICENSE"
done
mkdir -p dist build/package/usr/bin build/package/usr/share/applications build/package/usr/share/icons/hicolor/256x256/apps build/package/DEBIAN
install -m755 "$drill" build/package/usr/bin/drill
install -m644 src/assets/drill.png build/package/usr/share/icons/hicolor/256x256/apps/drill.png
cat > build/package/usr/share/applications/drill.desktop <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Drill
Comment=Search files without indexing
Exec=drill
Icon=drill
Categories=Utility;FileTools;
Terminal=false
DESKTOP
cat > build/package/DEBIAN/control <<CONTROL
Package: drill
Version: ${version}-${revision}
Architecture: ${deb_arch}
Maintainer: Drill contributors
Depends: libc6, libgtk-3-0 (>= 3.24)
Description: Desktop file search without indexing
CONTROL
dpkg-deb --build --root-owner-group build/package "$deb"
[[ "$(dpkg-deb --field "$deb" Architecture)" == "$deb_arch" ]]
dpkg-deb --fsys-tarfile "$deb" | tar -xOf - ./usr/bin/drill | cmp "$drill" -
mkdir -p build/appdir/usr/bin build/appdir/usr/share/applications build/appdir/usr/share/icons/hicolor/256x256/apps
cp "$drill" build/appdir/usr/bin/drill
cp build/package/usr/share/applications/drill.desktop build/appdir/drill.desktop
cp src/assets/drill.png build/appdir/drill.png
cp src/assets/drill.png build/appdir/usr/share/icons/hicolor/256x256/apps/drill.png
cat > build/appdir/AppRun <<'APPRUN'
#!/bin/sh
HERE="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
export XDG_DATA_DIRS="$HERE/usr/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec "$HERE/usr/bin/drill" "$@"
APPRUN
chmod +x build/appdir/AppRun
curl -fsSL "https://github.com/AppImage/AppImageKit/releases/download/continuous/appimagetool-$arch.AppImage" -o build/appimagetool
printf '%s  build/appimagetool\n' "$appimagetool_sha256" | sha256sum -c -
chmod +x build/appimagetool
ARCH="$arch" APPIMAGE_EXTRACT_AND_RUN=1 build/appimagetool build/appdir "$appimage"
verify_elf_machine "$appimage"
appimage_version=$(APPIMAGE_EXTRACT_AND_RUN=1 "$appimage" --version)
printf '%s\n' "$appimage_version"
[[ "$appimage_version" == "Drill $version" ]]
mkdir -p build/arch/usr/bin build/arch/usr/share/applications build/arch/usr/share/icons/hicolor/256x256/apps
cp "$drill" build/arch/usr/bin/drill
cp build/package/usr/share/applications/drill.desktop build/arch/usr/share/applications/
cp src/assets/drill.png build/arch/usr/share/icons/hicolor/256x256/apps/
cat > build/arch/.PKGINFO <<PKGINFO
pkgname = drill-bin
pkgver = ${version}-${revision}
pkgdesc = Desktop file search without indexing
url = https://github.com/yatima1460/Drill
builddate = $(date +%s)
packager = Drill contributors
size = $(wc -c < "$drill" | tr -d ' ')
arch = ${arch}
license = GPL-2.0-only
depend = glibc
depend = gtk3
PKGINFO
tar --zstd --numeric-owner --owner=0 --group=0 -C build/arch -cf "$arch_package" .PKGINFO usr
tar --zstd -xOf "$arch_package" .PKGINFO | grep -Fx "arch = $arch"
tar --zstd -xOf "$arch_package" usr/bin/drill | cmp "$drill" -
