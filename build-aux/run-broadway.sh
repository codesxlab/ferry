#!/bin/sh
# Inside the SDK (see sdk.sh): runs Ferry on a Broadway display, viewable at http://127.0.0.1:8087,
# with its own settings, data and download folder under target/sdk/home (nothing touches your real ones).
# Used for screenshots without touching the desktop: build-aux/sdk.sh build-aux/run-broadway.sh
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
home="$root/target/sdk/home"
mkdir -p "$home/config" "$home/data" "$home/cache" "$home/Downloads"
export XDG_CONFIG_HOME="$home/config" XDG_DATA_HOME="$home/data" XDG_CACHE_HOME="$home/cache"
export GSETTINGS_BACKEND=keyfile
gtk4-broadwayd :7 >"$home/broadwayd.log" 2>&1 &
sleep 1
export GDK_BACKEND=broadway BROADWAY_DISPLAY=:7
export LANGUAGE="${FERRY_LANG:-en}"
schemas="$root/target/sdk/schemas"
mkdir -p "$schemas"
cp "$root/data/io.github.codesxlab.Ferry.gschema.xml" "$schemas/"
glib-compile-schemas "$schemas"
export GSETTINGS_SCHEMA_DIR="$schemas"
gsettings set io.github.codesxlab.Ferry download-dir "$home/Downloads"
exec build-aux/run-dev.sh "$@"
