class Pitwall < Formula
  desc "Watch programs, memory, heat and ports, and stop what you do not need"
  homepage "https://ibizabroker.github.io/pitwall/"
  url "https://github.com/ibizabroker/pitwall/releases/download/v@version@/pitwall-@version@-aarch64-apple-darwin.tar.gz"
  sha256 "@aarch64-apple-darwin@"
  license "MIT"

  livecheck do
    url :stable
    strategy :github_latest
  end

  on_macos do
    depends_on arch: :arm64
    depends_on macos: :sequoia
  end

  on_linux do
    on_intel do
      url "https://github.com/ibizabroker/pitwall/releases/download/v@version@/pitwall-@version@-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "@x86_64-unknown-linux-gnu@"
    end
    on_arm do
      url "https://github.com/ibizabroker/pitwall/releases/download/v@version@/pitwall-@version@-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "@aarch64-unknown-linux-gnu@"
    end
  end

  def install
    bin.install "pitwall"
    doc.install "THIRD_PARTY.md", "THIRD_PARTY_LICENCES.txt"
  end

  test do
    assert_equal "pitwall #{version}", shell_output("#{bin}/pitwall --version").chomp
    assert_match '"schema":1', shell_output("#{bin}/pitwall --json --no-daemon")
  end
end
