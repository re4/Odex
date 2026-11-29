#!/usr/bin/env bash
# Write the update metadata the in-app updater reads (src-tauri/src/updater.rs): latest.yml next to
# an installer, naming it and its SHA-512. A release must carry both files for updates to work.
#
# Usage: scripts/release-meta.sh <installer> <version> [<output.yml>]
#   output defaults to latest.yml (latest-mac.yml / latest-linux.yml on those platforms) beside the installer.
set -euo pipefail

installer=${1:?usage: release-meta.sh <installer> <version> [<output.yml>]}
version=${2:?usage: release-meta.sh <installer> <version> [<output.yml>]}
[ -f "$installer" ] || { echo "release-meta: $installer not found" >&2; exit 1; }

case "$(uname -s)" in
  Darwin) default_name=latest-mac.yml ;;
  Linux) default_name=latest-linux.yml ;;
  *) default_name=latest.yml ;;
esac
out=${3:-"$(dirname "$installer")/$default_name"}

name=$(basename "$installer")
sha512=$(openssl dgst -sha512 -binary "$installer" | openssl base64 -A)
size=$(wc -c < "$installer" | tr -d '[:space:]')
date=$(date -u +%Y-%m-%dT%H:%M:%S.000Z)

cat > "$out" <<EOF
version: $version
files:
  - url: $name
    sha512: $sha512
    size: $size
path: $name
sha512: $sha512
releaseDate: '$date'
EOF
echo "release-meta: wrote $out ($name, $size bytes)"
