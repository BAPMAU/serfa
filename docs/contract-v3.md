# Serfa contract v3

> **An earlier contract.** `/questions` is `/forms` since [v7](contract-v7.md),
> and MCP is gone since [v6](contract-v6.md).
> For what Serfa does now, read the [CLI reference](cli.md) and the
> [current contract](https://github.com/BAPMAU/serfa/blob/main/README.md#reference-and-contribution).

This contract describes the guarantees Serfa makes to agents using MCP and
to pages, the dashboard, and scripts using HTTP. The Rust server
(`server/`) implements it.

V3 builds on [contract v2](contract-v2.md) and adds the
[dashboard](dashboard.md) (#33, designed in prototype #4). The page at `/`
lists all questions and links to their pages.

- `GET /` serves the dashboard without a token or key.
- A dashboard key grants access only to `GET /questions`.
- `GET /questions` and `list_questions` return the newest questions first.
  `GET /questions` also includes a `page_url` for each question.
- `GET /proof` lets a client verify the server before sending its token (#17).

V3 keeps v2's token, question key, page link, and origin rules. The
[CLI](cli.md) adds `POST /questions`, which creates a question like the MCP
tool `create_question`, and two administration routes. `serfa dump` uses
`GET /admin/dump` and `serfa restore` uses `POST /admin/restore`.

## Dashboard

```mermaid
sequenceDiagram
  participant T as Terminal
  participant N as Browser
  participant S as serfa
  T-->>N: http://127.0.0.1:7777/#key=<dashboard key> (serfa dashboard, #34)
  N->>S: GET / (the fragment stays in the browser)
  S-->>N: 200, page without data
  N->>N: Save the key in localStorage and remove the fragment
  N->>S: GET /questions (Authorization: Bearer <dashboard key>)
  S-->>N: 200, newest first, with page_url for each question
  N->>S: On row click, GET /questions/{id}/page?key=… (v2)
```

- **Page.** The binary embeds the dashboard HTML. It contains no question
  data. Only the dashboard and `GET /proof` are open without a token or
  key. Serfa still checks `Host` and returns `403` for a non-loopback host.
- **Dashboard key.** The hexadecimal HMAC-SHA256 of the empty message,
  using the token as the HMAC key. This is the key for an empty ID, which
  the core rejects for questions, so a question key cannot match it.
  The dashboard key survives restarts while the token stays the same.
- **Link.** `http://<host>/#key=<key>`. The fragment stays in the browser
  and is omitted from `Referer`. The page saves the key to its origin's
  `localStorage`, including the port, and removes the fragment. Pasting
  a link into a tab already open at `/` reloads the page.
- **Sending the key.** The page sends `Authorization: Bearer <dashboard key>`
  only on `GET /questions`, including with a query string. The key alone
  grants no access to individual questions, pages, events, `/mcp`, or
  `PUT …/page`. It has no effect as a cookie. The browser does not send the
  key automatically, so the dashboard exposes no CSRF surface of its own.
- **What the key grants.** `GET /questions` returns each question's
  `page_url`, so anyone with the dashboard key can read every question and
  get the key for each question with a page. A page link sets the cookie
  that enables `POST …/answers`. Creating questions, uploading pages, and
  using `/mcp` still require the account token.
- **A `401` response.** The page clears the stored key and asks for the link
  from `serfa dashboard`.
- **Untrusted content (#17).** Question IDs, titles, and other data come
  from untrusted clients. The dashboard renders them through `textContent`.
- **What a question page can read.** Its script runs on the same origin and
  can read `serfa_dashboard_key` from `localStorage`, then get every
  question key through `GET /questions`. In v2, a page could reach only
  questions whose pages the browser had opened. The browser sent their
  `HttpOnly` cookies even though the script could not read them. Once the
  dashboard has been opened in that browser, a question page can reach all
  questions. As in v2, pages are trusted. The token holder writes them,
  escapes text from other sources, and pins third-party scripts with SRI.

## Threat model (#17)

Serfa runs locally on a Mac with potentially several accounts and accepts
answers from anyone who has access to a question. Web pages, other accounts,
and untrusted content must be unable to read the account's data, write on
its behalf, or mislead the agent reading it.

**Trusted parties**

- The account running Serfa and anything that holds its token, including
  its MCP agents, scripts, and CLI. An agent is trusted to handle the
  token. Treat its output, including schema `title` and `description`,
  as untrusted content because inputs it read may have misled it.
- Pages uploaded by the token holder. They share Serfa's origin as in v2.
  The agent that writes them escapes text from other sources.
- The account's browser, which stores the dashboard key and question page
  cookies. Keep the dashboard link private because it reads every question.

**Untrusted parties and content**

- Other machine accounts can connect to loopback, read command lines with
  `ps`, read files open to other accounts, and listen on an unused port.
- Any website open in the browser can send requests to `127.0.0.1` using
  forms, `fetch` without CORS, or DNS rebinding.
- A person or process with a question link can read and answer that
  question. Treat the author of an answer as unknown.
- Answers, comments, question IDs, and schema `title` and `description`
  are untrusted. Every interface that shows them to a person escapes
  them. The dashboard and skill pages use `textContent`, the CLI uses
  `\u{…}` (see [Untrusted content](cli.md#untrusted-content)), and the
  log escapes request paths.

The machine administrator, programs running under the same account that
can read the token, and the model provider that sees the agent's context
are outside this threat model.

### Threat inventory (#17)

| Surface | Protection | Test |
|---|---|---|
| `Host` on every route | Non-loopback hosts return `403`, including on `/` and `/mcp` (v2). | `go_poc_defects`, `loopback_only` |
| CSRF on writes | A token or question key is required. If `Origin` is present, it must be Serfa's origin. `null` is rejected (v2). The CLI and scripts omit the header. | `go_poc_defects` |
| CORS | Serfa sends no CORS headers (v2). | `no_cors`, `go_poc_defects` |
| Chrome Local Network Access | When the user allows a public page to reach loopback, the requests still lack a token and have a foreign `Origin`, so they receive `401` or `403`. No CORS headers let the page read the response. | `go_poc_defects`, `no_cors` |
| File mode 0600 and directory mode 0700 | [Storage](#storage-11-17). | `go_poc_defects`, `storage` |
| Loopback authentication | A per-account token (v2, #12). | `go_poc_defects`, `token` |
| Dashboard XSS | Insert content as text through `textContent` (#33). | `dashboard` |
| ANSI and OSC sequences in the CLI | Escape sequences in text and `--json`. See [Untrusted content](cli.md#untrusted-content). | `untrusted_content_is_escaped`, `cli::text` |
| Schema `title` and `description` | Escape them wherever a person can read them. | `untrusted_content_is_escaped`, `dashboard` |
| File and network access through `$ref` or `$schema` | [Schemas](#schemas-11). | `go_poc_defects`, `schema_validation` |
| File system state in error messages | Files that are present, missing, unreadable, invalid JSON, or directories all get the same refusal. | `go_poc_defects` |
| Skill working files in a shared temporary location | `mktemp -d` creates a separate directory for each question in mode 0700 (#57). | |
| Skill fallback that hosted pages on loopback | The fallback was removed. If Serfa is unavailable, the agent asks in chat (#72). | `the_skill_never_serves_a_page_itself` |
| Homebrew prefix restricted to the first account | This is Homebrew's model. Serfa stores data in `~/.serfa`. An account running another account's Homebrew binary trusts it like any other Homebrew tool. | |
| Port occupied by another account, including `[::1]` | The client checks [server proof](#server-proof-17) before sending the token. The skill uses the CLI or runs `curl` just after `serfa list` (#68). A link opened while the other account controls the port is still exposed. | `proof`, `a_squatter_never_gets_the_token` |
| `var/log/serfa.log` readable by all accounts | Restore mode 0600 at startup. Above 10 MiB, copy it to `serfa.log.1` in mode 0600 and truncate it. See [Process](#process-11). | `the_log_is_private_and_bounded` |
| Answer provenance visible to the agent | The server records the credential verified at write time. See [contract v4](contract-v4.md#answer-provenance-17). | `answer_provenance_comes_from_the_verified_credential` |
| Quotas and rate limiting | Limits on the answers from a link. See [contract v8](contract-v8.md). | `a_link_sends_a_thousand_answers`, `a_link_too_fast_says_when_to_retry` |

Most tests are in `server/tests/contract.rs`. The exceptions are
`untrusted_content_is_escaped` and `a_squatter_never_gets_the_token` in
`server/tests/cli.rs`, `the_skill_never_serves_a_page_itself` in
`server/tests/skill.rs`, and `cli::text` in `server/src/cli/text.rs`.
`go_poc_defects` replays four specific defects from the Go prototype.
It covers DNS rebinding, CSRF followed by prompt injection, a schema that
reads files, and a store readable by other accounts and open without
authentication.

## Server proof (#17)

Another account can listen on `127.0.0.1:7777` while Serfa is stopped,
such as when that account logs in first. Sending the token to that server
would grant it full access. The client asks the server to prove it holds
the token before sending it.

1. The client generates a challenge from 32 random bytes, encoded in
   hexadecimal.
2. It sends `GET /proof?challenge=<challenge>` without a token. Serfa
   returns `200 {"proof": "<proof>"}`. The proof is the hexadecimal
   HMAC-SHA256 of the challenge, a space, and the local address of the
   connection (`<challenge> 127.0.0.1:7777`). The HMAC key is
   `serfa-proof:` followed by the token.
3. The client computes the same proof from its `token` file and the
   address it reached. If the proofs match, it sends all authenticated
   requests to that address. `localhost` can resolve to `127.0.0.1` and
   `[::1]`, and the CLI uses the address that provided the proof.
   If verification fails, the client stops before sending the token
   or showing the server's reply.

- **Why the address matters.** A proof for `127.0.0.1:7777` cannot verify
  the end of a connection at `[::1]:7777` or at another port. This prevents
  another process from relaying the challenge to the real server and
  returning its proof.
- **Why the token and page keys stay private.** The challenge changes
  with every request. Page keys use an HMAC directly under the token,
  so this proof cannot produce a question key.
- **Who verifies.** The [CLI](cli.md) verifies before every command,
  including `serfa dashboard`. Claude Code runs `serfa mcp-headers` as its
  `headersHelper` at every MCP connection. The helper verifies the server
  and then supplies `Authorization`. Register the server with
  `claude mcp add-json -s user serfa "{\"type\":\"http\",\"url\":\"http://127.0.0.1:7777/mcp\",\"headersHelper\":\"$(brew --prefix)/opt/serfa/bin/serfa mcp-headers\"}"`.
  The helper keeps the token out of command arguments and `~/.claude.json`.
  Before using `curl`, verify the server through a CLI command such as
  `serfa list > /dev/null`.
- **Servers without a proof.** A version of Serfa older than the CLI
  returns `401` on `/proof`, like any unknown route without a token. The
  CLI cannot distinguish it from another process and suggests
  `brew services restart serfa`, or `systemctl --user restart serfa` on
  Linux. A degraded server returns `503` without
  a proof. The CLI exits with `7` and points to the log for the cause.
- **Use an explicit IP for connections that Serfa does not make itself.**
  In this version, Serfa binds `127.0.0.1` by default and another account
  may be listening on `[::1]`. The CLI sticks to the verified address.
  Claude Code and the browser resolve `localhost` on each connection.
  `serfa mcp-headers` rejects an MCP URL with `localhost`.
  `serfa dashboard` rejects that address with exit code `2`. Both direct
  the user to `127.0.0.1`.
- **Remaining exposure**
  - When the browser opens a Serfa link and another account owns the port,
    that process can receive the origin's dashboard key and page cookies.
    A page link using `localhost`, such as one from `serfa show` or
    `serfa ask` run with `--addr localhost:…`, can reach it even while
    Serfa is running.
  - Claude Code runs the helper at connection time and keeps the header
    for the MCP session. If Serfa stops and another process takes the
    port during that session, the next request can send it the token
    even with a literal IP.
  - An MCP registration made with `--header` still works without
    verifying the server. Re-register it with `claude mcp add-json` as
    shown in the README. Other MCP clients without a `headersHelper`
    also send their header without verifying the server.

## Data model

V3 keeps the [v1 data model](contract-v1.md#data-model).
`GET /questions` adds a field to each question.

| Field | Type | Meaning |
|---|---|---|
| `page_url` | String or `null` | The page link with its key, as returned by `PUT /questions/{id}/page`. Without a page, the value is `null`. |

Only `GET /questions` includes `page_url`. The individual question
endpoint and MCP tools omit it.

### Inputs (#11)

- **New question IDs.** Use 1 to 128 ASCII letters, digits, or the
  characters `.`, `_`, and `-`. The IDs `.` and `..` are reserved. These
  IDs can appear in URLs without encoding and avoid Unicode lookalikes.
  ASCII lookalikes such as `l` and `1`, or `O` and `0`, are still possible.
  Questions created before this rule keep their IDs.
- **Answer body.** A JSON object up to 1 MiB with only `answer` and
  `comment`, both optional. `answer: null` counts as absent. Serfa rejects
  unknown fields such as `anwser`, duplicate members at any depth inside
  `answer`, trailing content, invalid UTF-8, and lone surrogates such as
  `"\ud800"`. It stores `answer` exactly as sent and validates the parsed
  value, so the two must agree.
- **Comment.** A string of up to 64 KiB. `null` is rejected. Tabs and line
  breaks (`\n` and `\r`) are the only ASCII controls allowed. A lone
  `\r` would overwrite a terminal line, so the CLI escapes it and other
  C0 controls except `\n`. The log escapes all text. The CLI also escapes
  allowed C1 and bidirectional controls when displaying them (see
  [Untrusted content](cli.md#untrusted-content)).
- **Depth.** `answer` and `schema` can nest at most 64 arrays or objects
  over both HTTP and MCP (`serfa_core::MAX_JSON_DEPTH`). A client reading
  `GET /questions` adds several levels around them. Many parsers stop at
  128, so half that limit leaves room.

Invalid input returns `request_invalid`. When the request body can be
read, `details` points to the field with a JSON Pointer, such as `/id`,
`/comment`, `/anwser`, `/answer`, or `/schema`. An oversized body returns
`payload_too_large` and Serfa closes the connection after responding.

### Schemas (#11)

- **Format.** Serfa checks `format` for every draft, including `email`,
  `date`, `date-time`, `uri`, `uuid`, and `ipv4`. The 2019-09 and 2020-12
  drafts allow it to be an annotation, while agents expect a check when
  they specify `format: email`. The validator ignores unknown formats.
- **Unknown keywords.** For 2020-12, a typo such as `properites`,
  `requird`, or `minSize` returns `schema_invalid` at any depth.
  `details` gives the path, such as `/schema/properties/b/minSize`.
  Serfa accepts standard annotations such as `title`, `description`,
  `default`, `examples`, `$comment`, and `deprecated`, plus agent-defined
  keys beginning with `x-`. Serfa rejects `false`, which no answer could
  satisfy. Schemas declaring another draft in `$schema`, such as
  draft-07 or 2019-09, are checked against that draft's meta-schema and
  may accept misspelled keywords.
- **Schema errors.** `details` includes paths for invalid values and
  unknown keywords, such as `/schema/properties/a/type` for
  `"type": "strng"`. Rejections and answer verdicts return up to 100
  errors.
- **Schema cost.** Checking a value can visit up to 100,000 subschemas.
  Each `$ref`, `$dynamicRef`, or `$recursiveRef` is counted at its
  target, whether it points to a JSON Pointer, `$anchor`,
  `$dynamicAnchor`, or `$id`. Serfa computes the cost before compilation,
  since compiling a costly schema could use gigabytes. An unresolved
  reference is rejected with “names nothing in the schema”. A reference
  to a bundled meta-schema has a fixed cost. The walk stops at a depth
  of 512, including references, to bound its stack. A nested object
  can take several levels, and a chain of about 100 simple references
  can already exceed the limit. The limit applies to every path.
  Two references to the same target are counted twice. A chain of
  `allOf: [{$ref: x}, {$ref: x}]` doubles at every step and returns
  `schema_invalid` (“too costly to check”). A cycle counts once
  because its recursion follows the value, which is depth-limited.
- **Draft.** Serfa follows `$schema`. For 2020-12, both `http` and
  `https` are accepted, with or without a trailing `#`. Without
  `$schema`, Serfa selects 2020-12 explicitly so an upgrade to the
  validator's default cannot change a question's meaning.
- **Answer verdict.** Serfa computes and stores the verdict when the
  answer arrives. It checks later answers with the running validator.
  A validator update may change the result of a borderline `format`
  or `pattern` for later answers. A question created by an older
  version can have a schema that now fails to compile, such as
  one referencing a file, or is too costly. Serfa still stores each
  answer with `valid: false`, “not checked”, and the reason.
- **Reference resolution.** `$ref` and `$schema` resolve within the
  schema or to JSON Schema meta-schemas bundled in the binary, such
  as `https://json-schema.org/draft/2020-12/schema`. There is no file
  or network resolution ([ADR 0001](adr/0001-reecriture-rust.md)).
- **Patterns.** `pattern` follows ECMA-262, including lookahead,
  through `fancy-regex`. Backtracking is limited to one million
  steps per pattern and value. Reaching the limit counts as a
  mismatch and returns `valid: false` with “pattern too costly to
  check on this value”. This is a per-value limit. Many long strings
  checked against costly patterns can take a few seconds within
  the 1 MiB request body limit.
- **Numbers.** Integers are exact up to 2^64. Decimal `multipleOf` is
  exact, so `0.07` is a multiple of `0.01`. Above 2^64, integer
  comparisons use floating point.

### Storage (#11, #17)

- **Files.** The database (`serfa.db`, `-wal`, `-shm`, `.lock`) and
  token are created with mode 0600 directly. At startup, Serfa restores
  mode 0600 on any of these files readable by other accounts. When
  Serfa creates the directory, it uses mode 0700. A directory that
  already exists, such as a custom `-data` location, keeps its
  permissions because it can contain other files. Only Serfa's
  files are tightened.
- **Symbolic links.** Serfa refuses symbolic links at these paths.
  Following them could change another target's permissions or create
  a database elsewhere. Two links to one database would also get
  separate locks. Serfa starts in degraded mode and tells the user
  to use the real file.
- **One server per database.** Serfa holds `serfa.db.lock` next to the
  database while running. The lock protects a path. Serfa rejects
  a database with multiple hard links, since each named instance
  would write to its own `-wal` file.
- **Unavailable database or token.** Causes include another Serfa or
  process holding the database, an invalid or damaged database, a
  SQLite database with no Serfa tables, a database from a newer
  version, missing permissions or directory, a symbolic link, or an
  unreadable or invalid token. Serfa checks the database through a
  read-only connection before writing. A rejected database and its
  `-wal` file are left as they were. Serfa starts in degraded mode.
  Every request that passes the loopback guard returns
  `503 storage_unavailable`, including `/mcp`. The log gives the path,
  cause, and remedy. Fix the cause and restart with
  `brew services restart serfa`, or `systemctl --user restart serfa` on
  Linux, to exit degraded mode.
- **SQL schema version.** This contract uses version 1 in
  `PRAGMA user_version`. An older database is upgraded in one
  transaction. An interrupted migration leaves the database unchanged.
- **Durability.** `synchronous=FULL`, `fullfsync`, and
  `checkpoint_fullfsync` protect an accepted answer against power
  loss on macOS. A write waits up to 5 seconds for a busy database
  before returning `storage_unavailable`.

### Process (#11)

- **Missing `HOME`.** With launchd or cron, the default database
  path could become relative to the current directory. Serfa exits
  with `2` and asks for `--data PATH`.
- **Port already in use or invalid address.** Serfa exits with `2`
  and reports the address and cause. It binds before opening the
  database, so this failure creates neither the database nor token.
  Under `brew services`, launchd retries until the port is available.
- **Shutdown.** `SIGTERM` from `brew services stop` or `Ctrl-C`
  starts a graceful shutdown. Serfa stops accepting connections
  and closes the `events` streams. Requests in progress, including
  MCP calls, finish and receive their responses. Remaining open
  connections or long requests have 5 seconds, then Serfa exits
  with `0`. SQLite rolls back any interrupted write.
- **Timeouts.** There is no global or per-route request timeout.
  An `events` stream stays open while a client reads it. Other
  routes use input size, depth, and cost limits. #11 tracks a
  possible per-route timeout.
- **Log.** Standard error, or `var/log/serfa.log` under
  `brew services`, records each 4xx or 5xx response as
  `<request_id> <status> <code> <method> "<path>"`. Serfa omits
  the query string so page keys stay out of the log, and escapes
  the path so a request cannot forge an entry. It cuts the method and
  the path to 256 bytes each, with a `…` after a cut. An MCP tool error
  returned inside a `200` response gets
  `<request_id> <status> <code> tool error`. An internal error's
  cause follows with the same `request_id`. JSON-RPC errors the SDK
  returns as `200`, such as an unknown method or non-object
  `arguments`, are outside this log. If the log is a file, Serfa
  sets it to mode 0600 at startup. Launchd creates it readable by
  other accounts, and it can include question IDs and internal
  error causes. Above 10 MiB (`serfa::log::MAX_LOG`), Serfa copies
  the log to `serfa.log.1` beside it in mode 0600, truncates the
  original, and records the rotation. Disk use is bounded to
  20 MiB plus one line, even with repeated rejected requests.
  A recent `request_id` is still in one of the files (#17,
  16 November 2026). Panic messages also go to the log. If
  truncation fails, Serfa reports it once and stops retrying.
  An account that opened the file before its permissions changed
  can still read it through its open descriptor across rotations.

## MCP tools

V3 keeps the [v1 tools](contract-v1.md#mcp-tools) and the v2 token.
`list_questions` returns newest first. `create_question` uses the
ID and input depth rules above. Serfa rejects duplicate members
anywhere in the JSON-RPC message before the SDK can keep the last
value. It returns `400 request_invalid` with the JSON-RPC path in
`details`, such as `/params/arguments/schema/type`. An MCP session
expires after 5 minutes of inactivity (`mcp::SESSION_IDLE`).
The next request gets `404 session_not_found` and the client opens
a new session.

## HTTP routes

| Route | Access | Body | Success | Errors |
|---|---|---|---|---|
| `GET /` | None | | `200`, `text/html; charset=utf-8`, dashboard page | `403` host |
| `GET /proof?challenge=<64 hex>` | None | | `200`, `{"proof": "<hex>"}` | `400` missing or malformed challenge, `403` host |
| `GET /questions` | Bearer or dashboard key | | `200`, all questions, newest first, each with `page_url` | `401` |
| `GET /questions/{id}` | Bearer or key | | `200`, the question | `401`, `404` |
| `POST /questions` | Bearer | Only `{"id": "...", "schema": <json>}` | `201`, the new question | `400` unreadable body, invalid ID, missing, unknown, or duplicate field, or duplicate member anywhere in the schema. `401`, `403` origin, `409` ID in use, `413` over 1 MiB, `422` invalid schema |
| `POST /questions/{id}/answers` | Bearer or key | `{"answer": <json>, "comment": "..."}` | `201`, the stored answer with `valid` and `errors` | `400` unreadable body, unknown field, or invalid comment. `401`, `403` origin, `404`, `413` over 1 MiB, `422` missing both `answer` and `comment` |
| `PUT /questions/{id}/page` | Bearer | Raw HTML, up to 1 MiB | `200`, `{"url": "…/page?key=<key>"}`. Replaces any existing page. | `400` empty page or a page whose parsed `<body>` lacks elements and text, `401`, `403` origin, `404`, `413` page too large |
| `GET /questions/{id}/page?key=<key>` | Key | | `200`, `serfa_key` cookie and HTML transition page | `401` |
| `GET /questions/{id}/page` | Bearer or key | | `200`, `text/html; charset=utf-8`, the uploaded page | `401`, `404` unknown question or missing page |
| `GET /questions/{id}/events` | Bearer or key | | `200`, `text/event-stream`, open until disconnect | `401`, `404` |
| `GET /admin/dump` | Bearer | | `200`, `application/vnd.sqlite3`, a consistent copy of the full database (`VACUUM INTO`) | `401` |
| `POST /admin/restore` | Bearer | A backup from `GET /admin/dump`, up to 1 GiB | `200`, `{"questions", "answers", "pages", "backup"}`. Replaces the database, keeps the previous copy in `backup` with mode 0600, and closes existing `events` streams. | `400` empty body, invalid Serfa database, or newer schema. `401`, `403` origin, `413` |

Serfa sends no CORS headers. A preflight `OPTIONS` request carries
no token and gets `401`, so the browser stops before the request.
In the table, “key” means a question key from v2. The dashboard key
only grants access to `GET /questions`. All other routes, including
unknown routes, return `401` without a valid token and include
`WWW-Authenticate: Bearer`.

**Order.** Results use reverse insertion order, based on SQLite's
implicit `rowid`. The latest question comes first even when
`created_at` is identical. `VACUUM` can renumber the implicit
`rowid` and change the order. See [Open questions](#open-questions).

**Errors.** With the exceptions it lists, the
[error contract](errors.md) defines `{"error": {"code", "message", "request_id", "details"}}`
and one code per cause, with an HTTP status and CLI exit code.

## Decisions

V3 keeps the v2 decisions and includes the
[dashboard decisions from 4 November 2026](dashboard.md#decisions-4-november-2026).

| Topic | Selection | Alternatives considered |
|---|---|---|
| Dashboard authentication | A separate key in the link fragment, stored in `localStorage` and sent in `Authorization`. | A cookie would reach every port and could reach another account's server. A single-use code would require server state for limited benefit. |
| Shape of `GET /questions` | Full question objects, ordered and with `page_url`. The page computes the status and answer count. | A server summary would introduce a second representation to maintain. |
| Another process holding the port (#17, 16 November 2026) | The server proves it holds the token through `GET /proof`. The CLI verifies before every command, and Claude Code verifies through `serfa mcp-headers`. | CLI-only verification would leave agents on `/mcp` exposed. Documentation alone would protect no client. |
| Log (#17, 16 November 2026) | Set mode 0600 at startup. Above 10 MiB, copy to `serfa.log.1` and truncate. Total is bounded to 20 MiB. | Truncation without a copy could lose the latest error. A Serfa-managed log in `~/.serfa` would change the `brew services` log location and require more code. Permissions alone would still allow another account to fill the disk with `401` requests. |
| Unknown keywords (#11, 15 November 2026) | Reject them in 2020-12 with their paths. Allow agent-defined `x-` keys and reject `false`. | The standard permits unknown keywords. A typo could silently disable a rule and allow every answer. |
| `format` (#11, 6 November 2026) | Validate it for every draft. | Treat it as an annotation as allowed in 2019-09 and 2020-12. An agent that sets `format: email` could get `valid: true` for `"bob"`. |
| ID rule (#11, 5 November 2026) | Strict ASCII with letters, digits, `.`, `_`, and `-`, up to 128 characters. Reserve `.` and `..`. | An NFC-normalized Unicode ID would need a normalization dependency, URL encoding, and support for visually indistinguishable characters, such as Cyrillic “а” and Latin “a”. |

## Open questions

See the [v2 open questions](contract-v2.md#open-questions).
`serfa mcp-headers` resolves token exposure through the old
`claude mcp add --header` command for Claude Code. See
[Server proof](#server-proof-17). V3 also leaves these items open.

- Cursor pagination for `GET /questions` (#11). The dashboard and
  `serfa list` read the full list in a single response today.
- Ordering relies on an implicit `rowid`, which `VACUUM` can renumber.
  The CLI's `dump` uses `VACUUM INTO`. The cursor in #11 needs an
  explicit column, such as an `INTEGER PRIMARY KEY` or sequence,
  that also preserves this order.
- The `GET /questions` response grows as the database grows because
  Serfa keeps all data. Measure it before adding a summary view.
- **Quotas and rate limiting (#17).** Resolved in
  [contract v8](contract-v8.md#limits): a form bounds what it takes from its
  link.
