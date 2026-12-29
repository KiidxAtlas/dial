class Dial < Formula
  desc "Local-first coding agent harness"
  homepage "https://github.com/KiidxAtlas/dial"
  version "0.4.15"
  on_macos do
    on_arm do
      url "https://github.com/KiidxAtlas/dial/releases/download/v#{version}/dial-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "f7f3cb750c25b1331b856b1d00f7c050b54776295f7ce94317794b0edaa2f161"
    end
    on_intel do
      url "https://github.com/KiidxAtlas/dial/releases/download/v#{version}/dial-v#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "3130182976cd4e51c925407ecb20a14f108a026992545b971e92d42dcb8f8936"
    end
  end
  on_linux do
    on_arm do
      url "https://github.com/KiidxAtlas/dial/releases/download/v#{version}/dial-v#{version}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "6a9c124aadcd67c0bbde2f9e9e8579e60e5557ba9e00460316a41bcf39ccb9b1"
    end
    on_intel do
      url "https://github.com/KiidxAtlas/dial/releases/download/v#{version}/dial-v#{version}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "33bd33edb9f0c1fd68cae9cb590f80d43616dcf1828143c7930eb367b7ec5b1c"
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
