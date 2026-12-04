#!/bin/sh
# Runs a command inside the GNOME SDK, so no GTK development packages are needed on the host.
# Usage: build-aux/sdk.sh cargo build -p ferry-gtk
# Running the app this way:  build-aux/sdk.sh build-aux/run-dev.sh
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
exec flatpak run --user \
  --filesystem="$root" --filesystem=xdg-download \
  --share=network --share=ipc --socket=x11 --socket=wayland --device=dri \
  --socket=session-bus \
  --env=PATH=/usr/lib/sdk/rust-stable/bin:/usr/bin:/bin \
  --env=CARGO_HOME="$root/target/cargo-home" \
  --env=CARGO_TARGET_DIR="$root/target/sdk" \
  --cwd="$root" \
  --command=sh org.gnome.Sdk//50 -c "$*"
