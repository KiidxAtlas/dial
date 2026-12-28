class Dial < Formula
  desc "Local-first coding agent harness"
  homepage "https://github.com/KiidxAtlas/dial"
  version "0.4.14"
  on_macos do
    on_arm do
      url "https://github.com/KiidxAtlas/dial/releases/download/v#{version}/dial-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "08e6e7724d765f96ca178b31a398076d5add4f343d89fd13cf6c124027b00182"
    end
    on_intel do
      url "https://github.com/KiidxAtlas/dial/releases/download/v#{version}/dial-v#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "798149d2e4d0b2a2d395b5979d9e8fb6d61024cde758ef2eed090263acee79f0"
    end
  end
  on_linux do
    on_arm do
      url "https://github.com/KiidxAtlas/dial/releases/download/v#{version}/dial-v#{version}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "5f639a325132d6870bce20dc868732592757210474f307930c3273ccad17f58a"
    end
    on_intel do
      url "https://github.com/KiidxAtlas/dial/releases/download/v#{version}/dial-v#{version}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "5516f48087f002f164a7d252860a6a24d3f8dfa02a6d49f0616df9a4e8782f90"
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
