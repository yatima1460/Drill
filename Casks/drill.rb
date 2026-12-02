cask "drill" do
  version "2.0.0,46880193095-1"
  sha256 "e90ca0e918d2204842056ef44a4d586f993244af330352934b382b1fe57f7751"

  url "https://github.com/yatima1460/Drill/releases/download/rust-release-#{version.csv.second}/Drill-macos-arm64.dmg"
  name "Drill"
  desc "File search without indexing"
  homepage "https://drill.software/"

  depends_on arch: :arm64
  depends_on macos: :ventura

  app "Drill.app"
end
