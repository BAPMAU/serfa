# Serfa error contract

This document defines failures and rejections across HTTP, MCP, the CLI,
question pages, and the dashboard. It was introduced in #11 and extends
[contract v3](contract-v3.md).

## Format

All interfaces use the same JSON object.

```json
{"error": {
  "code": "request_invalid",
  "message": "invalid answer",
  "request_id": "6909f2a1-2a",
  "details": [{"path": "/comment", "message": "must be a string"}]
}}
```

| Field | Always present | Meaning |
|---|---|---|
| `code` | Yes | Stable identifier for client logic. Its name and meaning stay the same between versions. |
| `message` | Yes | Human-readable English message. Clients should match `code` because the wording may change between versions. |
| `request_id` | Yes | Identifies the request in the Serfa log so a person can find the cause of an internal error. It consists of a random prefix generated at startup and a counter. |
| `details` | No | Lists invalid parts of the request. Each entry has a `path` (a JSON Pointer in the HTTP body or MCP tool arguments) and a `message`. |

Clients receive the request ID for internal errors. Server paths, system
messages, and the underlying cause stay in the log under that ID.

## By interface

- **HTTP.** The status is listed in the table, and the body is the error
  object with `Content-Type: application/json`. A `401` also sends
  `WWW-Authenticate: Bearer`.
- **MCP.** A tool error returns `isError: true`. `structuredContent`
  contains the object, and the text content contains the same object
  serialized as JSON. Serfa validates tool arguments. A missing, extra,
  or mistyped argument gives `request_invalid` and `details` identifies
  the argument, such as `/id`. Failures before the tool runs use the
  `/mcp` HTTP error with the same body and status for the code. Serfa
  validates the token, `Host`, and `Origin`. The SDK handles `Accept`,
  `Content-Type`, unreadable bodies, protocol versions, unsupported HTTP
  methods, unknown sessions, and oversized bodies. Serfa preserves the
  SDK message so the client knows what to fix. A client opens a new
  session after `404 session_not_found`. JSON-RPC errors, such as an unknown
  method or tool, keep the format required by that protocol.
- **Skill pages.** `page.html` and `briefing.html` show the message and
  each detail as `path: message`. For an internal error, they also show
  the `request_id`.
- **CLI.** The [CLI](cli.md#errors-and-exit-codes) uses the exit code from
  the table and writes the message to standard error. With `--json`, it
  writes the complete error object. The four CLI-only codes are local
  to the CLI. `serfa watch` exits with `8` when its question closes
  ([contract v5](contract-v5.md#serfa-watch)): not an error, so nothing
  goes to standard error.

## Error codes

Every code has one HTTP status and one CLI exit code. The mappings in
`server/src/error.rs` use exhaustive matches. A new code requires a
mapping before it compiles. A test keeps the table in sync with the code.

| `code` | HTTP | MCP | CLI | When |
|---|---|---|---|---|
| `request_invalid` | 400 | Tool, HTTP | 4 | Unreadable body or wrong object shape, unknown field, invalid ID, comment too long or containing a control character, invalid path encoding for the ID, non-numeric `?after=`, empty page or a parsed `<body>` without elements or text, a [standalone entry point](contract-v4.md#http-routes) larger than 1 MiB without confirmed body content or a frameset in its first MiB, invalid UTF-8, missing, extra, or mistyped tool argument, duplicate member in an MCP message, closure, reopening, or link body of the wrong shape, closure, reopening, or link that names a question twice, names itself, or names more than 1,000 questions, `answer` or `schema` deeper than 64 levels, or unsupported `Accept`, `Content-Type`, or MCP version |
| `unauthorized` | 401 | HTTP | 7 | Missing or invalid token, or invalid page key |
| `forbidden_origin` | 403 | HTTP | 7 | Non-loopback or repeated `Host`, invalid port in `Host`, absolute-form target, or write from a different `Origin` |
| `question_not_found` | 404 | Tool | 3 | No question has that ID |
| `page_not_found` | 404 | — | 3 | The question has no page |
| `route_not_found` | 404 | — | 1 | Unknown route. The CLI may be newer than the server. |
| `session_not_found` | 404 | HTTP | 1 | Unknown or expired MCP session. The client opens a new session. |
| `method_not_allowed` | 405 | HTTP | 1 | Known route with an unsupported method |
| `question_exists` | 409 | Tool | 5 | The ID is already in use. Questions are immutable. |
| `question_closed` | 409 | Tool | 5 | The question to close or supersede is closed already ([contract v5](contract-v5.md#closure)). |
| `question_open` | 409 | — | 5 | The question to reopen is open already ([contract v5](contract-v5.md#reopening)). |
| `payload_too_large` | 413 | HTTP | 4 | Body or page exceeds the size limit |
| `schema_invalid` | 422 | Tool | 4 | Unusable JSON Schema, unknown keyword (path in `details`), or schema set to `false` |
| `answer_empty` | 422 | — | 4 | Missing both `answer` and `comment` |
| `rate_limited` | 429 | HTTP | 6 | Reserved. Serfa currently enforces no rate limit (#17). |
| `internal` | 500 | Tool, HTTP | 1 | Serfa failed. See the log for the cause. |
| `storage_unavailable` | 503 | Tool, HTTP | 6 | Database busy or disk full. Retry later. If an unreadable database or token caused degraded mode on startup, fix the cause in the log and restart Serfa. |
| `usage` | — | — | 2 | CLI only. Invalid command, option, or argument. |
| `server_unreachable` | — | — | 6 | CLI only. Serfa does not answer at the configured address. |
| `server_unverified` | — | — | 7 | CLI only. The server failed `GET /proof` (#17), so the CLI kept the token private. Another account may hold the port, or Serfa may use a different database or an older version. |
| `interrupted` | — | — | 130 | CLI only. The user interrupted `serfa dump`, which wrote no copy. |

The MCP column shows whether the error is in the tool result or in the
HTTP response from `/mcp`. A dash means it does not appear through MCP.

In `flag` mode, Serfa stores an answer that fails schema validation and
returns `201` with `valid: false` and its `errors`. This case does not use
an `answer_invalid` code.

For an unknown code, use its HTTP status. The CLI uses exit code `1`.
Add new codes to this table, to [the CLI reference](cli.md), and to
the CLI's exhaustive match.

## Panics and shutdown

- **Panics.** A panic in a handler, guard, or operation returns
  `500 internal` with a `request_id`. The SDK runs each MCP tool in a
  separate task, so a panic there produces an `internal` tool error
  (`isError`). During a `GET /questions/{id}/events` stream, the stream
  closes as it would during shutdown. Serfa logs the panic with the
  `request_id` and serves the next request. The release binary keeps
  `panic = "unwind"` so the process can catch a panic.
- **Avoiding panics in production code.** Clippy denies `unwrap`,
  `expect`, `panic!`, indexing, string slicing, arithmetic that can
  overflow, and `let _ =` applied to a result outside tests. Each
  exception must give its reason at the point of use with
  `#[allow(…, reason = "…")]`. Reviewers check `_ = x;` and `.ok();`,
  which Clippy does not catch. Storage errors that close an `events`
  stream go to the log.
- **Process failures.** A stack overflow, out-of-memory condition, or
  `abort` kills the process. `brew services` restarts it with
  `keep_alive`. Input limits, including depth 64 and request body
  sizes, prevent overflows caused by client content.

## Codes currently returned

Serfa returns all the codes in the table except `rate_limited`, which
is reserved for quotas in #17.

Three MCP SDK responses lack a `request_id` because the SDK returns them
as JSON-RPC errors or with an empty body.

- A tool `arguments` value that is not a JSON object, such as an array
  or string, gives JSON-RPC error `-32601` (“method not found”) in the
  response stream. This SDK error message is misleading.
- With protocol version `2026-07-28`, a missing or malformed `_meta` gives
  an HTTP `400` with the JSON-RPC error code `-32602`.
- `DELETE` for an unknown session returns `202` with an empty body.

## Decisions (5 November 2026)

| Topic | Selection | Alternatives considered |
|---|---|---|
| Error-code granularity | One code per cause, with a single HTTP status. The CLI groups these codes into seven exit codes. | A code per HTTP status, such as `not_found` or `conflict`, would duplicate the status. Clients that need to distinguish a missing page from a missing question, or a rejected schema from unreadable JSON, would have to parse an unstable message. |
| Unreadable database at startup | Start in degraded mode. Requests return `storage_unavailable` and the log gives the path, cause, and remedy. | Exiting with a message would have launchd restart Serfa every 10 seconds under `brew services` (`keep_alive`). Clients would see an unreachable server without the cause. |
