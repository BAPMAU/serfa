class Serfa < Formula
  desc "Let an agent ask a person a question and read the answer as JSON"
  homepage "https://github.com/bapmau/serfa"
  url "https://github.com/bapmau/serfa/releases/download/v0.2.0/serfa-0.2.0.tar.gz"
  sha256 "8011b5c25bbf1879c0824748075a7e8e8508a63c21ddc41354c98b4a6e34e82f"
  license "MIT"
  head "https://github.com/bapmau/serfa.git", branch: "main"

  depends_on "rust" => :build

  def install
    # `serfa --version` prints the formula's version, read at compile time.
    ENV["SERFA_VERSION"] = version.to_s
    system "cargo", "install", *std_cargo_args(path: "server")

    # The files link to one another: tools/links/installed.sh fails if one is missing.
    pkgshare.install "skills", "GLOSSARY.md", "SECURITY.md"
    (pkgshare/"docs").install Dir["docs/contract-v*.md"], "docs/cli.md", "docs/dashboard.md", "docs/errors.md",
                              "docs/linux.md", "docs/tailscale.md"
    (pkgshare/"docs/adr").install "docs/adr/0001-reecriture-rust.md"
  end

  def caveats
    <<~EOS
      Install the agent skill in Claude Code (the link follows brew upgrades):
        mkdir -p ~/.claude/skills
        ln -sfn #{opt_pkgshare}/skills/serfa ~/.claude/skills/serfa

      Agents use the `serfa` command. Since 0.2.0, serfa no longer speaks MCP. If you
      registered it as an MCP server, remove it:
        claude mcp remove serfa -s user

      Coming from the Go POC: run `claude mcp remove serfa -s local` in the project where it
      was added. The Rust server starts from scratch in ~/.serfa/serfa.db; the POC's
      ~/.serfa/store.json can be deleted.
    EOS
  end

  service do
    run [opt_bin/"serfa", "serve"]
    keep_alive true
    log_path var/"log/serfa.log"
    error_log_path var/"log/serfa.log"
  end

  test do
    installed_version = shell_output("#{bin}/serfa --version").strip
    if head?
      assert_match(/\AHEAD(?:-[0-9a-f]+)?\z/, installed_version)
    else
      assert_equal version.to_s, installed_version
    end

    skill = pkgshare/"skills/serfa/SKILL.md"
    assert_path_exists skill
    # The contract to read is the one the installed skill links to.
    contracts = skill.read.scan(%r{\((\.\./\.\./docs/contract-v\d+\.md)\)}).flatten
    refute_empty contracts
    contracts.each { |contract| assert_path_exists skill.dirname/contract }
    assert_path_exists pkgshare/"skills/serfa/page.html"
    assert_path_exists pkgshare/"skills/serfa/briefing.html"
    assert_path_exists pkgshare/"skills/serfa/briefing.json"
    assert_path_exists pkgshare/"SECURITY.md"
    assert_path_exists pkgshare/"docs/cli.md"
    assert_path_exists pkgshare/"docs/dashboard.md"
    assert_path_exists pkgshare/"docs/errors.md"
    assert_path_exists pkgshare/"docs/linux.md"
    assert_path_exists pkgshare/"docs/tailscale.md"
    assert_path_exists pkgshare/"docs/adr/0001-reecriture-rust.md"
  end
end
