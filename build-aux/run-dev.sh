#!/bin/sh
# Builds and starts Ferry from the source tree (inside the SDK, see sdk.sh), with a local settings schema.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
schemas="$root/target/sdk/schemas"
mkdir -p "$schemas"
cp "$root/data/io.github.codesxlab.Ferry.gschema.xml" "$schemas/"
glib-compile-schemas "$schemas"
cargo build -p ferry-gtk
GSETTINGS_SCHEMA_DIR="$schemas" exec "$root/target/sdk/debug/ferry" "$@"
