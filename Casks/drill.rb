cask "drill" do
  version "2.0.0,46757335197-1"
  sha256 "16983d4c1558b9eac655d553ff46e56d1d8c597f5b89dde33e8401890ff96ae1"

  url "https://github.com/yatima1460/Drill/releases/download/rust-release-#{version.csv.second}/Drill-macos-arm64.dmg"
  name "Drill"
  desc "File search without indexing"
  homepage "https://drill.software/"

  depends_on arch: :arm64
  depends_on macos: :ventura

  app "Drill.app"
end
