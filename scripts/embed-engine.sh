#!/bin/sh
# Xcode build phase: build the Rust engine and embed it as Contents/MacOS/namelia-engine.
set -e
ROOT="$PROJECT_DIR/.."
# Xcode's build environment (SDKROOT, deployment target, toolchain vars…) breaks the C build
# of SQLite inside cargo, so run cargo with a clean environment.
env -i HOME="$HOME" USER="$USER" PATH="$HOME/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin" \
  cargo build --release --no-default-features --manifest-path "$ROOT/Cargo.toml" --target-dir "$ROOT/target/app"
DEST="$TARGET_BUILD_DIR/$EXECUTABLE_FOLDER_PATH"
mkdir -p "$DEST"
cp "$ROOT/target/app/release/namelia" "$DEST/namelia-engine"
