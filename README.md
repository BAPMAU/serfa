<p align="center">
  <img src="docs/brand/serfa-le-retour.png" alt="Serfa logo" width="480">
</p>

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
  schema and saves the form, answer, and validation result in local
  SQLite. A script can wait for a reply or read saved answers from the
  command line.

A form defines what answers Serfa expects. Its optional page
lets a person respond in the browser. The dashboard lists forms and
links to their pages. A standalone page publishes HTML and assets at its
own URL without creating a form.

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

Releases since 0.2.0 include static archives for x86_64 and aarch64, with a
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

2. Create the form with the [example schema](examples/quickstart/schema.json)
   and the [generic page](skills/serfa/page.html) included with Serfa.

   ```sh
   serfa ask q1 --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db" \
     --schema examples/quickstart/schema.json --page skills/serfa/page.html
   ```

3. Open the link printed on the `page:` line in your browser. Select
   **Thursday**, click **Send**, and check that **Answer saved.** appears.

4. Read the stored answer in the same format a script would use.

   ```sh
   serfa show q1 --json --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db"
   ```

   The form object includes an `answers` array. The submitted answer
   contains `"answer": {"day": "Thursday"}` and `"valid": true`. The workflow
   can use that value to continue.

5. To see the form and its status in the dashboard, open the link from
   this command.

   ```sh
   serfa dashboard --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db"
   ```

| Form page | Dashboard |
| --- | --- |
| ![Release notes form with a saved answer](examples/quickstart/form.png) | ![Dashboard with the answered form, just reopened, and the message to paste to its agent](examples/quickstart/dashboard.png) |

You can also add another answer from the terminal while the demo runs.

```sh
serfa answer q1 '{"day":"Thursday"}' --comment "Ready to publish" \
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

A form, dashboard, or standalone page link grants access to its content.
Keep these links private. See the [security policy](SECURITY.md) for what each
link opens and the [CLI reference](docs/cli.md#dump-file-and-restore-file)
for SQLite backups and restores.

## Publish a standalone HTML page

You can also serve a report or demonstration that only needs to be viewed.
Use the running quick start server to serve the
[example announcement](examples/quickstart/announcement.html). Open the link
printed by `publish` to read it.

```sh
serfa publish announcements/notes --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db" \
  examples/quickstart/announcement.html
serfa pages announcements/ --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db"
```

The page stays in the database until you remove it. To include resources, list
their paths after the HTML file, relative to its directory. To remove the
page from the test instance, run the following command.

```sh
serfa unpublish announcements/notes --addr "$serfa_demo_addr" --data "$serfa_demo_dir/serfa.db"
```

See the [standalone page contract](docs/contract-v4.md).

When you finish the example, stop the server with `kill "$serfa_demo_pid"`.

## Command line

Use `serfa list` to find forms, `serfa show <id>` to read one, and
`serfa watch <id> --json` to stream its answers as they arrive.
For [bounded agent waits](docs/cli.md#bounded-waits-for-agents), add
`--cycle 1` to return on the first answer, on closure (exit `8`), or after
55 minutes of silence.

Use `serfa answer <id> <json>` to submit an answer, or `serfa answer <id> -`
to read the JSON from standard input. Add `--comment` to explain it.

To correct a form's page, send the new file with
`serfa upload <id> <page.html>`: the link and the answers stay.
To change its schema, create a form with a new ID. With
`serfa ask <new-id> --schema <file> --supersedes <id>`, it also closes the
old one. Use `serfa close <id>` to cancel a form nobody needs answered, and
`serfa link <id> --follows <id>` to connect related forms. A closed
form stays readable and still takes answers, but no workflow waits for
them. `serfa reopen <id>` reopens it: start `serfa watch` again to receive
its answers. See [contract v5](docs/contract-v5.md).

### Read an answer

Check these fields before using an answer in a workflow.

- **`valid`** is the validation result. An answer that breaks the schema is
  saved with `valid: false` and its `errors`.
- **`provenance`** is the credential Serfa verified when it stored the
  answer: `form_key` for the form page link, `account_token` for a
  client with your token, such as the CLI, or `unknown` for an answer that
  predates the field. It identifies neither the author nor whether a person
  answered. See [answer provenance](docs/contract-v4.md#answer-provenance-17).

See the [CLI reference](docs/cli.md) for commands, formats, and exit codes.

## Agent skill

See the [one-page guide to HTML forms and design](docs/templates-design.md)
for examples of customizing the form page.

An agent uses Serfa through the `serfa` command line. The
[Serfa skill](skills/serfa/SKILL.md) explains how it creates a form,
uploads its page, and waits for an answer. After a Homebrew installation,
link the skill to Claude Code. The [Linux guide](docs/linux.md#install) gives
the command for the archive installation.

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
agent skips Serfa or a resumed session asks the same form again.

From a clone, use `ln -sfn "$PWD/skills/serfa" ~/.claude/skills/serfa`.

## Update

This repository is also the Homebrew tap. To install a newer stable release,
save a copy of the database, update the tap, upgrade Serfa, and restart the
service. An earlier version cannot open a database that a newer one has
updated: the copy is the way back.

```sh
serfa dump ~/"serfa-$(date +%F).db"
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

From 0.1.1 or earlier, read the [notes of version 0.2.0](docs/releases/v0.2.0.md)
first. It no longer speaks MCP: if you connected Claude Code to Serfa that way,
run `claude mcp remove serfa -s user` after the update and
[link the skill](#agent-skill). See
[contract v6](docs/contract-v6.md#move-from-mcp-to-the-command-line) for the
command that replaces each tool.

## Reference and contribution

- [CLI reference](docs/cli.md)
- [Current contract, v10](docs/contract-v10.md): the names of fields in a schema,
  and an interface in English. It builds on the earlier ones:
  - [v9](docs/contract-v9.md): a stricter public address, and limits on work at once
  - [v8](docs/contract-v8.md): limits on the answers of a form, and the public address
  - [v7](docs/contract-v7.md): `/questions` renamed `/forms`
  - [v6](docs/contract-v6.md): MCP removed
  - [v5](docs/contract-v5.md): closing, reopening, and linking forms
  - [v4](docs/contract-v4.md): standalone pages and answer provenance
  - [v3](docs/contract-v3.md): forms, dashboard, and HTTP
- [Answer from your phone with Tailscale](docs/tailscale.md)
- [Contribution guide and CI commands](CONTRIBUTING.md)

## License

The [MIT license](LICENSE) covers the entire repository, including code,
examples, and media, except the [code of conduct](CODE_OF_CONDUCT.md), which
is adapted from the Contributor Covenant and credits its source. The Cargo
metadata declares the same license.
Copyright © 2026 BAPMAU SAS.
