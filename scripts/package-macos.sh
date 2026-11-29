#!/bin/sh
# Build dist/Namelia-macOS.zip (Namelia.app with the embedded Rust engine). Needs Xcode.
set -e
cd "$(dirname "$0")/.."
scripts/build-app.sh
mkdir -p dist
rm -f dist/Namelia-macOS.zip
ditto -c -k --norsrc --noextattr --noqtn --keepParent target/xcode/Build/Products/Release/Namelia.app dist/Namelia-macOS.zip
ls -la dist/Namelia-macOS.zip
