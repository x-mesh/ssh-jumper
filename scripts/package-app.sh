#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ARCH="${ARCH:-$(uname -m)}"
HOST_ARCH="$(uname -m)"
APP="$ROOT/target/release/bundle/macos/ssh-jumper.app"
OUT_DIR="$ROOT/target/package"

case "$ARCH" in
  arm64|x86_64) ;;
  *)
    echo "ERROR: unsupported architecture: $ARCH" >&2
    exit 2
    ;;
esac

# scripts/tauri.mjs bundles the helper built for the host triple, so a cross build would ship a mismatched helper.
if [[ "$ARCH" != "$HOST_ARCH" ]]; then
  echo "ERROR: native package architecture mismatch: requested=$ARCH host=$HOST_ARCH" >&2
  exit 2
fi

VERSION="$("$ROOT/scripts/version.sh")"
ARCHIVE="$OUT_DIR/ssh-jumper-macos-$VERSION-$ARCH.zip"

echo "==> Building ssh-jumper $VERSION for $ARCH"
make -C "$ROOT" build

for binary in ssh-jumper ssh-jumper-helper; do
  path="$APP/Contents/MacOS/$binary"
  if [[ ! -x "$path" ]]; then
    echo "ERROR: bundle is missing $path" >&2
    exit 1
  fi
  archs="$(lipo -archs "$path")"
  if [[ "$archs" != "$ARCH" ]]; then
    echo "ERROR: $binary is built for '$archs', expected '$ARCH'" >&2
    exit 1
  fi
done

BUNDLE_VERSION="$(/usr/libexec/PlistBuddy -c "Print :CFBundleShortVersionString" "$APP/Contents/Info.plist")"
if [[ "$BUNDLE_VERSION" != "$VERSION" ]]; then
  echo "ERROR: bundle version $BUNDLE_VERSION does not match $VERSION" >&2
  exit 1
fi

codesign --verify --deep --strict --verbose=2 "$APP"

mkdir -p "$OUT_DIR"
rm -f "$ARCHIVE"
ditto -c -k --sequesterRsrc --keepParent "$APP" "$ARCHIVE"

echo "==> Package ready"
echo "    $ARCHIVE"
shasum -a 256 "$ARCHIVE"
