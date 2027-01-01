class Dial < Formula
  desc "Local-first coding agent harness"
  homepage "https://github.com/KiidxAtlas/dial"
  version "0.4.16"
  on_macos do
    on_arm do
      url "https://github.com/KiidxAtlas/dial/releases/download/v#{version}/dial-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "53fbe04fd2d095381d26142e67a6581429c3bf05098e2708d79ed1bd2818775e"
    end
    on_intel do
      url "https://github.com/KiidxAtlas/dial/releases/download/v#{version}/dial-v#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "f1c0ab3efc42a46f8b910a27d53a786aa29df0ccbf62b7be3a8e819c465fe04a"
    end
  end
  on_linux do
    on_arm do
      url "https://github.com/KiidxAtlas/dial/releases/download/v#{version}/dial-v#{version}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "8617c36dd12588736e7036ef9144e6ff4e66771e6b821626d5de14c721cd8924"
    end
    on_intel do
      url "https://github.com/KiidxAtlas/dial/releases/download/v#{version}/dial-v#{version}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "b49aeb1c1bbfbfe8524f39ac63fe07c4d75163b977e816e71a1fab54f395bc84"
    end
  end

  def install
    bin.install "dial"
    share.install "LICENSE", "README.md", "THIRD_PARTY_NOTICES", "Silver.LICENSE", "Unscii.LICENSE"
    # Older release archives do not carry both bundled interpreters.
    share.install Dir["LICENSE.node", "LICENSE.python"]
    generate_completions_from_executable(bin/"dial", "completions")
    # `dial man` first shipped in 0.4.14.
    if version >= "0.4.14"
      system bin/"dial", "man", "--dir", buildpath/"man"
      man1.install Dir[buildpath/"man/*.1"]
    end
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/dial --version")
  end
end
