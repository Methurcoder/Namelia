#!/bin/sh
# Bundle independent CPU OCR for macOS naming while Vision is cold.
set -eu
cd "$(dirname "$0")/.."
bundle="$1"
architecture="$(uname -m)"
case "$architecture" in
  arm64) sdk_sha=6478ac5d182990e36abedd86e6910feeeb2330bd04f9168b418e17fe6626e785 ;;
  x86_64) sdk_sha=485645184135679d2e85362f95f649692d53432286f6b72ed2f34519b5e3a5cb ;;
  *) echo "Unsupported macOS OCR architecture: $architecture" >&2; exit 1 ;;
esac

cache=dist/cache
mkdir -p "$cache"
work=$(mktemp -d "$cache/.ocr.XXXXXX")
trap 'rm -rf "$work"' EXIT
check() {
  printf '%s  %s\n' "$1" "$2" | shasum -a 256 -c - >/dev/null
}
fetch() {
  hash="$1"
  dest="$2"
  if [ -f "$dest" ] && check "$hash" "$dest" 2>/dev/null; then
    return
  fi
  curl -fsSL --retry 2 "$3" -o "$work/download"
  check "$hash" "$work/download"
  mv "$work/download" "$dest"
}

sdk="RapidOCRLite-SDK-macosx_$architecture-5.0.0a17"
fetch "$sdk_sha" "$cache/$sdk.tar.gz" \
  "https://github.com/RapidAI/RapidOCRLite/releases/download/v5.0.0a17/$sdk.tar.gz"
wheel=rapidocr-3.10.0-py3-none-any.whl
fetch 2fc34e26cd0f48514804a94f8832283039c7334076bff60768b1fed9ad068050 "$cache/$wheel" \
  "https://files.pythonhosted.org/packages/59/07/203065283bba0c5e9c10af3602dc25ab3e59ee54dc2d1d22c8faeabf5ed8/$wheel"
fetch c5fd0e8603d3df743355b546121e6fe0f4ef8ff455c5a85c1681fd3ae520e153 "$cache/PP-OCRv6-MODEL_LICENSES.md" \
  https://raw.githubusercontent.com/RapidAI/RapidOCR/v3.10.0/python/MODEL_LICENSES.md
tar -xzf "$cache/$sdk.tar.gz" -C "$work"
mkdir -p "$work/ocr" "$work/ocr-models"
for model in PP-OCRv6_det_small.onnx PP-OCRv6_rec_small.onnx; do
  unzip -p "$cache/$wheel" "rapidocr/models/$model" > "$work/ocr-models/$model"
done
check 090f04abcd9d9a7498bc4ebf677e4cb9bdce1fe4197ddb7e529f1ef44e1ff94f "$work/ocr-models/PP-OCRv6_det_small.onnx"
check 6f327246b50388f3c176ae304bd95767ea6dc0c9ae92153ef8cbe210b3c14884 "$work/ocr-models/PP-OCRv6_rec_small.onnx"
python3 scripts/extract-ocr-dictionary.py "$work/ocr-models/PP-OCRv6_rec_small.onnx" "$work/ocr-models/dictionary.txt"
check f7aa897ca828a4c7c9e2739c30f9161a33306d532f020bcdb91dcfb664a5507e "$work/ocr-models/dictionary.txt"

xcrun clang++ -O2 -std=c++17 -mmacosx-version-min=15.0 -I "$work/$sdk/include" \
  packaging/macos-ocr.cpp "$work/$sdk/lib/librapidocrlite.a" \
  -framework CoreGraphics -framework ImageIO -framework Foundation -framework Accelerate -framework Metal \
  -o "$work/ocr/namelia-ocr"
codesign --force --sign - "$work/ocr/namelia-ocr"

mkdir -p "$bundle/Contents/MacOS/ocr" "$bundle/Contents/Resources"
cp "$work/ocr/namelia-ocr" "$bundle/Contents/MacOS/ocr/"
ditto "$work/ocr-models" "$bundle/Contents/Resources/ocr-models"
cp "$work/$sdk/LICENSE" "$bundle/Contents/Resources/RapidOCRLite-LICENSE.txt"
cp "$work/$sdk/LICENSE-indra-ocr" "$bundle/Contents/Resources/Indra-OCR-LICENSE.txt"
cp "$cache/PP-OCRv6-MODEL_LICENSES.md" "$bundle/Contents/Resources/PP-OCRv6-MODEL_LICENSES.md"
