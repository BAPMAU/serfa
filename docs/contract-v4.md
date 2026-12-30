# Serfa contract v4 — Standalone pages and answer provenance

> **An earlier contract.** `/questions` is `/forms` since [v7](contract-v7.md),
> and MCP is gone since [v6](contract-v6.md).
> For what Serfa does now, read the [CLI reference](cli.md) and the
> [current contract](https://github.com/BAPMAU/serfa/blob/main/README.md#reference-and-contribution).

[Contract v3](contract-v3.md) still applies to questions, the dashboard,
MCP, and server proof. V4 adds standalone pages and answer provenance.
Standalone pages stay in the database until they are deleted.

## HTTP routes

| Route | Access | Result |
|---|---|---|
| `PUT /pages/{id}` | Bearer | Accepts an `application/x-tar` archive. Atomically replaces all files. Returns `200 {"url": "..."}` with a stable link. |
| `GET /pages` | Bearer | Returns pages ordered by latest update first. Each entry contains `id`, `url`, `files`, `bytes`, and `updated_at`. |
| `DELETE /pages/{id}` | Bearer | Removes the page and its files. Returns `204`, or `404` if the page is missing. |
| `GET /p/<key>/<id>/<path>` | Page key | Serves the requested file. An empty path serves `index.html`. A link without the trailing slash redirects to the link with the slash. |

The ID has one to four slash-separated segments and is at most 128
characters long. Each segment uses ASCII letters, digits, `.`, `_`, or `-`.
Empty segments, `.`, and `..` are rejected.

The archive must contain `index.html` at its root. Its `<body>` must contain
an element or text when parsed as a browser would parse it. A comment,
`<script>`, or `<style>` left open and consuming the page is rejected.
For an entry point larger than 1 MiB, Serfa parses only the first 1 MiB
(ending at a UTF-8 character boundary). It accepts the upload only if that
prefix already contains an element inside its body, non-whitespace body text, or a
frameset. An unfinished token at the cutoff is not completed as if the file
ended there. A page with a larger head can therefore be rejected even if
its body appears later. The error advises moving scripts and styles into
separate files. This bounds the blank-page check; it does not validate the
rest of a large entry point. Pages up to 1 MiB retain the full-file check.
The check, here and on `PUT /questions/{id}/page`, stops at the first
confirmed body content. A page it cannot judge within 524,288 parsed nodes
or 33,554,432 units of parsing work is accepted: it was not shown to be
blank. For each token, one unit is an element the parser holds open or may
reopen, or an attribute of it. Comparing, copying, and merging the attributes
of one tag counts too, repeated names included. An ordinary page stays far
below: only thousands of nested elements, or thousands of attributes in one
tag, reach that bound before any body content. Both bounds depend on the page
alone, so a page gets the same verdict on a busy machine. As a safety net,
Serfa looks at the clock after every 4 KiB it reads: past 30 seconds, it reads
no further and accepts the page. It does not interrupt a token.
Serfa accepts only regular files and ignores directory entries. Each file
path must be unique, relative, encoded in UTF-8, and at most 256 bytes.
Empty segments, `.`, `..`, backslashes, and control characters are
rejected. The extension sets the content type. Supported extensions are
`html`, `css`, `js`, `json`, `svg`, `png`, `jpg`, `jpeg`, `gif`, `webp`,
`avif`, `ico`, `woff2`, `woff`, `txt`, `csv`, and `pdf`.

Invalid entries return `400 request_invalid` with their path in `details`.
Above 64 MiB of files, 1,000 files, or a 68 MiB tar archive on the wire,
Serfa returns `413 payload_too_large` and closes the HTTP/1 connection.
A rejected upload leaves the previous page intact.

SQLite has stored these files since schema version 2. `dump` includes
them, and `restore` revalidates IDs, paths, extensions, sizes, and entry
files. An older backup is migrated on load. The `pages` count in both `dump`
and `restore` refers to question pages.

## Threat model

Question pages are trusted under the v3 contract. Serfa treats standalone
pages as untrusted content. Every `/p/…` response includes
`Content-Security-Policy: sandbox allow-scripts allow-popups allow-popups-to-escape-sandbox allow-forms allow-modals allow-downloads`,
`X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, and
`Cache-Control: no-cache`.

The key is the HMAC-SHA256 of the ID, using `serfa-page:` followed by the token
as the HMAC key. Before reading the database, Serfa compares the key with
the HMACs of possible ID prefixes. A wrong key returns `401`. A valid key
with an unknown ID or file returns `404`. The link grants access to the
entire page and stays valid while the token stays the same. It may appear
in browser history or reach a process listening on the port while Serfa is
stopped. The log masks keys in the path.

| Surface | Protection | Test |
|---|---|---|
| Standalone page scripts and assets opened directly | HTML and SVG have an opaque origin. Content types are fixed and `nosniff` applies. The origin guard rejects writes with `Origin: null`. | `standalone_page_is_sandboxed`, `standalone_page_types` |
| Standalone page link | A key per page, separate from question and dashboard keys. | `standalone_page_keys` |
| Path | Decode once per segment, look up the exact path in the database, and keep directory listings disabled. | `standalone_page_paths` |
| Size | 64 MiB of files and 1,000 files. | `standalone_page_limits` |
| Hosting started by a session or skill | Publish through `serfa publish`. | `the_skill_never_serves_a_page_itself` |
| Listen address outside loopback | Rejected at startup before binding or creating a database or token. Valid addresses are `127.0.0.1`, `[::1]`, and `localhost` when it resolves only to loopback. `0.0.0.0` and `::` are rejected. The `Host` guard still protects against DNS rebinding. | `an_address_off_loopback_is_refused`, `serve_listens_on_what_it_checked` |
| `Host` header | Exactly one value of the form `host` or `host:port`. The host is `localhost`, `127.0.0.1`, or `[::1]`. As in the CLI, the port is between 1 and 65535 with no leading zero. User information, a path, query, fragment, empty or non-numeric port, space, or second `Host` header returns `403 forbidden_origin` on every route, including `/mcp` (#131). The origin guard checks `Origin` against that same `Host`. The error quotes up to 64 escaped characters of the received header. The log omits the header (#135). An absolute-form target (`GET http://host/path`) returns `403 forbidden_origin` even when it names Serfa. RFC 9112 gives the target priority over `Host` and Serfa serves only origin requests (#135). | `host_is_a_strict_authority`, `a_refused_host_is_cut_and_escaped`, `a_target_in_absolute_form_is_refused`, `loopback_only` |

Relative images, stylesheets, and classic scripts load. The opaque origin
blocks access to Serfa's storage. Without CORS, it also blocks fonts,
modules, and `fetch` reads, even for neighboring assets. V3's loopback and
origin guards also apply to the new routes. V4 keeps the v3 MCP tools.

## Answer provenance (#17)

Each JSON answer includes `provenance`, the credential the server verified
when it stored the answer. MCP, HTTP responses, and SSE events expose this
field.

| Value | Credential |
|---|---|
| `account_token` | The account token sent as Bearer. It takes priority if the question key is also valid. |
| `question_key` | The question key sent in the authorized cookie. |
| `unknown` | No credential was recorded, such as for an answer created before SQLite schema version 3. |

The body of `POST /questions/{id}/answers` accepts only `answer` and
`comment`. Serfa derives provenance from authentication. The answer and
comment are still untrusted regardless of the credential. Provenance leaves
the author's identity and any human involvement unknown.

SQLite schema version 3 assigns `unknown` to existing answers. `dump` and
`restore` preserve the field. Restoring an older backup applies the same
default. `restore` takes provenance from the backup as provided. A backup
edited with `sqlite3` may contain changes to provenance or any other row
data. Only the token holder can restore it.
