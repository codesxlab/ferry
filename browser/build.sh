#!/bin/sh
# Builds the browser extension for Chromium-based browsers and Firefox into browser/dist/.
#   browser/build.sh            -> dist/chromium/, dist/firefox/ (load unpacked) and two zip files
set -eu
here=$(cd "$(dirname "$0")" && pwd)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/../Cargo.toml" | head -n1)
rm -rf "$here/dist"
for target in chromium firefox; do
  out="$here/dist/$target"
  mkdir -p "$out"
  cp -R "$here/extension/." "$out/"
  sed "s/\"version\": \"[^\"]*\"/\"version\": \"$version\"/" "$here/manifest.$target.json" > "$out/manifest.json"
  (cd "$out" && zip -qr "../ferry-extension-$target-$version.zip" .)
done
echo "browser/dist: chromium/, firefox/ and their zip files (version $version)"
