cask "drill" do
  version "2.0.0,46730269355-1"
  sha256 "d4c592486de17ac326ec6e578cd944ccd51eb5bd913a2968261c47bf78938bb5"

  url "https://github.com/yatima1460/Drill/releases/download/rust-release-#{version.csv.second}/Drill-macos-arm64.dmg"
  name "Drill"
  desc "File search without indexing"
  homepage "https://drill.software/"

  depends_on arch: :arm64
  depends_on macos: :ventura

  app "Drill.app"
end
