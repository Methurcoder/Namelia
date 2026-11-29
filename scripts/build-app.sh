#!/bin/sh
# Build Namelia.app (Swift UI + embedded Rust engine) and install it to /Applications.
set -e
cd "$(dirname "$0")/.."
xcodebuild -project app/Namelia.xcodeproj -scheme Namelia -configuration Release \
  -derivedDataPath target/xcode -quiet build
APP=target/xcode/Build/Products/Release/Namelia.app
cp LICENSE "$APP/Contents/Resources/LICENSE.txt"
# Xcode may skip re-signing when only the embedded engine changed: seal the bundle again.
codesign --force --sign - "$APP"
codesign --verify --deep --strict "$APP"
if [ "${1:-}" = "--install" ]; then
  osascript -e 'tell application id "dev.namelia.Namelia" to quit' 2>/dev/null || true
  sleep 1
  rm -rf /Applications/Namelia.app
  ditto "$APP" /Applications/Namelia.app
  /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f /Applications/Namelia.app
  /System/Library/CoreServices/pbs -update
  echo "installed: /Applications/Namelia.app"
fi
