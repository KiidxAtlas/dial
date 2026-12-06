cask "dial-desktop" do
  arch arm: "aarch64", intel: "x64"

  version "0.4.4"
  sha256 arm:   "4b98d09e99d0ce779ecb731d31ff113814e26d0ec3040db4c6eda188ea9d36c1",
         intel: "70a97b2b48577f6e66aa50154c0e5fe92369da61c7525401aa513297c0941bf3"

  url "https://github.com/KiidxAtlas/dial/releases/download/desktop-v#{version}/Dial_#{arch}.app.tar.gz"
  name "Dial Desktop"
  desc "Native desktop app for Dial, the local-first AI coding agent"
  homepage "https://dial.rootatlas.dev/"

  depends_on macos: ">= :ventura"
  depends_on formula: "kiidxatlas/dial/dial"

  app "Dial.app"

  postflight do
    system_command "/usr/bin/xattr",
                   args: ["-dr", "com.apple.quarantine", "#{appdir}/Dial.app"],
                   must_succeed: false
  end

  zap trash: [
    "~/Library/Application Support/dev.dial.desktop",
    "~/Library/Caches/dev.dial.desktop",
    "~/Library/Logs/dev.dial.desktop",
    "~/Library/Preferences/dev.dial.desktop.plist",
    "~/Library/Saved Application State/dev.dial.desktop.savedState",
  ]

  caveats <<~EOS
    Dial Desktop is currently ad-hoc signed on macOS; quarantine attributes are cleared on install.
  EOS
end
