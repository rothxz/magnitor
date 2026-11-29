#!/bin/sh
# Packages the Linux host that `bun exact.mjs linux` built ($BIN) for one architecture, into dist-ci/:
#
#   Magnitor-<tag>-linux-<x64|arm64>.tar.gz     the binary, its .desktop entry and the icon
#   Magnitor-<tag>-linux-<amd64|arm64>.deb      Debian, Ubuntu and their derivatives
#   Magnitor-<tag>-linux-<x86_64|aarch64>.rpm   Fedora, openSUSE, RHEL
#   Magnitor-<tag>-linux-<x64|arm64>.AppImage   runs anywhere without installing
#
# Each name says the architecture the way that format's tools say it. Run on a runner of that
# architecture: the packages wrap the binary built there. The binary links only libc; Wayland, X11
# and xkbcommon are opened at run time, so the .deb recommends them and the AppImage uses the
# system's copies.
set -eu

: "${BIN:?set BIN to the built magnitor-linux binary}"
: "${TAG:?set TAG to the release tag (v1.2.3)}"
version="${TAG#v}"

case "$(uname -m)" in
  x86_64) short=x64 deb=amd64 rpm=x86_64 appimage=x86_64 ;;
  aarch64 | arm64) short=arm64 deb=arm64 rpm=aarch64 appimage=aarch64 ;;
  *) echo "package-linux.sh: no packages for $(uname -m)" >&2; exit 1 ;;
esac

root="$PWD"
out="$root/dist-ci"
work="${RUNNER_TEMP:-$(mktemp -d)}/package-linux"
rm -rf "$work"
mkdir -p "$work" "$out"

summary="CPU, memory, storage and ports from the tray"
desktop="[Desktop Entry]
Type=Application
Name=Magnitor
Comment=$summary
Exec=magnitor
Icon=magnitor
Categories=System;Monitor;
Terminal=false
"

# The installed tree, shared by the .deb, the .rpm and the AppImage.
tree="$work/tree"
install -Dm755 "$BIN" "$tree/usr/bin/magnitor"
printf '%s' "$desktop" > "$work/com.magnitor.app.desktop"
install -Dm644 "$work/com.magnitor.app.desktop" "$tree/usr/share/applications/com.magnitor.app.desktop"
install -Dm644 assets/icon.svg "$tree/usr/share/icons/hicolor/scalable/apps/magnitor.svg"
install -Dm644 assets/icon-1024.png "$tree/usr/share/pixmaps/magnitor.png"

# tar.gz: as before, a folder to unpack and run.
name="Magnitor-$TAG-linux-$short"
mkdir -p "$work/$name"
cp "$BIN" "$work/$name/magnitor"
cp assets/icon-1024.png "$work/$name/magnitor.png"
cp "$work/com.magnitor.app.desktop" "$work/$name/"
tar -C "$work" -czf "$out/$name.tar.gz" "$name"

# .deb: Depends comes from the binary's own symbol versions (dpkg-shlibdeps).
deb_dir="$work/deb"
cp -a "$tree" "$deb_dir"
mkdir -p "$work/shlibs/debian" "$deb_dir/DEBIAN"
printf 'Source: magnitor\n\nPackage: magnitor\nArchitecture: any\n' > "$work/shlibs/debian/control"
depends=$(cd "$work/shlibs" && dpkg-shlibdeps -O -e "$deb_dir/usr/bin/magnitor" | sed -n 's/^shlibs:Depends=//p')
cat > "$deb_dir/DEBIAN/control" <<EOF
Package: magnitor
Version: $version
Architecture: $deb
Maintainer: Magnitor <https://github.com/rothxz/magnitor>
Depends: ${depends:-libc6}
Recommends: libwayland-client0, libxkbcommon0, libx11-6, libxcursor1, libxrandr2, libxi6, libxkbcommon-x11-0
Section: utils
Priority: optional
Homepage: https://github.com/rothxz/magnitor
Description: $summary
 Live CPU, memory and thermal readings, a searchable process list, and a
 disk-space breakdown, from a StatusNotifierItem in the tray (KDE Plasma, or
 GNOME with the AppIndicator extension).
EOF
dpkg-deb --root-owner-group --build "$deb_dir" "$out/Magnitor-$TAG-linux-$deb.deb"

# .rpm: rpmbuild adds Requires from the binary itself.
rpm_top="$work/rpm"
mkdir -p "$rpm_top/SPECS"
cat > "$rpm_top/SPECS/magnitor.spec" <<EOF
%global debug_package %{nil}
%global _build_id_links none
Name: magnitor
Version: $version
Release: 1
Summary: $summary
License: Proprietary
URL: https://github.com/rothxz/magnitor
Recommends: libwayland-client, libxkbcommon, libX11, libXcursor, libXrandr, libXi, libxkbcommon-x11

%description
Live CPU, memory and thermal readings, a searchable process list, and a disk-space breakdown,
from a StatusNotifierItem in the tray (KDE Plasma, or GNOME with the AppIndicator extension).

%install
cp -a "$tree/." %{buildroot}/

%files
/usr/bin/magnitor
/usr/share/applications/com.magnitor.app.desktop
/usr/share/icons/hicolor/scalable/apps/magnitor.svg
/usr/share/pixmaps/magnitor.png
EOF
rpmbuild --quiet -bb --target "$rpm" --define "_topdir $rpm_top" "$rpm_top/SPECS/magnitor.spec"
cp "$rpm_top/RPMS/$rpm"/magnitor-*.rpm "$out/Magnitor-$TAG-linux-$rpm.rpm"

# AppImage: the same tree as an AppDir. appimagetool is itself an AppImage; extract-and-run
# spares the runner FUSE.
appdir="$work/Magnitor.AppDir"
cp -a "$tree" "$appdir"
ln -s usr/bin/magnitor "$appdir/AppRun"
cp "$work/com.magnitor.app.desktop" "$appdir/magnitor.desktop"
cp assets/icon-1024.png "$appdir/magnitor.png"
tool="$work/appimagetool"
curl -fsSL -o "$tool" "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$appimage.AppImage"
chmod +x "$tool"
ARCH="$appimage" APPIMAGE_EXTRACT_AND_RUN=1 "$tool" --no-appstream "$appdir" "$out/Magnitor-$TAG-linux-$short.AppImage"

ls -la "$out"
