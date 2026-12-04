#!/bin/sh
# Builds the signed Flatpak repository that GitHub Pages serves at https://codesxlab.github.io/ferry/, plus a bundle
# (ferry-<version>.flatpak) that points at that repository, so it updates like an install from the repository.
#
# Usage: build-aux/flatpak-repo.sh <gpg-key-id> <gpg-homedir> [site-dir]       (default: site/)
# Runs in the release workflow (ghcr.io/flathub-infra/flatpak-github-actions:gnome-50); works on any machine with
# flatpak and flatpak-builder.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
key=$1
gpghome=$2
site=${3:-$root/site}
app=io.github.codesxlab.Ferry
base=https://codesxlab.github.io/ferry
flathub=https://dl.flathub.org/repo/flathub.flatpakrepo
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -n1)

rm -rf "$site"
mkdir -p "$site"
flatpak remote-add --user --if-not-exists flathub "$flathub"
flatpak-builder --user --install-deps-from=flathub --disable-rofiles-fuse --force-clean \
  --default-branch=stable --gpg-sign="$key" --gpg-homedir="$gpghome" --repo="$site/repo" \
  "$root/build-dir" "$root/build-aux/$app.json"
flatpak build-update-repo --title=Ferry --default-branch=stable --generate-static-deltas --prune \
  --gpg-sign="$key" --gpg-homedir="$gpghome" "$site/repo"

gpg --homedir "$gpghome" --export "$key" > "$root/build-dir.gpg"
flatpak build-bundle --runtime-repo="$flathub" --repo-url="$base/repo/" --gpg-keys="$root/build-dir.gpg" \
  "$site/repo" "$root/ferry-$version.flatpak" "$app" stable
gpgkey=$(base64 -w0 < "$root/build-dir.gpg")
rm -f "$root/build-dir.gpg"

cat > "$site/ferry.flatpakrepo" <<EOF
[Flatpak Repo]
Title=Ferry
Url=$base/repo/
Homepage=https://github.com/codesxlab/ferry
Comment=Fast download manager for GNOME
Description=Releases of Ferry, signed by the Ferry project
Icon=$base/icon.svg
GPGKey=$gpgkey
EOF

cat > "$site/ferry.flatpakref" <<EOF
[Flatpak Ref]
Name=$app
Branch=stable
Title=Ferry
Url=$base/repo/
SuggestRemoteName=ferry
RuntimeRepo=$flathub
IsRuntime=false
Homepage=https://github.com/codesxlab/ferry
Comment=Fast download manager for GNOME
Icon=$base/icon.svg
GPGKey=$gpgkey
EOF

cp "$root/data/icons/hicolor/scalable/apps/$app.svg" "$site/icon.svg"
cat > "$site/index.html" <<EOF
<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Ferry Flatpak repository</title>
<meta name="robots" content="noindex">
<meta http-equiv="refresh" content="0; url=https://github.com/codesxlab/ferry#install">
<link rel="canonical" href="https://github.com/codesxlab/ferry">
</head>
<body>
<p>This is the Flatpak repository of <a href="https://github.com/codesxlab/ferry#install">Ferry</a>.
Install with <code>flatpak install --user $base/ferry.flatpakref</code>.</p>
</body>
</html>
EOF
ls -l "$site" "$root/ferry-$version.flatpak"
