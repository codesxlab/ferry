#!/bin/sh
# Registers Ferry (Flatpak) as the native messaging host of the browsers in your home folder, so the Ferry browser
# extension can hand over downloads. Run it once on the host, outside the sandbox:
#
#   flatpak run --command=cat io.github.codesxlab.Ferry /app/share/ferry/install-browser-host.sh | sh
#
# The manifests point at the launcher Flatpak exports for Ferry. The app itself has no write access to these
# folders, so it cannot redirect a browser to other programs.
set -eu

APP=io.github.codesxlab.Ferry
HOST=io.github.codesxlab.ferry
CHROMIUM_ORIGIN=chrome-extension://ejkbckelbbhdpdjmbjboaagbgjflcboi/
FIREFOX_ID=ferry@codesxlab.github.io

location=$(flatpak info --show-location "$APP")
installation=${location%%/app/$APP/*}
launcher="$installation/exports/bin/$APP"
if [ ! -x "$launcher" ]; then
  echo "Ferry's launcher was not found at $launcher" >&2
  exit 1
fi

set_up=""
write_manifest() {
  mkdir -p "$1"
  printf '%s\n' "$2" > "$1/$HOST.json"
  set_up="$set_up $3"
}

for entry in "Chrome:.config/google-chrome" "Chromium:.config/chromium" \
  "Brave:.config/BraveSoftware/Brave-Browser" "Edge:.config/microsoft-edge" \
  "Vivaldi:.config/vivaldi" "Opera:.config/opera"; do
  name=${entry%%:*}
  base="$HOME/${entry#*:}"
  [ -d "$base" ] || continue
  write_manifest "$base/NativeMessagingHosts" "{
  \"name\": \"$HOST\",
  \"description\": \"Ferry download manager\",
  \"path\": \"$launcher\",
  \"type\": \"stdio\",
  \"allowed_origins\": [\"$CHROMIUM_ORIGIN\"]
}" "$name"
done

for entry in "Firefox:.mozilla" "LibreWolf:.librewolf"; do
  name=${entry%%:*}
  base="$HOME/${entry#*:}"
  [ -d "$base" ] || continue
  write_manifest "$base/native-messaging-hosts" "{
  \"name\": \"$HOST\",
  \"description\": \"Ferry download manager\",
  \"path\": \"$launcher\",
  \"type\": \"stdio\",
  \"allowed_extensions\": [\"$FIREFOX_ID\"]
}" "$name"
done

if [ -z "$set_up" ]; then
  echo "No supported browser was found in $HOME."
else
  echo "Ferry is set up for:$set_up. Now add the Ferry extension to your browser."
fi
