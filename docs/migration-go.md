# Migrate from the Go prototype to Serfa in Rust

If you installed the prototype with Homebrew, reinstall from `main` and
restart the service.

```sh
brew reinstall --HEAD serfa
brew services restart serfa
```

The Rust server uses a SQLite database at `~/.serfa/serfa.db`. It leaves
`~/.serfa/store.json` untouched and does not import its questions or answers.
Keep that file separately if you need the prototype data, or remove it when
you no longer need it.

The prototype MCP configuration predates the token required by the Rust
server. A project-level registration takes priority over your user
configuration. Remove the old registration from the project where it was
created and follow the [README setup](../README.md#connect-an-mcp-client).

```sh
claude mcp remove serfa -s local
```
