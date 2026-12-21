class Serfa < Formula
  desc "Question/answer server: ask over MCP (id + JSON Schema), answer over HTTP"
  homepage "https://github.com/bapmau/serfa"
  url "https://github.com/bapmau/serfa/releases/download/v0.1.1/serfa-0.1.1.tar.gz"
  sha256 "62991f3986fc5038ce5bdcd25066aaa91b5932c7dc8bb90715699e57baaf6697"
  license "MIT"
  head "https://github.com/bapmau/serfa.git", branch: "main"

  depends_on "rust" => :build

  def install
    # `serfa --version` prints the formula's version, read at compile time.
    ENV["SERFA_VERSION"] = version.to_s
    system "cargo", "install", *std_cargo_args(path: "server")

    # Preserve the relative links between the skill, contracts and references.
    pkgshare.install "skills"
    (pkgshare/"docs").install "docs/contract-v5.md", "docs/contract-v4.md", "docs/contract-v3.md",
                             "docs/contract-v2.md", "docs/contract-v1.md", "docs/cli.md", "docs/dashboard.md",
                             "docs/errors.md"
    (pkgshare/"docs/adr").install "docs/adr/0001-reecriture-rust.md"
  end

  def caveats
    <<~EOS
      Install the agent skill in Claude Code (the link follows brew upgrades):
        mkdir -p ~/.claude/skills
        ln -sfn #{opt_pkgshare}/skills/serfa ~/.claude/skills/serfa

      Connect the MCP server for every project, once serfa has started and created its token:
        claude mcp add-json -s user serfa '{"type":"http","url":"http://127.0.0.1:7777/mcp","headersHelper":"#{opt_bin}/serfa mcp-headers"}'
      Claude Code then runs `serfa mcp-headers` at each connection: it checks that the
      server holds your token before handing it over. One added with --header still
      works, without that check: run `claude mcp remove serfa -s user`, then the
      command above. Keep 127.0.0.1 in the URL: serfa mcp-headers refuses localhost.

      Coming from the Go POC: its `claude mcp add` sends no token and, made without
      `-s user`, shadows the one above in its project: run `claude mcp remove serfa -s local`
      in that project, then the command above. The Rust server starts
      from scratch in ~/.serfa/serfa.db; the POC's ~/.serfa/store.json can be deleted.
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

    assert_path_exists pkgshare/"skills/serfa/SKILL.md"
    assert_path_exists pkgshare/"skills/serfa/page.html"
    assert_path_exists pkgshare/"skills/serfa/briefing.html"
    assert_path_exists pkgshare/"skills/serfa/briefing.json"
    assert_path_exists pkgshare/"docs/contract-v5.md"
    assert_path_exists pkgshare/"docs/contract-v4.md"
    assert_path_exists pkgshare/"docs/contract-v3.md"
    assert_path_exists pkgshare/"docs/contract-v2.md"
    assert_path_exists pkgshare/"docs/contract-v1.md"
    assert_path_exists pkgshare/"docs/cli.md"
    assert_path_exists pkgshare/"docs/dashboard.md"
    assert_path_exists pkgshare/"docs/errors.md"
    assert_path_exists pkgshare/"docs/adr/0001-reecriture-rust.md"
  end
end
