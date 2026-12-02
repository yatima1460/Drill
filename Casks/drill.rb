cask "drill" do
  version "2.0.0,46852330334-1"
  sha256 "568a09704baa75a18ab3a2f2d9bbdd98bc2444900797b465e84ca7f8c8a14cd3"

  url "https://github.com/yatima1460/Drill/releases/download/rust-release-#{version.csv.second}/Drill-macos-arm64.dmg"
  name "Drill"
  desc "File search without indexing"
  homepage "https://drill.software/"

  depends_on arch: :arm64
  depends_on macos: :ventura

  app "Drill.app"
end
