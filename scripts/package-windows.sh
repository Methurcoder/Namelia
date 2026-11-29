#!/bin/sh
# Build the Windows release zip from macOS (mingw-w64) or Linux.
#   dist/Namelia-Windows-x64.zip
#     Namelia.exe        desktop app (tray, search, rename, settings)
#     namelia-cli.exe    command line (NTFS is case-insensitive: not "namelia.exe")
#     llama/             llama.cpp CPU build (runs on RAM only; no GPU needed)
set -e
cd "$(dirname "$0")/.."
LLAMA_TAG="${LLAMA_TAG:-b12844}"   # needs /v1/systemone (llama.cpp >= v1.0.0)
TARGET="${TARGET:-x86_64-pc-windows-gnu}"
OUT=dist/Namelia-Windows-x64
cargo build --release --target "$TARGET" --features gui --bins
rm -rf "$OUT" && mkdir -p "$OUT/llama" dist/cache
cp "target/$TARGET/release/namelia-gui.exe" "$OUT/Namelia.exe"
cp "target/$TARGET/release/namelia.exe" "$OUT/namelia-cli.exe"
ZIP="dist/cache/llama-$LLAMA_TAG-bin-win-cpu-x64.zip"
[ -f "$ZIP" ] || curl -fL -o "$ZIP" "https://github.com/ggml-org/llama.cpp/releases/download/$LLAMA_TAG/llama-$LLAMA_TAG-bin-win-cpu-x64.zip"
unzip -q -o "$ZIP" -d "$OUT/llama"
# Only the server and its libraries are needed.
find "$OUT/llama" -maxdepth 1 -name '*.exe' ! -name 'llama-server.exe' -delete
find "$OUT/llama" -maxdepth 1 -name 'llama-*-impl.dll' ! -name 'llama-server-impl.dll' -delete
cp packaging/THIRD_PARTY_NOTICES.txt "$OUT/THIRD_PARTY_NOTICES.txt"
cp packaging/README-Windows.txt "$OUT/README.txt"
[ -f LICENSE ] && cp LICENSE "$OUT/LICENSE.txt"
rm -f dist/Namelia-Windows-x64.zip
(cd dist && zip -qr Namelia-Windows-x64.zip Namelia-Windows-x64)
ls -la dist/Namelia-Windows-x64.zip
