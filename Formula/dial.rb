class Dial < Formula
  desc "Local-first coding agent harness"
  homepage "https://github.com/KiidxAtlas/dial"
  version "0.4.12"
  on_macos do
    on_arm do
      url "https://github.com/KiidxAtlas/dial/releases/download/v#{version}/dial-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "27d0ece68b998f4855df8df5167faaafc1a1e05a7834a581f2c143ca60b9dd1b"
    end
    on_intel do
      url "https://github.com/KiidxAtlas/dial/releases/download/v#{version}/dial-v#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "47536bed3c1c3e72b257d8a8521d1d441e9b92b954a2ee4c1afbeb8e4386cc8f"
    end
  end
  on_linux do
    on_arm do
      url "https://github.com/KiidxAtlas/dial/releases/download/v#{version}/dial-v#{version}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "375e210870235962f5716ec7b5a4847aabeffaf9f01b9b4fa562b06a7e5d0e73"
    end
    on_intel do
      url "https://github.com/KiidxAtlas/dial/releases/download/v#{version}/dial-v#{version}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "1562d9837e52de2feed0bf47a0e918c6489cd6a2fea433b0b8927afec68d94a5"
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
