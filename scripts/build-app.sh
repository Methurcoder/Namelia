#!/bin/sh
# Build Namelia.app (Swift UI + embedded Rust engine) and install it to /Applications.
set -e
cd "$(dirname "$0")/.."
xcodebuild -project app/Namelia.xcodeproj -scheme Namelia -configuration Release \
  -derivedDataPath target/xcode build | grep -E 'error|BUILD (SUCCEEDED|FAILED)'
# Xcode may skip re-signing when only the embedded engine changed: seal the bundle again.
codesign --force --sign - target/xcode/Build/Products/Release/Namelia.app
codesign --verify --deep target/xcode/Build/Products/Release/Namelia.app
if [ "$1" = "--install" ]; then
  osascript -e 'tell application id "dev.namelia.Namelia" to quit' 2>/dev/null || true
  sleep 1
  rm -rf /Applications/Namelia.app
  ditto target/xcode/Build/Products/Release/Namelia.app /Applications/Namelia.app
  /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f /Applications/Namelia.app
  /System/Library/CoreServices/pbs -update
  echo "installed: /Applications/Namelia.app"
fi
