# serfa

Your team needs to choose when to publish its release notes. With Serfa,
describe the options in a JSON Schema, open the question in a browser, and read
the selected day from your terminal. Questions are immutable. Create a new one
if you need to change the options.

Serfa and its links are local to the machine where it runs. A question,
dashboard, or standalone page link grants access to its content. Keep those
links private. See the [security policy](SECURITY.md).

## Install

On macOS, use Homebrew to install the development build. The formula builds
Serfa from `main` and installs the agent skill. The stable channel is pending
its first release.

```sh
brew tap bapmau/serfa https://github.com/bapmau/serfa
brew install --HEAD serfa
```

Clone the repository to get the example files. If you already have a clone,
go to its root directory.

```sh
git clone https://github.com/bapmau/serfa.git
cd serfa
```

You can also build from the clone with Rust and Cargo.

```sh
cargo build --locked
export PATH="$PWD/target/debug:$PATH"
```

For an installation based on the Go prototype, see the [migration guide](docs/migration-go.md).

## Update

This repository is also the Homebrew tap. A `--HEAD` installation builds `main`.
After a change is merged, update the tap, rebuild Serfa, and restart the
service.

```sh
brew update
brew upgrade --fetch-HEAD serfa
brew services restart serfa
```

Use `--fetch-HEAD` so Homebrew checks for a newer commit. Restart the service
to use the new binary. `serfa --version` shows the installed commit as
`HEAD-<commit>`. The symlink in `~/.claude/skills/serfa` goes through
`opt/serfa`, which Homebrew updates to point to the new installation. New
sessions then load the updated skill.

## Quick start

The quick start takes less than three minutes after installation. Run it
from the repository root with a terminal, a browser, and a fresh SQLite
database. Keep the terminal open so the variables remain available.

1. Start Serfa on the example port with a private temporary directory.
   Wait for the `listening on` message.

   ```sh
   serfa_demo_dir="$(mktemp -d)"
   serfa_demo_addr=127.0.0.1:17777
   serfa serve --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db" &
   serfa_demo_pid=$!
   ```

2. Create the question with the [example schema](examples/quickstart/schema.json)
   and the [generic form](skills/serfa/page.html) included with Serfa.

   ```sh
   serfa ask q1 --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db" \
     --schema examples/quickstart/schema.json --page skills/serfa/page.html
   ```

3. Open the link printed on the `page:` line in your browser. The example uses
   French labels. Select **jeudi** (Thursday), click **Envoyer** (Submit), and
   check that **Réponse enregistrée.** appears.

4. Read the stored answer. The output includes `{"jour": "jeudi"}`. Open the
   link printed by `dashboard` to see the question and its status.

   ```sh
   serfa show q1 --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db"
   serfa dashboard --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db"
   ```

| Question page | Dashboard |
| --- | --- |
| ![Release notes form with a saved answer](examples/quickstart/question.png) | ![Dashboard with a question that has a valid answer](examples/quickstart/dashboard.png) |

By default, `serfa serve` listens at `http://127.0.0.1:7777` and uses
`~/.serfa/serfa.db`. With Homebrew, `brew services start serfa` starts the
service with the same defaults.

## Connect an MCP client

To use the tools from [Claude Code](https://code.claude.com/docs/en/mcp),
start Serfa with the default address and database, then register the MCP
server in your user configuration.

```sh
claude mcp add-json -s user serfa "{\"type\":\"http\",\"url\":\"http://127.0.0.1:7777/mcp\",\"headersHelper\":\"$(brew --prefix)/opt/serfa/bin/serfa mcp-headers\"}"
```

If you built with Cargo, replace `$(brew --prefix)/opt/serfa/bin/serfa` with the
absolute path to the binary.

In Claude Code, use `/mcp` to check the connection. The available tools are
`create_question {id, schema}`, `get_question {id}`, and `list_questions`.

The helper verifies the server at connection time and provides the
authentication header. Keep `127.0.0.1` in the URL. If you previously
registered Serfa with `--header` at user scope, remove that registration with
`claude mcp remove serfa -s user`, then run the command above.

## Publish a standalone HTML page

Serve the [example announcement](examples/quickstart/annonce.html) with the
quick start server. Open the link printed by `publish` to read it.

```sh
serfa publish annonces/notes --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db" \
  examples/quickstart/annonce.html
serfa pages annonces/ --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db"
```

The page stays in the database until you remove it. To include resources, list
their paths after the HTML file, relative to its directory. To remove the
page from the test instance, run the following command.

```sh
serfa unpublish annonces/notes --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db"
```

See [contract v4](docs/contract-v4.md).

When you finish the example, stop the server with `kill "$serfa_demo_pid"`.
The test database is in `$serfa_demo_dir`.

## Command line

The CLI verifies that the server holds the token before sending requests.
These examples use the default address and database.

```sh
serfa list                        # questions, newest first
serfa show q1                     # schema, answers, and page link
serfa list --json                 # machine-readable question objects
serfa answer q1 '{"jour":"jeudi"}' --comment "Ready to publish"
serfa answer q1                   # guided prompt in the terminal
serfa watch q1 --after 2
serfa dump ~/serfa-backup.db       # serfa restore loads a SQLite backup
```

The server keeps answers that fail validation with `valid: false` and their
errors. Each answer has a timestamp. See the [CLI reference](docs/cli.md) for
formats, exit codes, and commands. The HTTP and MCP interfaces are described
in [contract v3](docs/contract-v3.md) and [contract v4](docs/contract-v4.md).

## Agent skill

The [Serfa skill](skills/serfa/SKILL.md) explains how an agent creates a
question, uploads its page, and waits for an answer. After a Homebrew
installation, link the skill to Claude Code.

```sh
mkdir -p ~/.claude/skills
ln -sfn "$(brew --prefix)/opt/serfa/share/serfa/skills/serfa" ~/.claude/skills/serfa
```

From a clone, use `ln -sfn "$PWD/skills/serfa" ~/.claude/skills/serfa`.

## License

The [MIT license](LICENSE) covers the entire repository, including code,
examples, and media. The Cargo metadata declares the same license.
Copyright © 2026 BAPMAU SAS.
