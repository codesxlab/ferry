#!/bin/sh
# Builds the .deb and the AppImage. Runs on Ubuntu 24.04 (the release workflow), so both work on Ubuntu 24.04 /
# Linux Mint 22 / Debian 13 and newer: Ferry is built without the `gnome-50` feature, against libadwaita 1.5 and
# GTK 4.14.
#
# Usage: build-aux/package-linux.sh [output-dir]       (default: dist/)
# Needs: cargo, libgtk-4-dev, libadwaita-1-dev, gettext, dpkg-dev, librsvg2-common (the SVG loader, bundled into
# the AppImage; all icons are SVG), and for the AppImage `linuxdeploy`,
# `linuxdeploy-plugin-gtk.sh` and `appimagetool` in PATH (the workflow downloads pinned copies).
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
out=$(mkdir -p "${1:-$root/dist}" && cd "${1:-$root/dist}" && pwd)
app=io.github.codesxlab.Ferry
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -n1)
cd "$root"

cargo build --release --locked -p ferry-gtk --no-default-features

# Installs Ferry below a prefix such as …/usr.
stage() {
  p=$1
  install -Dm755 target/release/ferry "$p/bin/ferry"
  install -Dm644 "data/$app.gschema.xml" -t "$p/share/glib-2.0/schemas"
  install -d "$p/share/applications" "$p/share/metainfo"
  msgfmt --desktop --template "data/$app.desktop" -d po -o "$p/share/applications/$app.desktop"
  msgfmt --xml --template "data/$app.metainfo.xml" -d po -o "$p/share/metainfo/$app.metainfo.xml"
  install -Dm644 "data/icons/hicolor/scalable/apps/$app.svg" -t "$p/share/icons/hicolor/scalable/apps"
  install -Dm644 "data/icons/hicolor/symbolic/apps/$app-symbolic.svg" -t "$p/share/icons/hicolor/symbolic/apps"
  for lang in $(cat po/LINGUAS); do
    install -d "$p/share/locale/$lang/LC_MESSAGES"
    msgfmt -o "$p/share/locale/$lang/LC_MESSAGES/ferry.mo" "po/$lang.po"
  done
}

# --- .deb -------------------------------------------------------------------------------------------------------
deb=$out/deb-root
rm -rf "$deb" "$out/shlibs"
stage "$deb/usr"
# D-Bus activation, so the browser extension can start Ferry.
install -d "$deb/usr/share/dbus-1/services"
sed 's|/app/bin/ferry|/usr/bin/ferry|' "data/$app.service" > "$deb/usr/share/dbus-1/services/$app.service"
install -Dm644 LICENSE "$deb/usr/share/doc/ferry/copyright"
# Schemas, icon cache and desktop database are refreshed by the dpkg triggers of glib, hicolor and desktop-file-utils.

mkdir -p "$out/shlibs/debian"
printf 'Source: ferry\n\nPackage: ferry\nArchitecture: amd64\n' > "$out/shlibs/debian/control"
depends=$(cd "$out/shlibs" && dpkg-shlibdeps -O "$deb/usr/bin/ferry" 2>/dev/null | sed -n 's/^shlibs:Depends=//p')
[ -n "$depends" ] || { echo "dpkg-shlibdeps found no dependencies" >&2; exit 1; }
rm -rf "$out/shlibs"

install -d "$deb/DEBIAN"
cat > "$deb/DEBIAN/control" <<EOF
Package: ferry
Version: $version
Architecture: amd64
Maintainer: codesxlab <codesxlab@users.noreply.github.com>
Installed-Size: $(du -sk "$deb/usr" | cut -f1)
Depends: $depends, librsvg2-common
Recommends: ffmpeg
Section: net
Priority: optional
Homepage: https://github.com/codesxlab/ferry
Description: Fast download manager for GNOME
 Ferry splits each download into several connections and moves idle
 connections onto the parts that are left, resumes downloads after a pause
 or a restart, and takes over downloads from the browser through its
 extension for Chromium-based browsers and Firefox.
EOF
dpkg-deb --root-owner-group -Zxz --build "$deb" "$out/ferry_${version}_amd64.deb" >/dev/null
rm -rf "$deb"

# --- AppImage ---------------------------------------------------------------------------------------------------
if command -v linuxdeploy >/dev/null && command -v appimagetool >/dev/null; then
  appdir=$out/AppDir
  rm -rf "$appdir"
  stage "$appdir/usr"
  # No D-Bus service inside an AppImage: launchers must run Exec.
  sed -i '/^DBusActivatable=/d' "$appdir/usr/share/applications/$app.desktop"
  glib-compile-schemas "$appdir/usr/share/glib-2.0/schemas"
  DEPLOY_GTK_VERSION=4 linuxdeploy --appdir "$appdir" --plugin gtk \
    --executable "$appdir/usr/bin/ferry" \
    --desktop-file "$appdir/usr/share/applications/$app.desktop" \
    --icon-file "data/icons/hicolor/scalable/apps/$app.svg" >/dev/null
  # The plugin forces the light Adwaita theme and X11; libadwaita follows the system style and runs on Wayland.
  sed -i '/^export GTK_THEME=/d; /^export GDK_BACKEND=/d' "$appdir"/apprun-hooks/*gtk*.sh
  ARCH=x86_64 appimagetool --no-appstream "$appdir" "$out/Ferry-$version-x86_64.AppImage" >/dev/null
  rm -rf "$appdir"
else
  echo "linuxdeploy or appimagetool not found: skipping the AppImage" >&2
fi

ls -l "$out"
