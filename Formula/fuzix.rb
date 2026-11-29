class Fuzix < Formula
  desc "Modern native CLI developer tool and SDK for FUZIX OS"
  homepage "https://github.com/notKitory/fuzix-sh"
  version "0.2.0"
  revision 1

  on_macos do
    depends_on arch: :arm64
    url "https://github.com/notKitory/fuzix-sh/releases/download/prebuilt-latest/fuzix-cli-darwin-arm64.tar.gz"
  end

  on_linux do
    if Hardware::CPU.arm?
      url "https://github.com/notKitory/fuzix-sh/releases/download/prebuilt-latest/fuzix-cli-linux-arm64.tar.gz"
    else
      url "https://github.com/notKitory/fuzix-sh/releases/download/prebuilt-latest/fuzix-cli-linux-amd64.tar.gz"
    end
  end

  def install
    bin.install "fuzix"
  end

  test do
    assert_match "Modern native CLI developer tool", shell_output("#{bin}/fuzix --help")
  end
end
