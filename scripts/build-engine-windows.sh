#!/bin/sh
# Build llama.cpp for the Windows release from macOS or Linux with mingw-w64: the published release plus the
# patches in packaging/llama.cpp (image encodings kept between search questions), laid out like the official
# win-cpu-x64 build (one ggml-cpu-*.dll per CPU generation, picked at run time; HTTPS through BoringSSL).
# Also builds the two tools Namelia uses once to merge its search adapter into the d1 weights
# (llama-export-lora.exe, llama-quantize.exe) as standalone static programs for any x86-64 CPU: llama.cpp
# builds export-lora only without run-time backend loading. The GCC runtime is linked in, so no MinGW DLLs ship.
# Output: dist/cache/llama-$LLAMA_TAG-namelia-bin-win-cpu-x64.zip
set -e
cd "$(dirname "$0")/.."
LLAMA_TAG="${LLAMA_TAG:-b12844}"
case "$LLAMA_TAG" in
  b12844) llama_commit=db1165480c214ae0634bb6ad8a6ddc3783f6022b ;;
  *) llama_commit="${LLAMA_COMMIT:?Set LLAMA_COMMIT to the commit of this LLAMA_TAG}" ;;
esac
CROSS="${CROSS:-x86_64-w64-mingw32}"
root=$(pwd)
src="dist/cache/llama.cpp-$LLAMA_TAG"
build="$src/build-win-x64"
tools="$src/build-win-x64-tools"
stage="$build/stage"
out="$root/dist/cache/llama-$LLAMA_TAG-namelia-bin-win-cpu-x64.zip"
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
# -muse-unaligned-vector-move: GCC cannot keep the Windows x64 stack 32-byte aligned, so spilled AVX registers
# would fault with aligned moves. -static links libstdc++, libgcc and winpthreads into each DLL and EXE
# (Windows system libraries stay DLLs; the modules share malloc through the C runtime), and
# -s drops symbol tables (the official build ships none either), and
# --exclude-libs keeps a DLL from exporting the runtime's own symbols to the next one it is linked with
# (not ALL: that also hides the import libraries of llama.cpp's own DLLs).
static_rt='-static -s -Wl,--exclude-libs,libgcc.a:libgcc_eh.a:libstdc++.a:libwinpthread.a'
cross="-DCMAKE_SYSTEM_NAME=Windows -DCMAKE_SYSTEM_PROCESSOR=x86_64
  -DCMAKE_C_COMPILER=$CROSS-gcc -DCMAKE_CXX_COMPILER=$CROSS-g++ -DCMAKE_RC_COMPILER=$CROSS-windres
  -DGGML_NATIVE=OFF -DGGML_OPENMP=OFF -DLLAMA_BUILD_TESTS=OFF -DLLAMA_BUILD_EXAMPLES=OFF -DCMAKE_BUILD_TYPE=Release"
jobs=$(sysctl -n hw.logicalcpu 2>/dev/null || nproc)
# shellcheck disable=SC2086
cmake -S "$src" -B "$build" $cross \
  -DCMAKE_C_FLAGS='-Wa,-muse-unaligned-vector-move' -DCMAKE_CXX_FLAGS='-Wa,-muse-unaligned-vector-move' \
  -DCMAKE_EXE_LINKER_FLAGS="$static_rt" -DCMAKE_SHARED_LINKER_FLAGS="$static_rt" -DCMAKE_MODULE_LINKER_FLAGS="$static_rt" \
  -DBUILD_SHARED_LIBS=ON -DGGML_BACKEND_DL=ON -DGGML_CPU_ALL_VARIANTS=ON -DLLAMA_BUILD_BORINGSSL=ON
cpu_variants=$(cmake --build "$build" --target help | sed -n 's/^\.\.\. \(ggml-cpu-[a-z0-9]*\).*/\1/p' | sort -u)
# shellcheck disable=SC2086
cmake --build "$build" --config Release -j "$jobs" --target llama-server $cpu_variants
# The merge tools: one static program each, plain x86-64 (they run once, for a few seconds).
# shellcheck disable=SC2086
cmake -S "$src" -B "$tools" $cross \
  -DCMAKE_EXE_LINKER_FLAGS='-static -s' -DBUILD_SHARED_LIBS=OFF -DGGML_BACKEND_DL=OFF \
  -DLLAMA_BUILD_SERVER=OFF -DLLAMA_OPENSSL=OFF
cmake --build "$tools" --config Release -j "$jobs" --target llama-export-lora llama-quantize
rm -rf "$stage" && mkdir -p "$stage"
cp "$build/bin/llama-server.exe" "$tools/bin/llama-export-lora.exe" "$tools/bin/llama-quantize.exe" "$stage/"
for dll in "$build"/bin/*.dll; do
  case "$(basename "$dll")" in
    llama-*-impl.dll) [ "$(basename "$dll")" != llama-server-impl.dll ] || cp "$dll" "$stage/" ;;
    *) cp "$dll" "$stage/" ;;
  esac
done
cp "$src/LICENSE" "$stage/LICENSE"
cp "$build/_deps/boringssl-src/LICENSE" "$stage/LICENSE-BoringSSL"
for f in "$stage"/*.exe "$stage"/*.dll; do
  if "$CROSS-objdump" -p "$f" | grep -qi 'DLL Name: lib\(stdc++\|gcc\|winpthread\|gomp\)'; then
    echo "$f still needs a MinGW runtime DLL" >&2
    exit 1
  fi
done
rm -f "$out"
(cd "$stage" && zip -q -9 -r "$out" .)
echo "built: $out"
