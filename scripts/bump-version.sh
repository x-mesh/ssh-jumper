#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
NEW="${1:-}"

if [[ ! "$NEW" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "Usage: $0 <X.Y.Z>" >&2
  exit 2
fi

OLD="$("$ROOT/scripts/version.sh")"
if [[ "$NEW" == "$OLD" ]]; then
  echo "ERROR: version is already $OLD" >&2
  exit 1
fi

cd "$ROOT"
npm version "$NEW" --no-git-tag-version --allow-same-version >/dev/null

# shellcheck disable=SC2016 # the single-quoted body is JavaScript; ${version} is a JS template, not a shell expansion
node -e '
const fs = require("fs");
const [file, version] = process.argv.slice(1);
const text = fs.readFileSync(file, "utf8");
const next = text.replace(/^(  "version": )"[^"]*"/m, `$1"${version}"`);
if (next === text) throw new Error(`no top-level version in ${file}`);
fs.writeFileSync(file, next);
' src-tauri/tauri.conf.json "$NEW"

for manifest in src-tauri/Cargo.toml crates/*/Cargo.toml; do
  sed -i '' "1,/^version = \"[^\"]*\"/s/^version = \"[^\"]*\"/version = \"$NEW\"/" "$manifest"
done

cargo update --workspace --offline --quiet

"$ROOT/scripts/version.sh" >/dev/null
echo "$OLD -> $NEW"
