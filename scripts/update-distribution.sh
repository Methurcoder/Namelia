#!/bin/sh
# Fill the Homebrew cask and winget manifests with the version and the sha256 of dist/ zips.
#   scripts/update-distribution.sh 1.0.0
# Then: copy packaging/homebrew/namelia.rb to the tap repo (Casks/), and submit
# packaging/winget/*.yaml to microsoft/winget-pkgs (manifests/m/Methurcoder/Namelia/<version>/).
set -eu
cd "$(dirname "$0")/.."
v="${1:?usage: $0 VERSION}"
mac=dist/Namelia-macOS.zip
[ -f "$mac" ] || mac=dist/Namelia-macOS-Preview.zip
win=dist/Namelia-Windows-x64.zip
sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
cask=packaging/homebrew/namelia.rb
sed -i '' -e "s|^  version \".*\"|  version \"$v\"|" -e "s|^  sha256 \".*\"|  sha256 \"$(sha "$mac")\"|" \
  -e "s|/v#{version}/Namelia-macOS[-A-Za-z]*\.zip\"|/v#{version}/$(basename "$mac")\"|" "$cask"
for f in packaging/winget/*.yaml; do
  sed -i '' -e "s|^PackageVersion: .*|PackageVersion: $v|" \
    -e "s|releases/download/v[^/]*/|releases/download/v$v/|" "$f"
done
sed -i '' "s|InstallerSha256: .*|InstallerSha256: $(sha "$win" | tr a-f A-F)|" packaging/winget/Methurcoder.Namelia.installer.yaml
echo "cask: $(basename "$mac")  winget: $(basename "$win")  version $v"
