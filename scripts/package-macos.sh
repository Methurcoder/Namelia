#!/bin/sh
# Make a local test ZIP or a Developer ID-signed, notarized release.
set -eu
cd "$(dirname "$0")/.."

case "${1:---preview}" in
  --preview) name=Namelia-macOS-Preview ;;
  --release)
    : "${NAMELIA_DEVELOPER_ID:?Set NAMELIA_DEVELOPER_ID to your Developer ID Application identity}"
    : "${NAMELIA_NOTARY_PROFILE:?Set NAMELIA_NOTARY_PROFILE to your notarytool keychain profile}"
    name=Namelia-macOS
    ;;
  *) printf 'Usage: %s [--preview|--release]\n' "$0" >&2; exit 2 ;;
esac

scripts/build-app.sh
app=target/xcode/Build/Products/Release/Namelia.app
mkdir -p dist
staging=$(mktemp -d dist/.macos-package.XXXXXX)
trap 'rm -rf "$staging"' EXIT

if [ "$name" = Namelia-macOS ]; then
  if [ -d "$app/Contents/MacOS/llama" ]; then
    find "$app/Contents/MacOS/llama" -type f \( -name '*.dylib' -o -name llama-server \) \
      -exec codesign --force --options runtime --timestamp --sign "$NAMELIA_DEVELOPER_ID" {} \;
  fi
  codesign --force --options runtime --timestamp --sign "$NAMELIA_DEVELOPER_ID" "$app/Contents/MacOS/ocr/namelia-ocr"
  codesign --force --options runtime --timestamp --sign "$NAMELIA_DEVELOPER_ID" "$app/Contents/MacOS/namelia-engine"
  codesign --force --options runtime --timestamp --sign "$NAMELIA_DEVELOPER_ID" "$app"
  codesign --verify --deep --strict "$app"
  ditto -c -k --keepParent "$app" "$staging/notarize.zip"
  xcrun notarytool submit "$staging/notarize.zip" --keychain-profile "$NAMELIA_NOTARY_PROFILE" --wait
  xcrun stapler staple "$app"
  xcrun stapler validate "$app"
fi

ditto -c -k --norsrc --noextattr --noqtn --keepParent "$app" "$staging/$name.zip"
mv -f "$staging/$name.zip" "dist/$name.zip"
ls -lh "dist/$name.zip"
