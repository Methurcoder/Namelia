#!/bin/sh
# Build the Windows release zip from macOS (mingw-w64) or Linux.
#   dist/Namelia-Windows-x64.zip
#     Namelia.exe        desktop app (tray, search, rename, settings)
#     namelia-cli.exe    command line (NTFS is case-insensitive: not "namelia.exe")
#     llama/             llama.cpp CPU build (runs on RAM only; no GPU needed): b12844 built from source with
#                        packaging/llama.cpp patches by scripts/build-engine-windows.sh, plus the adapter-merge tools.
#                        NAMELIA_OFFICIAL_LLAMA=1 bundles the official release instead (no image reuse, adapter via --lora).
set -e
cd "$(dirname "$0")/.."
LLAMA_TAG="${LLAMA_TAG:-b12844}"   # needs /v1/systemone (llama.cpp >= v1.0.0)
TARGET="${TARGET:-x86_64-pc-windows-gnu}"
OUT=dist/Namelia-Windows-x64
RELEASE_DIR="${CARGO_TARGET_DIR:-target}/$TARGET/release"
ADAPTER="${NAMELIA_450M_OCR_ADAPTER:-packaging/models/namelia-450m-ocr-role-lora.gguf}"
DECISION_ADAPTER="${NAMELIA_D1_JA_VISUAL_ADAPTER:-packaging/models/namelia-d1-ja-visual-lora.gguf}"
test -f "$ADAPTER"
test -f "$DECISION_ADAPTER"
cargo build --locked --release --target "$TARGET" --features gui --bin namelia-gui
cargo build --locked --release --target "$TARGET" --no-default-features --bin namelia
rm -rf "$OUT" && mkdir -p "$OUT/llama" dist/cache
cp "$RELEASE_DIR/namelia-gui.exe" "$OUT/Namelia.exe"
cp "$RELEASE_DIR/namelia.exe" "$OUT/namelia-cli.exe"

# Bundle the trained adapters next to the Windows executables.
cp "$ADAPTER" "$OUT/namelia-450m-ocr-role-lora.gguf"
cp "$DECISION_ADAPTER" "$OUT/namelia-d1-ja-visual-lora.gguf"
cp packaging/models/LFM-OPEN-LICENSE.txt "$OUT/LFM-OPEN-LICENSE.txt"
if [ "${NAMELIA_OFFICIAL_LLAMA:-}" = 1 ]; then
  ZIP="dist/cache/llama-$LLAMA_TAG-bin-win-cpu-x64.zip"
  [ -f "$ZIP" ] || curl -fL -o "$ZIP" "https://github.com/ggml-org/llama.cpp/releases/download/$LLAMA_TAG/llama-$LLAMA_TAG-bin-win-cpu-x64.zip"
else
  ZIP="dist/cache/llama-$LLAMA_TAG-namelia-bin-win-cpu-x64.zip"
  [ -f "$ZIP" ] || LLAMA_TAG="$LLAMA_TAG" scripts/build-engine-windows.sh
fi
unzip -q -o "$ZIP" -d "$OUT/llama"
# The server, the two tools that merge the search adapter into d1 once, and their libraries.
find "$OUT/llama" -maxdepth 1 -name '*.exe' ! -name 'llama-server.exe' ! -name 'llama-export-lora.exe' ! -name 'llama-quantize.exe' -delete
find "$OUT/llama" -maxdepth 1 -name 'llama-*-impl.dll' ! -name 'llama-server-impl.dll' ! -name 'llama-quantize-impl.dll' -delete
[ ! -f "$OUT/llama/LICENSE-BoringSSL" ] || mv "$OUT/llama/LICENSE-BoringSSL" "$OUT/llama/LICENSE-BoringSSL.txt"
# Namelia.exe, namelia-cli.exe and the source-built llama folder are MinGW builds with the runtime linked in.
cp packaging/windows/LICENSE-mingw-w64.txt packaging/windows/LICENSE-winpthreads.txt "$OUT/"
cp packaging/THIRD_PARTY_NOTICES.txt "$OUT/THIRD_PARTY_NOTICES.txt"
cp packaging/README-Windows.txt "$OUT/README.txt"
cp LICENSE "$OUT/LICENSE.txt"
python3 scripts/package-update.py --mark-windows "$OUT"
rm -f dist/Namelia-Windows-x64.zip
(cd dist && zip -q -9 -r Namelia-Windows-x64.zip Namelia-Windows-x64)
ls -la dist/Namelia-Windows-x64.zip
