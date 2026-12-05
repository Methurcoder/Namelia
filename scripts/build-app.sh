#!/bin/sh
# Build Namelia.app (Swift UI + embedded Rust engine) and install it to /Applications.
set -e
cd "$(dirname "$0")/.."
if [ "$(uname -m)" != arm64 ]; then
  printf '%s\n' 'Nameliaの配布用ビルドにはApple Siliconのネイティブ環境が必要です。' >&2
  exit 1
fi
xcodebuild -project app/Namelia.xcodeproj -scheme Namelia -configuration Release \
  -arch arm64 -derivedDataPath target/xcode -quiet build
APP=target/xcode/Build/Products/Release/Namelia.app
cp LICENSE "$APP/Contents/Resources/LICENSE.txt"
cp packaging/THIRD_PARTY_NOTICES.txt "$APP/Contents/Resources/THIRD_PARTY_NOTICES.txt"

# Bundle the trained adapters and their license on every build: the 450M OCR-role adapter for naming,
# and the d1-omni-600M adapter that lets search read Japanese image questions.
ADAPTER="${NAMELIA_450M_OCR_ADAPTER:-packaging/models/namelia-450m-ocr-role-lora.gguf}"
cp "$ADAPTER" "$APP/Contents/Resources/namelia-450m-ocr-role-lora.gguf"
DECISION_ADAPTER="${NAMELIA_D1_JA_VISUAL_ADAPTER:-packaging/models/namelia-d1-ja-visual-lora.gguf}"
cp "$DECISION_ADAPTER" "$APP/Contents/Resources/namelia-d1-ja-visual-lora.gguf"
cp packaging/models/LFM-OPEN-LICENSE.txt "$APP/Contents/Resources/LFM-OPEN-LICENSE.txt"

# Bundle llama.cpp's server (Metal build) so nothing has to be installed with Homebrew.
# The engine looks for Contents/MacOS/llama/llama-server first. It is built from the release's source plus
# packaging/llama.cpp (image encodings kept between search questions), together with the two tools that
# merge the search adapter into the d1 weights (scripts/build-engine-macos.sh). NAMELIA_OFFICIAL_LLAMA=1
# bundles the published release binaries instead (no image cache; the adapter is then loaded with --lora).
LLAMA_TAG="${LLAMA_TAG:-b12844}"   # same release as the Windows zip
if [ "${NAMELIA_BUNDLE_LLAMA:-1}" = 1 ]; then
  mkdir -p dist/cache
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  if [ "${NAMELIA_OFFICIAL_LLAMA:-0}" = 1 ]; then
    TGZ="dist/cache/llama-$LLAMA_TAG-bin-macos-arm64.tar.gz"
    case "$LLAMA_TAG" in
      b12844) llama_sha=755d6a9a449aa6463641030a78b1f2be038a02688ac343f4637188f263738cae ;;
      *) llama_sha="${LLAMA_MACOS_SHA256:?Set LLAMA_MACOS_SHA256 to the published checksum for this LLAMA_TAG}" ;;
    esac
    check_llama() { printf '%s  %s\n' "$llama_sha" "$1" | shasum -a 256 -c - >/dev/null; }
    if [ ! -f "$TGZ" ] || ! check_llama "$TGZ" 2>/dev/null; then
      curl -fL -o "$tmp/llama.tar.gz" "https://github.com/ggml-org/llama.cpp/releases/download/$LLAMA_TAG/llama-$LLAMA_TAG-bin-macos-arm64.tar.gz"
      check_llama "$tmp/llama.tar.gz"
      mv -f "$tmp/llama.tar.gz" "$TGZ"
    fi
  else
    TGZ="dist/cache/llama-$LLAMA_TAG-namelia-bin-macos-arm64.tar.gz"
    [ -f "$TGZ" ] || LLAMA_TAG="$LLAMA_TAG" scripts/build-engine-macos.sh
  fi
  tar -xzf "$TGZ" -C "$tmp"
  server=$(find "$tmp" -name llama-server -type f | head -1)
  [ -n "$server" ] || { echo "llama-server not found in $TGZ" >&2; exit 1; }
  bin=$(dirname "$server")
  dest="$APP/Contents/MacOS/llama"
  rm -rf "$dest" && mkdir -p "$dest"
  cp "$server" "$dest/"
  for tool in llama-export-lora llama-quantize; do
    if [ -f "$bin/$tool" ]; then cp "$bin/$tool" "$dest/"; fi
  done
  find "$bin" -maxdepth 1 \( -name '*.dylib' -o -name '*.metal' -o -name '*.metallib' \) -exec cp -P {} "$dest/" \;
  # Contents/MacOS may hold only code: the BoringSSL license goes with the other licenses.
  if [ -f "$bin/LICENSE-BoringSSL" ]; then cp "$bin/LICENSE-BoringSSL" "$APP/Contents/Resources/LICENSE-BoringSSL.txt"; fi
  rm -rf "$tmp"
  trap - EXIT
  # Only the server, the merge tools and their libraries are needed.
  find "$dest" -name 'libllama-*-impl.dylib' ! -name 'libllama-server-impl.dylib' ! -name 'libllama-quantize-impl.dylib' -delete
  [ -f "$dest/llama-quantize" ] || rm -f "$dest/libllama-quantize-impl.dylib"
  find "$dest" -type f \( -name '*.dylib' -o -name 'llama-*' \) -exec codesign --force --sign - {} \;
fi
scripts/bundle-ocr-macos.sh "$APP"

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
