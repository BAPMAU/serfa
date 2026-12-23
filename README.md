# Serfa

Serfa lets an AI agent or script ask a person for a decision in a browser and
read the answer as JSON. The workflow and browser connect to Serfa on the same
machine.

## Why Serfa?

A workflow might need someone to choose a rollout plan or provide a missing
setting before it can continue. The person needs enough context to decide,
and the workflow needs a result it can use even if it resumes in a later
session.

- **Give the person context.** Use a form generated from a JSON Schema or
  include explanations and tradeoffs on a custom HTML page.
- **Resume with the answer.** Serfa checks the submitted data against the
  schema and saves the question, answer, and validation result in local
  SQLite. A script can wait for a reply or read saved answers from the
  command line.

A question defines what answers Serfa expects. Its optional question page
lets a person respond in the browser. The dashboard lists questions and
links to their pages. A standalone page publishes HTML and assets at its
own URL without creating a question.

[Try the quick start](#quick-start) to submit a decision and read it back as JSON.

## Install

Clone the repository to build from source or get the quick start files.

```sh
git clone https://github.com/bapmau/serfa.git
cd serfa
```

### Homebrew on macOS

The Homebrew formula installs the stable release and the agent skill.

```sh
brew tap bapmau/serfa https://github.com/bapmau/serfa
brew install serfa
```

If Homebrew asks you to trust the formula, review
[`Formula/serfa.rb`](Formula/serfa.rb), run
`brew trust --formula bapmau/serfa/serfa`, then repeat the installation command.

To install a released version with Cargo, follow the
[tagged source instructions](docs/release.md#install-from-the-tag-with-cargo).
Use `brew install --HEAD serfa` to build the development version from `main`.

### Linux

Releases after 0.1.1 include static archives for x86_64 and aarch64, with a
systemd user service and the agent skill. The [Linux guide](docs/linux.md)
covers installation, updates, removal, and access from another computer
through an SSH tunnel.

### Build from source

With [Rust and Cargo](https://rustup.rs/) installed, run these commands from
the repository root.

```sh
cargo build --locked
export PATH="$PWD/target/debug:$PATH"
```

## Quick start

Try a release decision with a terminal and a browser. Use the CLI to ask
when to publish the release notes, choose a day in the browser, and read
the result in the terminal.

Run the commands from the repository root in the same terminal. This
example uses a fresh database.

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
   check that **Réponse enregistrée.** (Answer saved) appears.

4. Read the stored answer in the same format a script would use.

   ```sh
   serfa show q1 --json --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db"
   ```

   The question object includes an `answers` array. The submitted answer
   contains `"answer": {"jour": "jeudi"}` and `"valid": true`. The workflow
   can use that value to continue.

5. To see the question and its status in the dashboard, open the link from
   this command.

   ```sh
   serfa dashboard --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db"
   ```

| Question page | Dashboard |
| --- | --- |
| ![Release notes form with a saved answer](examples/quickstart/question.png) | ![Dashboard with the answered question, just reopened, and the message to paste to its agent](examples/quickstart/dashboard.png) |

You can also add another answer from the terminal while the demo runs.

```sh
serfa answer q1 '{"jour":"jeudi"}' --comment "Ready to publish" \
  --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db"
```

When you finish, stop the demo with `kill "$serfa_demo_pid"`. To try
[serving a standalone HTML page](#publish-a-standalone-html-page), leave it
running and follow that example first.

## Run Serfa locally

`serfa serve` runs in the foreground. With Homebrew, use
`brew services start serfa` to run it in the background. On Linux, use the
[systemd user service](docs/linux.md#install). They default to
`http://127.0.0.1:7777` and `~/.serfa/serfa.db`.

A question, dashboard, or standalone page link grants access to its content.
Keep these links private. See the [security policy](SECURITY.md) for what each
link opens and the [CLI reference](docs/cli.md#dump-file-and-restore-file-23)
for SQLite backups and restores.

## Connect an MCP client

Serfa also supports the Model Context Protocol (MCP). To connect
[Claude Code](https://code.claude.com/docs/en/mcp), start Serfa with the
default address and database, then register the MCP server in your user
configuration.

```sh
claude mcp add-json -s user serfa "{\"type\":\"http\",\"url\":\"http://127.0.0.1:7777/mcp\",\"headersHelper\":\"$(brew --prefix)/opt/serfa/bin/serfa mcp-headers\"}"
```

If you built with Cargo, replace `$(brew --prefix)/opt/serfa/bin/serfa` with the
absolute path to the binary. The [Linux guide](docs/linux.md#install) gives the
command for the archive installation.

In Claude Code, use `/mcp` to check the connection. Serfa exposes five tools.
A `?` marks an optional argument.

| Tool | Arguments | Purpose |
| --- | --- | --- |
| `create_question` | `id`, `schema`, `supersedes?`, `follows?` | Create a question, and optionally replace or follow others |
| `get_question` | `id` | Read a question with its answers, closure, and links |
| `list_questions` | | List the questions |
| `close_question` | `id`, `reason`, `superseded_by?`, `comment?` | Close a question as `cancelled` or `superseded` |
| `link_question` | `id`, `follows` | Record that a question follows others |

See [contract v5](docs/contract-v5.md#mcp-tools) for the results and errors.

The helper verifies the server at connection time and provides the
authentication header. Keep `127.0.0.1` in the URL. If you previously
registered Serfa with `--header` at user scope, remove that registration with
`claude mcp remove serfa -s user`, then run the command above.

## Publish a standalone HTML page

You can also serve a report or demonstration that only needs to be viewed.
Use the running quick start server to serve the
[example announcement](examples/quickstart/annonce.html). Open the link
printed by `publish` to read it.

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

See the [standalone page contract](docs/contract-v4.md).

When you finish the example, stop the server with `kill "$serfa_demo_pid"`.

## Command line

Use `serfa list` to find questions, `serfa show <id>` to read one, and
`serfa watch <id> --json` to stream its answers as they arrive.
For [bounded agent waits](docs/cli.md#bounded-waits-for-agents), add
`--cycle 1` to return on the first answer, on closure (exit `8`), or after
55 minutes of silence.

Use `serfa answer <id> <json>` to submit an answer, or `serfa answer <id> -`
to read the JSON from standard input. Add `--comment` to explain it.

To change a question's schema, create a question with a new ID. With
`serfa ask <new-id> --schema <file> --supersedes <id>`, it also closes the
old one. Use `serfa close <id>` to cancel a question nobody needs answered, and
`serfa link <id> --follows <id>` to connect related questions. A closed
question stays readable and still takes answers, but no workflow waits for
them. `serfa reopen <id>` reopens it: start `serfa watch` again to receive
its answers. See [contract v5](docs/contract-v5.md).

### Read an answer

Check these fields before using an answer in a workflow.

- **`valid`** is the validation result. An answer that breaks the schema is
  saved with `valid: false` and its `errors`.
- **`provenance`** is the credential Serfa verified when it stored the
  answer: `question_key` for the question page link, `account_token` for a
  client with your token, such as the CLI, or `unknown` for an answer that
  predates the field. It identifies neither the author nor whether a person
  answered. See [answer provenance](docs/contract-v4.md#answer-provenance-17).

See the [CLI reference](docs/cli.md) for commands, formats, and exit codes.

## Agent skill

See the [one-page guide to HTML forms and design (in French)](docs/templates-design.fr.md)
for examples of customizing the question page.

The [Serfa skill](skills/serfa/SKILL.md) explains how an agent creates a
question, uploads its page, and waits for an answer. After a Homebrew
installation, link the skill to Claude Code.

```sh
mkdir -p ~/.claude/skills
ln -sfn "$(brew --prefix)/opt/serfa/share/serfa/skills/serfa" ~/.claude/skills/serfa
```

For Codex, expose the same installed skill in its user skill directory:

```sh
mkdir -p ~/.codex/skills
ln -sfn "$(brew --prefix)/opt/serfa/share/serfa/skills/serfa" ~/.codex/skills/serfa
```

Start a fresh session after changing skill discovery. See the
[decision workflow troubleshooting guide](docs/decision-workflow.md) if the
agent skips Serfa or a resumed session repeats a question.

From a clone, use `ln -sfn "$PWD/skills/serfa" ~/.claude/skills/serfa`.

## Update

This repository is also the Homebrew tap. To install a newer stable release,
update the tap, upgrade Serfa, and restart the service.

```sh
brew update
brew upgrade serfa
brew services restart serfa
```

To switch an existing `--HEAD` installation to stable, replace the installed
package. These commands preserve the data in `~/.serfa`.

```sh
brew update
brew services stop serfa
brew uninstall serfa
brew install serfa
brew services start serfa
```

To stay on the development channel, use
`brew upgrade --fetch-HEAD serfa` instead of `brew upgrade serfa`.

`serfa --version` shows the release version, or `HEAD-<commit>` for development. The skill
symlink goes through `opt/serfa`, so new sessions use the updated skill.
If you installed the Go prototype, see the
[migration guide](docs/migration-go.md).

## Reference and contribution

- [CLI reference](docs/cli.md)
- [Question, dashboard, HTTP, and MCP contracts](docs/contract-v3.md)
- [Standalone page and answer provenance contracts](docs/contract-v4.md)
- [Closing, reopening, and linking questions contract](docs/contract-v5.md)
- [Contribution guide and CI commands](CONTRIBUTING.md)

## License

The [MIT license](LICENSE) covers the entire repository, including code,
examples, and media. The Cargo metadata declares the same license.
Copyright © 2026 BAPMAU SAS.
