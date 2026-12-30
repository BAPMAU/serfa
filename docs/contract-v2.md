# Serfa contract v2

> **An earlier contract.** `/questions` is `/forms` since [v7](contract-v7.md),
> and MCP is gone since [v6](contract-v6.md).
> For what Serfa does now, read the [CLI reference](cli.md) and the
> [current contract](https://github.com/BAPMAU/serfa/blob/main/README.md#reference-and-contribution).

This contract describes the guarantees Serfa makes to agents using MCP and
pages or scripts using HTTP. The Rust server (`server/`) follows
[contract v3](contract-v3.md), which builds on v2 and adds the dashboard.
The Go prototype, retired during the switch to Rust (#13), followed
[contract v1](contract-v1.md).

V2 builds on v1 and adds a **per-user token** (#12). Only the account
running Serfa can read and write its questions directly.

- Each request carries the token in `Authorization: Bearer`. A page uses its
  question key in a cookie.
- A page opens through the link returned when it is uploaded. The link
  includes the question key. Only the server and its authenticated clients
  use the account token.
- Serfa sends no CORS headers. A write with an `Origin` header must come
  from Serfa's own origin.
- A `401` already uses the error format from #11.

## Request flow

```mermaid
sequenceDiagram
  participant A as Agent
  participant S as serfa
  participant P as Browser page
  A->>S: MCP create_question {id, schema} (Bearer)
  A->>S: PUT /questions/{id}/page (Bearer)
  S-->>A: 200 {"url": "…/questions/{id}/page?key=…"}
  A->>S: GET /questions/{id}/events (Bearer, Monitor)
  P->>S: GET /questions/{id}/page?key=…
  S-->>P: 200, serfa_key cookie, transition page to /questions/{id}/page
  P->>S: GET /questions/{id}/page, then GET /questions/{id} (cookie)
  P->>S: POST /questions/{id}/answers {answer, comment} (cookie)
  S-->>P: 201 with the answer (valid, errors)
  S-->>A: event: the answer
  A->>S: MCP get_question {id} (Bearer)
```

## Token

- On the first start, Serfa creates a `token` file next to the database with
  mode 0600. It contains 32 random bytes encoded as 64 hexadecimal characters.
  With the default settings, the file is `~/.serfa/token` in a directory
  with mode 0700.
- Serfa reads the same token each time it starts. It restores mode 0600 if
  other accounts can read the file. A file without exactly 64 hexadecimal
  digits prevents startup. Deleting the file makes Serfa create a new token.
- Agents and scripts send `Authorization: Bearer <token>` on `/mcp` and
  `/questions…`. The authentication scheme is case-insensitive.
- Keep the token out of command arguments. On macOS, another account can
  read command lines with `ps`. Give the token to `curl` on standard input.

```sh
printf 'header = "Authorization: Bearer %s"\n' "$(cat ~/.serfa/token)" | curl -K - http://127.0.0.1:7777/questions
claude mcp add -s user --transport http serfa http://127.0.0.1:7777/mcp --header "Authorization: Bearer $(cat ~/.serfa/token)"
```

The historical `claude mcp add` command exposed the token as an argument
for the duration of the command. See the [open questions](#open-questions).

## Question page

Links and cookies carry a question key. Links appear in the agent
conversation, the context sent to the model provider, and browser history.
Cookies go to **all ports** on the host. This includes other accounts'
servers on `127.0.0.1`. The question key is the hexadecimal HMAC-SHA256 of
the decoded question ID, using the token as the HMAC key.

1. `PUT /questions/{id}/page` uploads the page and returns
   `200 {"url": "http://<host>/questions/{id}/page?key=<key>"}`. The agent
   shares this link.
2. On `GET /questions/{id}/page?key=<key>`, Serfa verifies the key and
   responds with `200`, a cookie, and an HTML transition page.
   - `Set-Cookie: serfa_key=<key>; HttpOnly; SameSite=Strict; Path=/questions/{id}`.
   - `Referrer-Policy: no-referrer` and a `<meta http-equiv="refresh">` to
     `/questions/{id}/page` without the key.

   After a cross-site link, the browser treats an HTTP `303` redirect as a
   cross-site request and withholds the `Strict` cookie. The HTML
   transition starts a new request from Serfa's origin and sends the cookie.
3. The page calls Serfa from the same origin. The browser sends the cookie
   with each `fetch`.

The key grants access to four routes for its question.
`GET /questions/{id}`, `GET /questions/{id}/page`,
`GET /questions/{id}/events`, and `POST /questions/{id}/answers`.
Other questions, `/mcp`, `GET /questions`, and page upload require
their own credentials. The key stays valid across restarts as long as
the token stays the same. A link with the wrong key or the token returns
`401`.

**Question pages are trusted.** They share Serfa's origin. Cookie `Path`
does not isolate them, so a page script can read and answer any question
whose page this browser has opened. This was verified in the built-in browser
on 4 November 2026. A client must hold the token to upload a page. Agents
can design pages freely, but they must write the page themselves, escape
text from other sources, and pin any third-party script and verify its
integrity with SRI. A CSP `sandbox` would isolate each page and also take
away its cookie. In a test, a sandboxed page got `401` for its own question.

## Data model

V2 keeps the [v1 data model](contract-v1.md#data-model). Questions are
immutable (`id`, `schema`, `created_at`, `answers`). Answers are append-only
(`answer`, `comment`, `valid`, `errors`, `created_at`), using `flag` mode.

## MCP tools

V2 keeps the [v1 tools](contract-v1.md#mcp-tools).
`create_question {id, schema}`, `get_question {id}`, and `list_questions {}`
use `POST /mcp`. Without a valid token, `/mcp` returns `401` before it
establishes an MCP session.

## HTTP routes

| Route | Access | Body | Success | Errors |
|---|---|---|---|---|
| `GET /questions` | Bearer | | `200`, question list | `401` |
| `GET /questions/{id}` | Bearer or key | | `200`, the question | `401`, `404` |
| `POST /questions/{id}/answers` | Bearer or key | `{"answer": <json>, "comment": "..."}` | `201`, the stored answer with `valid` and `errors` | `400` unreadable body, `401`, `403` origin, `404`, `422` missing both `answer` and `comment` |
| `PUT /questions/{id}/page` | Bearer | Raw HTML, up to 1 MiB | `200`, `{"url": "…/page?key=<key>"}`. Replaces any existing page. | `400` empty page, `401`, `403` origin, `404`, `413` page too large |
| `GET /questions/{id}/page?key=<key>` | Key | | `200`, `serfa_key` cookie and HTML transition page | `401` |
| `GET /questions/{id}/page` | Bearer or key | | `200`, `text/html; charset=utf-8`, the page as uploaded | `401`, `404` unknown question or missing page |
| `GET /questions/{id}/events` | Bearer or key | | `200`, `text/event-stream`, open until the client disconnects | `401`, `404` |

Any route, including an unknown route, returns `401` without a valid
credential. The `401` body follows the format from #11 and includes
`WWW-Authenticate: Bearer`.

```json
{"error": {"code": "unauthorized", "message": "missing or wrong token: send Authorization: Bearer <token>, …"}}
```

Other errors keep the v1 body, `{"error": "<message>"}`, until #11.

**Planned after v2:** `POST /questions {id, schema}` for the CLI (#3,
milestone 3), with Bearer authentication and the same errors as
`create_question`.

The event stream follows [v1](contract-v1.md#http-routes). `id` is the
answer position, `data` is the answer on one line, and `?after=N` resumes
after the first `N` answers.

## Origins

- **CORS.** Browser pages are served from Serfa's origin. Agents and scripts
  omit `Origin`. Serfa sends no CORS headers for any origin, including
  `null` (a `file://` page or a sandboxed iframe) and other loopback ports.
  The browser prevents those origins from reading the responses.
- **Writes.** A method other than `GET`, `HEAD`, or `OPTIONS` with an
  `Origin` header must name Serfa itself. The origin must use `http://` or
  `https://` followed by the same `host:port` as `Host`. A mismatch returns
  `403`. To the browser, `127.0.0.1:9999` and `127.0.0.1:7777` are
  same-site, so a page on the other port would send the key with its
  `POST`.
- **Host.** `Host` must be a loopback host (`localhost`, `127.0.0.1`, or
  `[::1]`). Serfa returns `403` for other hosts to block DNS rebinding.

Browser pages must be hosted by Serfa to call it.

## Decisions (4 November 2026)

| Topic | Selection | Alternatives considered |
|---|---|---|
| Page cookie | A key per question. HMAC-SHA256 of the ID with the token as the HMAC key, scoped to `Path=/questions/{id}` and the page routes. | The account token, which would give every server on `127.0.0.1` full access, including `/mcp`. A single key for all pages, which would expose every question if leaked. |
| Page link | The key returned by `PUT /questions/{id}/page`. | The token, which would give full access if present in history or the conversation. A key computed by the agent, since `openssl -hmac` would expose the token in arguments. A single-use code, which would require server state to protect a key scoped to one question. |
| Page isolation | Trusted pages that the agent can design freely, using escaping and SRI. | CSP `sandbox` with a key injected into the page, which would change the contract and require rewriting pages. A per-question origin on `*.localhost`, which might fail to resolve in Safari. |
| Accepted origins | Serfa's origin only, with CORS disabled. | Loopback CORS with Bearer authentication, which had no known use case and could leak the token with the page. The v1 list without `null`, which would allow replies to be forged from another port. |
| Token location | Next to the database (`-data`), at `~/.serfa/token` by default. | A fixed path that would ignore `-data`. |

## Open questions

See the [v1 open questions](contract-v1.md#open-questions-for-milestone-2).
V2 also left these items open.

- `claude mcp add --header` exposes the token in the command line while it
  runs, then stores it in `~/.claude.json` with mode 0600.
- Anyone who reads a question's link or cookie can read and answer that
  question. A single-use code could keep the key out of the conversation.
- #11 covers the error code table and the `{"error": {"code", …}}` format
  for the remaining errors.
