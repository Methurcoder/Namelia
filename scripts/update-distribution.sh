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
sha() {
    result=$(shasum -a 256 "$1") || return
    digest=${result%% *}
    case $digest in *[!0-9a-f]*|'') return 1 ;; esac
    [ "${#digest}" -eq 64 ] || return 1
    printf '%s\n' "$digest"
}
mac_sha=$(sha "$mac")
win_sha=$(sha "$win")
win_sha=$(printf '%s' "$win_sha" | tr a-f A-F)
cask=packaging/homebrew/namelia.rb
sed -i '' -e "s|^  version \".*\"|  version \"$v\"|" -e "s|^  sha256 \".*\"|  sha256 \"$mac_sha\"|" \
  -e "s|/v#{version}/Namelia-macOS[-A-Za-z]*\.zip\"|/v#{version}/$(basename "$mac")\"|" "$cask"
for f in packaging/winget/*.yaml; do
  sed -i '' -e "s|^PackageVersion: .*|PackageVersion: $v|" \
    -e "s|releases/download/v[^/]*/|releases/download/v$v/|" "$f"
done
sed -i '' "s|InstallerSha256: .*|InstallerSha256: $win_sha|" packaging/winget/Methurcoder.Namelia.installer.yaml
echo "cask: $(basename "$mac")  winget: $(basename "$win")  version $v"
