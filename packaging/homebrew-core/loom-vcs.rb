class LoomVcs < Formula
  desc "Multi-agent native, local-first version control system"
  homepage "https://github.com/Wick-Lim/loom"
  url "https://github.com/Wick-Lim/loom/archive/refs/tags/v0.1.0.tar.gz"
  sha256 "0000000000000000000000000000000000000000000000000000000000000000"
  license any_of: ["MIT", "Apache-2.0"]
  head "https://github.com/Wick-Lim/loom.git", branch: "main"

  depends_on "rust" => :build

  deny_network_access!

  def fetch
    system "cargo", "fetch", *std_cargo_fetch_args
  end

  def install
    system "cargo", "install", *std_cargo_args(path: "crates/loom-cli")
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/loom --version")

    ENV["LOOM_IDLE_TIMEOUT_MS"] = "500"
    (testpath/"src").mkpath
    (testpath/"src/lib.rs").write <<~RUST
      pub fn greet() -> i32 {
          1
      }
    RUST

    init_json = JSON.parse(shell_output("#{bin}/loom --repo #{testpath} init --json"))
    refute_empty init_json["repo_id"]
    assert_path_exists testpath/".loom/config.toml"

    status_json = JSON.parse(shell_output("#{bin}/loom --repo #{testpath} status --json"))
    assert_equal 0, status_json["active_viewports"]
    assert_operator status_json["protocol_version"], :>=, 1
  end
end
