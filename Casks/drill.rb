cask "drill" do
  version "2.0.0,46863507294-2"
  sha256 "6f7653e96aca0b1b455e6efe3f3c48de01d4a48386cfc6e0ede5d4487ab3fbff"

  url "https://github.com/yatima1460/Drill/releases/download/rust-release-#{version.csv.second}/Drill-macos-arm64.dmg"
  name "Drill"
  desc "File search without indexing"
  homepage "https://drill.software/"

  depends_on arch: :arm64
  depends_on macos: :ventura

  app "Drill.app"
end
