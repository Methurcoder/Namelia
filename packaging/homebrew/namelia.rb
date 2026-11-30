# Homebrew cask for a personal tap (github.com/Methurcoder/homebrew-tap → Casks/namelia.rb):
#   brew install --cask methurcoder/tap/namelia
# scripts/update-distribution.sh fills in version and sha256 from dist/.
cask "namelia" do
  version "1.0.0"
  sha256 "REPLACE_WITH_SHA256"

  url "https://github.com/Methurcoder/Namelia/releases/download/v#{version}/Namelia-macOS-Preview.zip"
  name "Namelia"
  desc "Local AI that names and finds images, videos, PDFs and recordings"
  homepage "https://namelia.arils.jp/"

  depends_on arch: :arm64
  depends_on macos: ">= :sequoia"

  app "Namelia.app"
  binary "#{appdir}/Namelia.app/Contents/MacOS/namelia-engine", target: "namelia"

  uninstall quit: "dev.namelia.Namelia"

  zap trash: [
    "~/Library/Application Support/Namelia",
    "~/Library/LaunchAgents/dev.namelia.agent.plist",
  ]
end
