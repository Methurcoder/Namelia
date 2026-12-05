#!/bin/sh
# Build llama.cpp for Namelia.app from source: the published release plus the patches in packaging/llama.cpp
# (image encodings kept between search questions), with the options of the official macOS arm64 release.
# Also builds the two tools Namelia uses once to merge its search adapter into the d1 weights
# (llama-export-lora, llama-quantize), so each search question skips the adapter's extra matrix products.
# Output: dist/cache/llama-$LLAMA_TAG-namelia-bin-macos-arm64.tar.gz
set -e
cd "$(dirname "$0")/.."
LLAMA_TAG="${LLAMA_TAG:-b12844}"
case "$LLAMA_TAG" in
  b12844) llama_commit=db1165480c214ae0634bb6ad8a6ddc3783f6022b ;;
  *) llama_commit="${LLAMA_COMMIT:?Set LLAMA_COMMIT to the commit of this LLAMA_TAG}" ;;
esac
root=$(pwd)
src="dist/cache/llama.cpp-$LLAMA_TAG"
out="dist/cache/llama-$LLAMA_TAG-namelia-bin-macos-arm64.tar.gz"
mkdir -p dist/cache
if [ ! -d "$src/.git" ]; then
  git clone --quiet --depth 1 --branch "$LLAMA_TAG" https://github.com/ggml-org/llama.cpp.git "$src"
fi
if [ "$(git -C "$src" rev-parse HEAD)" != "$llama_commit" ]; then
  echo "llama.cpp $LLAMA_TAG is not at the expected commit $llama_commit" >&2
  exit 1
fi
git -C "$src" checkout --quiet -- .
for patch in "$root"/packaging/llama.cpp/*.patch; do
  git -C "$src" apply "$patch"
done
cmake -S "$src" -B "$src/build" \
  -DGGML_METAL_EMBED_LIBRARY=ON -DCMAKE_OSX_DEPLOYMENT_TARGET=13.3 \
  -DCMAKE_INSTALL_RPATH='@loader_path' -DCMAKE_BUILD_WITH_INSTALL_RPATH=ON \
  -DLLAMA_BUILD_BORINGSSL=ON -DLLAMA_BUILD_TESTS=OFF -DLLAMA_BUILD_EXAMPLES=OFF \
  -DCMAKE_BUILD_TYPE=Release
cmake --build "$src/build" --config Release -j "$(sysctl -n hw.logicalcpu)" \
  --target llama-server llama-export-lora llama-quantize
cp "$src/LICENSE" "$src/build/bin/"
# HTTPS for model downloads is BoringSSL, linked in as in the official build.
cp "$src/build/_deps/boringssl-src/LICENSE" "$src/build/bin/LICENSE-BoringSSL"
tar -czf "$out" -C "$src/build/bin" .
echo "built: $out"
