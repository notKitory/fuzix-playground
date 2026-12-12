class Fuzix < Formula
  desc "Modern native CLI developer tool and SDK for FUZIX OS"
  homepage "https://github.com/notKitory/fuzix-sh"
  url "https://github.com/notKitory/fuzix-sh/archive/4d35a232b8bb1771923910eda5e1dd0eb3506885.tar.gz"
  sha256 "9baba7dc4ee4e94952aa5edaadb3f9250ae040cd0267c571b4f6d707a5bec9fb"
  version "0.2.0"
  revision 2
  head "https://github.com/notKitory/fuzix-sh.git", branch: "main"

  depends_on "rust" => :build

  on_macos do
    depends_on arch: :arm64
  end

  def install
    args = std_cargo_args
    # The pinned 0.2.0 snapshot predates the checked-in lockfile.
    args.delete("--locked") unless File.exist?("Cargo.lock")
    system "cargo", "install", *args
  end

  test do
    assert_match "Modern native CLI developer tool", shell_output("#{bin}/fuzix --help")
  end
end
