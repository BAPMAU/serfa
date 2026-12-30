# Serfa contract v6 — One way in for agents

> **An earlier contract.** `/questions` is `/forms` since [v7](contract-v7.md),
> and MCP is gone since this version.
> For what Serfa does now, read the [CLI reference](cli.md) and the
> [current contract](https://github.com/BAPMAU/serfa/blob/main/README.md#reference-and-contribution).

[Contract v5](contract-v5.md) still applies, and through it contracts v4 and
v3, except for everything they say of MCP. V6 removes the MCP server: agents
and scripts use the [`serfa` command line](cli.md), a client of the HTTP API.

## What is removed

| Removed | Now |
|---|---|
| The `/mcp` route and its tools `create_question`, `close_question`, `link_question`, `get_question`, and `list_questions` | `404 route_not_found` with the token, like any unknown route |
| The `serfa mcp-headers` command and the `CLAUDE_CODE_MCP_SERVER_URL` variable | `usage`, exit code `2` |
| The error code `session_not_found` | No request returns it |

HTTP routes, pages, events, links, keys, and the database do not change. No
data migrates.

## Move from MCP to the command line

1. Remove the registration from Claude Code with
   `claude mcp remove serfa -s user`. For another client, remove Serfa from
   its MCP configuration.
2. Link the
   [agent skill](https://github.com/BAPMAU/serfa/blob/main/README.md#agent-skill),
   which describes the whole workflow with the command line.

| MCP tool | Command |
|---|---|
| `create_question` | `serfa ask <id> --schema <file> [--page <file>] [--supersedes <id,…>] [--follows <id,…>]` |
| `close_question` | `serfa close <id>… [--superseded-by <id>] [--comment TEXT]` |
| `link_question` | `serfa link <id> --follows <id,…>` |
| `get_question` | `serfa show <id> --json` |
| `list_questions` | `serfa list --json` |

With `--json`, the commands print the objects the tools returned.
`serfa close` prints one per question, in an array. `serfa list` adds
`page_url`, and so does `serfa ask` when it uploads a page.

What the tools never covered has a command too: `serfa upload` sets or
replaces the page of a question, `serfa watch` waits for its answers.

## Decision (23 December 2026)

| Topic | Selection | Alternatives considered |
|---|---|---|
| MCP server | Removed | Kept as it was, it covered no complete path: without the page upload and the wait, no person could answer. Completed, it would have been a second way to do everything the command line does. |
| Page of an existing question | `serfa upload`, on the route of [contract v2](contract-v2.md) | An HTTP call made by the agent, which had to read the token itself. |
