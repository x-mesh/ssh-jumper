#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

json_version() {
  node -p "require(process.argv[1]).version" "$1"
}

cargo_version() {
  sed -n 's/^version = "\([^"]*\)"/\1/p' "$1" | head -n1
}

VERSION="$(json_version "$ROOT/src-tauri/tauri.conf.json")"
MISMATCH=0
for file in package.json src-tauri/Cargo.toml crates/core/Cargo.toml crates/engine/Cargo.toml crates/helper/Cargo.toml; do
  case "$file" in
    *.json) found="$(json_version "$ROOT/$file")" ;;
    *) found="$(cargo_version "$ROOT/$file")" ;;
  esac
  if [[ "$found" != "$VERSION" ]]; then
    echo "ERROR: $file has version $found, src-tauri/tauri.conf.json has $VERSION" >&2
    MISMATCH=1
  fi
done

if [[ "$MISMATCH" -ne 0 ]]; then
  exit 1
fi
echo "$VERSION"
