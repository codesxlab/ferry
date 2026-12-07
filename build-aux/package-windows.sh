#!/bin/sh
# Builds Ferry for Windows and lays it out as an installable folder (bin, lib, share), then makes the installer
# Ferry-Setup-<version>.exe with Inno Setup when ISCC is given.
#
# Runs in an MSYS2 UCRT64 shell with: mingw-w64-ucrt-x86_64-{gtk4,libadwaita,rust,pkgconf,gettext,librsvg,
# imagemagick,cc}. Usage: build-aux/package-windows.sh [output-dir] [path-to-ISCC.exe]
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
out=$(mkdir -p "${1:-$root/dist}" && cd "${1:-$root/dist}" && pwd)
iscc=${2:-}
app=io.github.codesxlab.Ferry
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -n1)
prefix=/ucrt64
cd "$root"

dir=$out/Ferry
rm -rf "$dir"
install -d "$dir/bin" "$dir/lib" "$dir/share/glib-2.0/schemas" "$dir/share/icons" "$dir/share/locale"

# The program icon, for ferry.exe itself (build.rs), shortcuts, the notification area and the installer.
rsvg-convert -w 256 -h 256 "data/icons/hicolor/scalable/apps/$app.svg" -o "$out/ferry-256.png"
magick "$out/ferry-256.png" -define icon:auto-resize=256,64,48,32,24,20,16 "$dir/ferry.ico"
rm "$out/ferry-256.png"

FERRY_ICO=$(cygpath -m "$dir/ferry.ico") cargo build --release --locked -p ferry-gtk
install -m755 target/*/release/ferry.exe "$dir/bin/" 2>/dev/null || install -m755 target/release/ferry.exe "$dir/bin/"
# GLib's own session bus for Windows, started on demand: it keeps Ferry to one instance (a second start hands its
# links to the first) and lets the browser host reach the running app.
install -m755 "$prefix/bin/gdbus.exe" "$dir/bin/"

# The DLLs a file needs from MSYS2, copied next to the program.
copy_dlls() {
  ldd "$@" | awk -v p="$prefix" 'index($3, p "/") == 1 { print $3 }' | sort -u | while read -r dll; do
    [ -e "$dir/bin/$(basename "$dll")" ] || cp "$dll" "$dir/bin/"
  done
}

# The SVG image loader only (the app icon and all symbolic icons are SVG; GTK reads PNG and JPEG itself). Other
# loaders that MSYS2 packages bring (AVIF, JPEG XL, HEIF…) would add tens of MB of codecs.
loaders=lib/gdk-pixbuf-2.0/2.10.0/loaders
install -d "$dir/$loaders"
cp "$prefix/$loaders"/*svg*.dll "$dir/$loaders/"
copy_dlls "$dir/bin/ferry.exe" "$dir/bin/gdbus.exe" "$dir"/lib/gdk-pixbuf-2.0/2.10.0/loaders/*.dll
# Twice: the DLLs found the first time have dependencies of their own.
copy_dlls "$dir"/bin/*.dll
# The loaders cache names them relative to the install folder.
GDK_PIXBUF_MODULEDIR="$dir/lib/gdk-pixbuf-2.0/2.10.0/loaders" gdk-pixbuf-query-loaders \
  | sed "s|$(cygpath -m "$dir")/||g; s|$dir/||g" > "$dir/lib/gdk-pixbuf-2.0/2.10.0/loaders.cache"

# Settings schemas: GTK's own and Ferry's.
cp "$prefix"/share/glib-2.0/schemas/org.gtk.gtk4.*.xml "$dir/share/glib-2.0/schemas/" 2>/dev/null || true
cp "data/$app.gschema.xml" "$dir/share/glib-2.0/schemas/"
# On Windows the classic layout comes first: a menu bar, a large toolbar and the system's own title bar.
printf '[%s]\ninterface-style='"'classic'"'\n' "$app" >"$dir/share/glib-2.0/schemas/$app.gschema.override"
glib-compile-schemas "$dir/share/glib-2.0/schemas"

# Icons: Adwaita's symbolic icons (Ferry uses no others; Windows draws its own cursors), hicolor, and Ferry's own.
install -d "$dir/share/icons/Adwaita"
cp "$prefix/share/icons/Adwaita/index.theme" "$dir/share/icons/Adwaita/"
cp -r "$prefix/share/icons/Adwaita/symbolic" "$dir/share/icons/Adwaita/"
cp -r "$prefix/share/icons/hicolor" "$dir/share/icons/"
install -Dm644 "data/icons/hicolor/scalable/apps/$app.svg" -t "$dir/share/icons/hicolor/scalable/apps"
install -Dm644 "data/icons/hicolor/symbolic/apps/$app-symbolic.svg" -t "$dir/share/icons/hicolor/symbolic/apps"
gtk4-update-icon-cache -q -t -f "$dir/share/icons/hicolor" || true
gtk4-update-icon-cache -q -t -f "$dir/share/icons/Adwaita" || true

# Translations: Ferry's, and GTK's, libadwaita's and GLib's for the same languages.
# Windows checkouts may end lines with CR LF.
for lang in $(tr -d '\r' < po/LINGUAS); do
  install -d "$dir/share/locale/$lang/LC_MESSAGES"
  msgfmt -o "$dir/share/locale/$lang/LC_MESSAGES/ferry.mo" "po/$lang.po"
  for domain in gtk40 libadwaita glib20; do
    f="$prefix/share/locale/$lang/LC_MESSAGES/$domain.mo"
    [ -e "$f" ] && cp "$f" "$dir/share/locale/$lang/LC_MESSAGES/"
  done
done

cp LICENSE "$dir/LICENSE.txt"

echo "Ferry $version laid out in $dir ($(du -sh "$dir" | cut -f1)):"
du -sh "$dir"/bin "$dir"/lib "$dir"/share/* | sort -h
echo "Largest files:"
du -h "$dir"/bin/* | sort -h | tail -n 15

if [ -n "$iscc" ]; then
  "$iscc" -Q "-DAppVersion=$version" "-DBundle=$(cygpath -w "$dir")" "-DOutputDir=$(cygpath -w "$out")" \
    "$(cygpath -w "$root/build-aux/windows/ferry.iss")"
  ls -l "$out"/Ferry-Setup-*.exe
fi
