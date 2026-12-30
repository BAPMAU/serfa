# Serfa error contract

This document defines failures and rejections across HTTP, the CLI,
form pages, and the dashboard. It extends [contract v3](contract-v3.md).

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
| `details` | No | Lists invalid parts of the request. Each entry has a `path` (a JSON Pointer in the HTTP body) and a `message`. Those of a refused schema are [bounded](contract-v8.md#errors). |

Clients receive the request ID for internal errors. Server paths, system
messages, and the underlying cause stay in the log under that ID.

## By interface

- **HTTP.** The status is listed in the table, and the body is the error
  object with `Content-Type: application/json`. A `401` also sends
  `WWW-Authenticate: Bearer`, and a `429` sends `Retry-After`.
- **Skill pages.** `page.html` and `briefing.html` show the message and
  each detail as `path: message`. For an internal error, they also show
  the `request_id`.
- **CLI.** The [CLI](cli.md#errors-and-exit-codes) uses the exit code from
  the table and writes the message to standard error, after the `code` when
  it exits with `6`. With `--json`, it writes the complete error object. The
  four CLI-only codes are local to the CLI. `serfa watch` exits with `8` when
  its form closes ([contract v5](contract-v5.md#serfa-watch)): not an error, so nothing
  goes to standard error.

## Error codes

Every code has one HTTP status and one CLI exit code. The mappings in
`server/src/error.rs` use exhaustive matches. A new code requires a
mapping before it compiles. A test keeps the table in sync with the code.

| `code` | HTTP | CLI | When |
|---|---|---|---|
| `request_invalid` | 400 | 4 | Unreadable body or wrong object shape, more than 64 fields, unknown field, invalid ID, comment too long or containing a control character, invalid path encoding for the ID, non-numeric `?after=`, empty page or a parsed `<body>` without elements or text, a [standalone entry point](contract-v4.md#http-routes) larger than 1 MiB without confirmed body content or a frameset in its first MiB, invalid UTF-8, closure, reopening, or link body of the wrong shape, closure, reopening, or link that names a form twice, names itself, or names more than 1,000 forms, or `answer` or `schema` deeper than 64 levels |
| `unauthorized` | 401 | 7 | Missing or invalid token, or invalid page key |
| `forbidden_origin` | 403 | 7 | `Host` other than loopback or the [public address](contract-v8.md#a-public-address), repeated `Host`, invalid port in `Host`, absolute-form target, repeated `Origin`, or write from a different `Origin` |
| `forbidden_funnel` | 403 | 7 | Request that Tailscale Funnel brought from the Internet ([contract v9](contract-v9.md#what-is-refused)). Turn Funnel off, and use [Tailscale Serve](tailscale.md). |
| `form_not_found` | 404 | 3 | No form has that ID |
| `page_not_found` | 404 | 3 | The form has no page |
| `route_not_found` | 404 | 1 | Unknown route. The CLI may be newer than the server. |
| `method_not_allowed` | 405 | 1 | Known route with an unsupported method |
| `form_exists` | 409 | 5 | The ID is already in use. Forms are immutable. |
| `form_closed` | 409 | 5 | The form to close or supersede is closed already ([contract v5](contract-v5.md#closure)). |
| `form_open` | 409 | 5 | The form to reopen is open already ([contract v5](contract-v5.md#reopening)). |
| `form_full` | 409 | 5 | The form keeps as many answers from its link as it can, in number or in size ([contract v8](contract-v8.md)). The account token still answers it. |
| `payload_too_large` | 413 | 4 | Body or page exceeds the size limit |
| `closure_too_large` | 413 | 4 | The comment is too long to close that many forms at once ([contract v8](contract-v8.md#closing-many-forms)). Shorten it, or close fewer forms at once. |
| `schema_invalid` | 422 | 4 | Unusable JSON Schema, unknown keyword or `$id` given twice (path in `details`), schema set to `false`, or schema [too costly to check](contract-v10.md#what-a-schema-may-cost) |
| `answer_empty` | 422 | 4 | Missing both `answer` and `comment` |
| `rate_limited` | 429 | 6 | The form took 30 answers from its link within a minute ([contract v8](contract-v8.md)). `Retry-After` gives the seconds to wait. |
| `internal` | 500 | 1 | Serfa failed. See the log for the cause. |
| `storage_unavailable` | 503 | 6 | Database busy or disk full. Retry later. If an unreadable database or token caused degraded mode on startup, fix the cause in the log and restart Serfa. |
| `server_busy` | 503 | 6 | Too many answers or pages at once: this one got no turn within 10 seconds ([contract v9](contract-v9.md#work-at-once)). Nothing was stored. Retry later. |
| `usage` | — | 2 | CLI only. Invalid command, option, or argument. |
| `server_unreachable` | — | 6 | CLI only. Serfa does not answer at the configured address. |
| `server_unverified` | — | 7 | CLI only. The server failed `GET /proof`, so the CLI kept the token private. Another account may hold the port, or Serfa may use a different database or an older version. |
| `interrupted` | — | 130 | CLI only. The user interrupted `serfa dump`, which wrote no copy. |

A dash in the HTTP column means the code never crosses the wire.

In `flag` mode, Serfa stores an answer that fails schema validation and
returns `201` with `valid: false` and its `errors`, within
[bounds](contract-v8.md#errors). This case does not use
an `answer_invalid` code.

For an unknown code, use its HTTP status. The CLI uses exit code `1`.
Add new codes to this table, to [the CLI reference](cli.md), and to
the CLI's exhaustive match.

## Panics and shutdown

- **Panics.** A panic in a handler, guard, or operation returns
  `500 internal` with a `request_id`. During a
  `GET /forms/{id}/events` stream, the stream closes as it would
  during shutdown. Serfa logs the panic with the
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

Serfa returns all the codes in the table. `form_full` and `rate_limited`
answer only what comes from a form's link: the CLI sends the account token,
and never gets them.

## Decisions (5 November 2026)

| Topic | Selection | Alternatives considered |
|---|---|---|
| Error-code granularity | One code per cause, with a single HTTP status. The CLI groups these codes into seven exit codes. | A code per HTTP status, such as `not_found` or `conflict`, would duplicate the status. Clients that need to distinguish a missing page from a missing form, or a rejected schema from unreadable JSON, would have to parse an unstable message. |
| Unreadable database at startup | Start in degraded mode. Requests return `storage_unavailable` and the log gives the path, cause, and remedy. | Exiting with a message would have launchd restart Serfa every 10 seconds under `brew services` (`keep_alive`). Clients would see an unreachable server without the cause. |
