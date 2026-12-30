# Serfa CLI reference

Use the `serfa` command to create forms, read and stream answers, publish
HTML pages, and back up the local database. The CLI works with the running
Serfa server and is the way in for scripts and agents. For a first walkthrough, see the
[quick start](https://github.com/BAPMAU/serfa/blob/main/README.md#quick-start).

## HTTP API client

The CLI talks to the running server over HTTP. Only the server opens the
live SQLite database.

```mermaid
flowchart LR
  T["serfa list · show · answer · ask · upload · close · reopen · link · watch · publish · pages · unpublish · dump · restore"] -->|"HTTP + Bearer (loopback only)"| S["serfa serve (brew services)"]
  P["Page · browser"] -->|"/forms…"| S
  S --> DB[("~/.serfa/serfa.db")]
  S -.->|"Answer events for serfa watch"| T
```

- **One writer.** The instance lock (#11) rejects a second process. Direct
  access would fail while the service is running, which is the normal
  state under `keep_alive`.
- **Answer notifications.** An internal server signal wakes the `events`
  stream when the CLI posts an answer. Writing directly to the database
  would leave waiting agents unaware.
- **One schema version.** After a `brew upgrade`, the new binary may be
  on disk while the old service still runs. HTTP lets the new CLI follow
  the contract with the old server. Opening the database directly could
  migrate it while the old server is using it.
- **Shared rules.** The server handles schema validation, validation
  results, and answer provenance for all clients.

The CLI requires a running server. Otherwise, it exits with `6` and the
message `server_unreachable: serfa does not answer on 127.0.0.1:7777: start it with brew services start serfa`.
On Linux, the messages name the
[systemd user unit](https://github.com/BAPMAU/serfa/blob/main/docs/linux.md) instead:
`systemctl --user start serfa` and `systemctl --user restart serfa`.

### What the CLI sends and where

- **Token.** The CLI reads the `token` file next to the database. By default
  it reads `~/.serfa/token`. With `--data PATH`, it reads the file next to
  that database instead.
  It sends `Authorization: Bearer <token>` on each authenticated request
  and keeps the token out of command arguments and environment variables.
  Other accounts can read command lines with `ps`. A missing, unreadable,
  foreign-owned, or publicly readable file gives exit code `7`. This also
  applies to a symbolic link, even to the correct token. The CLI opens
  the file without following links and verifies the owner and permissions
  on the open file to prevent a swap between verification and reading.
- **Address.** The CLI uses `--addr` or `SERFA_ADDR`, defaulting to
  `127.0.0.1:7777`. It accepts only `127.0.0.1`, `localhost`, or `[::1]`,
  optionally followed by a port from 1 to 65535 with no leading zero.
  Other addresses give exit code `2`, and the message says where the address
  comes from, such as `192.0.2.1:7777 (from SERFA_ADDR)`. After verification,
  the CLI pins `localhost` to the address that proved it holds the token. A
  browser resolves it again, so `dashboard` rejects `localhost`.
- **Client identification.** The CLI sends `User-Agent: serfa-cli/<version>`.
  The server ignores it because any client can set it. The
  [provenance](contract-v4.md#answer-provenance-17) of a CLI answer is
  `account_token`, as for any client that uses the token.
- **A port held by another account (#17).** Another account can listen
  while Serfa is stopped. Before sending the token, every client command,
  including `dashboard`, checks [server proof](contract-v3.md#server-proof-17)
  through `GET /proof`. Only the token holder can answer the random
  challenge for that address. A proof relayed from another address or
  port is invalid. If verification fails, the CLI exits with
  `7` (`server_unverified`) without sending the token or showing the
  response. A degraded server gives `503` without a proof, and the CLI
  points the user to the server log. Later requests go to the verified
  address even if `localhost` resolves to both loopback IPs. The proof
  adds one round trip per command, with a timeout of 5 seconds.

## Invocation

```text
serfa serve [--addr ADDR] [--data PATH] [--public-url URL]
serfa <command> [--addr ADDR] [--data PATH] [--json] …
serfa [help | --help | --version]
```

- **`serfa` alone prints the help**, as `serfa help` and `serfa --help` do,
  and exits with `0`. Up to 0.2.1 it started the server: write
  `serfa serve`. Options without a command, such as `serfa --data PATH`,
  started it too. They now give exit code `2`, so that a service written that
  way shows a failure.
- **`serve` binds to loopback only** (#110). `--addr` follows the CLI
  rules above and every resulting address must be loopback. `0.0.0.0`,
  `[::]`, a network address, or a `localhost` mapped elsewhere by
  `/etc/hosts` gives exit code `2` before listening or creating a
  database or token. A `Host` guard alone is insufficient because network
  clients can set `Host: 127.0.0.1`.
- **`--public-url https://HOST[:PORT]`** goes with `serve` only. It gives the
  address at which an HTTPS proxy of the machine publishes Serfa. Serfa then
  answers there too, and every link starts with it, including those of the
  other commands. Any other form gives exit code `2`. Without the option,
  `serve` reads the address kept by [`public-url`](#public-url-httpshostport--off).
  See [contract v8](contract-v8.md#a-public-address),
  [contract v9](contract-v9.md), and the [Tailscale guide](tailscale.md).
- Long options use `--long` and can appear before or after a command.
  The legacy single-dash form (`-addr`, `-data`, `-version`) is still valid.
- `--name=VALUE` is the same as `--name VALUE`. An option without a value, such
  as `--json`, refuses one.
- A command refuses an option it does not take, with exit code `2`, before it
  does anything. `serfa serve --comment x` does not start the server.
- The last value wins if an option is repeated. A caller can override
  `--addr` from an alias.
- `--` ends option parsing. `serfa show -- -x` reads the ID `-x`.
  `--json` has an effect only when parsed as an option.
  `--comment --json` sets the comment to `--json`.
- `show`, `answer`, `watch`, `upload`, and `link` refuse an empty form ID, `.`,
  and `..` with exit code `2`: `serfa show "$ID"` with a variable that is not set
  names no form.
- `--json` changes standard output and standard error, including for
  usage errors. See [Output](#output).

## Commands

| Command | Purpose | Route | Success |
|---|---|---|---|
| `help`, or `serfa` alone | Print the help | None | `0` |
| `serve [--addr] [--data] [--public-url]` | Start the server | | Runs until `SIGTERM` |
| `list [<prefix>] [--pending]` | List forms and their state | `GET /forms` (all pages) | `0` |
| `show <id>` | Show a form, its schema, and its answers | `GET /forms/{id}` | `0` |
| `answer <id> <json \| -> [--comment TEXT]`, or `answer <id> --comment TEXT` | Submit an answer | `POST /forms/{id}/answers` | `0`, even when stored with `valid: false` |
| `ask <id> --schema <file \| -> [--page <file>] [--supersedes <id,…>] [--follows <id,…>]` | Create a form and optionally upload its page | `POST /forms`, then `PUT /forms/{id}/page` | `0` |
| `upload <id> <page.html>` | Set or replace the page of a form | `PUT /forms/{id}/page` | `0` |
| `close <id>… [--superseded-by <id>] [--comment TEXT]` | Close forms | `POST /closures` | `0` |
| `reopen <id>…` | Reopen closed forms | `POST /reopenings` | `0` |
| `link <id> --follows <id,…>` | Record that a form follows others | `POST /forms/{id}/links` | `0` |
| `watch <id> [--after N]` | Follow answers until interrupted or the form closes | `GET /forms/{id}/events` | `0` on `SIGTERM` or a closed pipe, `130` on `Ctrl-C`, `8` once the form closes |
| `watch <id> [--after N] --cycle C [--interval-seconds S] --json` | Wait for an answer, closure or checkpoint | `GET /forms/{id}/events`, then `GET /forms/{id}` on the first answer | `8` on closure, otherwise `0` on answer or checkpoint |
| `publish <id> <page.html> [<asset>…]` | Publish or replace a standalone page | `PUT /pages/{id}` | `0` |
| `pages [<prefix>]` | List standalone pages | `GET /pages` | `0` |
| `unpublish <id>` | Remove a standalone page | `DELETE /pages/{id}` | `0` |
| `public-url <https://HOST[:PORT] \| off>` | Keep the public address for the next starts, or forget it | None | `0` |
| `dump <file>` | Copy the database to a SQLite file | `GET /admin/dump` | `0` |
| `restore <file>` | Replace the database with a backup | `POST /admin/restore` | `0` |
| `dashboard` | Print the dashboard link | `GET /proof` only | `0` |

Each client command, except `public-url`, calls `GET /proof` before sending
the token (#17). The CLI leaves retries to the caller because a second attempt could
create a duplicate (#11).

### `list`

`serfa list [<prefix>] [--pending]` prints one line per form, newest first.
The title is the schema's `title`, or blank when absent.

```text
ID                         STATE     ANSWERS  CREATED           TITLE
cli-input-20261104-1010    pending   0        2026-11-04 10:10  Enter an answer
logo-color-20261103-2215   answered  2        2026-11-03 22:15  Logo color
```

| State | The form |
|---|---|
| `pending` | waits for a valid answer: it has none, or its last answer does not match the schema |
| `answered` | is open, and its last answer is valid |
| `closed` | is closed, whatever was answered |

The states are the tabs of the [dashboard](dashboard.md), which applies the same
rule in the browser. The two must stay the same: change them together, and
their common test cases in `server/tests/states.json`.

`--pending` lists only the pending forms. A prefix lists only the forms whose ID
starts with it, letter for letter, as [`pages`](#standalone-pages-75) does. Both
work with `--json`.

Dates are in local time. The server returns all forms in a single
response.

After the list, one line on standard error says which Serfa gave it, and
where the address comes from: `from --addr`, `from SERFA_ADDR`, or
`the default address`.

```text
serfa on 127.0.0.1:7777 (the default address)
```

With `--json`, returns an array of form objects including answers, each with
the `state` that the CLI adds, and leaves standard error empty.

### `show <id>`

```text
logo-color-20261103-2215 · Logo color · created 2026-11-03 22:15
The color the logo will use everywhere.

Questions
  color*   one of: blue, red, green     The main color
  note     string                       Anything to add

Answers (2)
  1  2026-11-03 22:35  valid
     {"color": "blue"}
     comment: fine by me
  2  2026-11-03 22:40  invalid: /color must be one of blue, red, green
     {"color": "pink"}

Page: http://127.0.0.1:7777/forms/logo-color-20261103-2215/page?key=…
```

- `*` marks a required field. A schema without object properties is
  pretty-printed as JSON under `Schema`.
- A closed form shows `Closed <date> · <reason> · <provenance>`
  under its title, then its comment, if any. An open form that was
  closed before shows `Reopened <date>`. Links come in a
  `Links` section after the answers, one per line: relation, ID, state
  ([contract v5](contract-v5.md#question-view)).
- `Page` appears only when the form has one
  (`HEAD /forms/{id}/page`). The CLI computes its keyed link using
  the token and the same function as the server. The link carries only
  the key for that form, as in contract v2.

With `--json`, returns the full form object. The CLI adds `page_url`, the same
link as `Page`, or `null` when the form has no page.

### `answer <id> <json | -> [--comment TEXT]`

See [Enter an answer](#enter-an-answer) for input formats.

**`flag` mode.** The server stores answers that fail validation.
The CLI exits with `0` because the answer was recorded and a failure
could cause a script to submit it again. In text mode, each mismatch
goes to standard error. With `--json`, standard error is reserved for
errors, and `valid: false` appears in the stored answer object.

```text
warning: answer stored with valid: false
  /color: must be one of blue, red, green
```

**Connection loss during submission.** If the connection drops after
sending the request, the answer might already be stored. The CLI exits
with `6` and reports
`the answer may have been stored: check with serfa show <id>`.
The HTTP client leaves all retries to the caller, even after a drop it
might consider safe to retry.

**Closed form.** The server keeps an answer to a closed form like
any other, but nobody waits for it
([contract v5](contract-v5.md#closure)).

Text output shows the stored answer in the same format as `show`.
The server omits its position from the response, so the CLI omits it too.

With `--json`, returns the stored answer object.

### `ask <id> --schema <file | -> [--page <file>]`

Creates the form. `--schema -` reads the schema from standard input.
The CLI checks JSON syntax before sending a request (exit code `4`).
The server validates the schema itself. The CLI reads files before making
requests and caps each at 1 MiB. It also checks that the full request body
(`{"id", "schema"}`) fits the server's 1 MiB limit. A path such as
`/dev/zero` that is not a regular file, or an unreadable file, gives `2`.
An oversized file, an empty page, a page the server would reject because
it displays nothing, or invalid UTF-8 gives `4` before the form is
created. Whitespace outside the JSON specification invalidates a schema.

With `--page`, the CLI then uploads raw HTML up to 1 MiB. An agent can
start from `skills/serfa/page.html` for values or `briefing.html` for a
decision. A page that calls the addresses of before contract v7 gives the
[warning of `upload`](#upload-id-pagehtml).

```text
created logo-color-20261103-2215
page: http://127.0.0.1:7777/forms/logo-color-20261103-2215/page?key=…
```

The page link is returned by `PUT /forms/{id}/page` under contract v2
and includes the form key. If the form is created but the page
upload fails, the CLI reports the failure and returns its exit code.
The form already exists: send just its page with
[`serfa upload`](#upload-id-pagehtml), as the message says. Recreating the
form returns `form_exists`.

`ask` uses `POST /forms` under [contract v3](contract-v3.md#http-routes).
It accepts `{id, schema}` and returns `201` with the form. It reports
invalid IDs, IDs in use (`409`), and invalid schemas. Like `GET /forms`,
creating a form requires the Bearer token. A page key grants access
only to its form's routes, including submitting answers.

`--supersedes` closes each form it names, superseded by the new one,
and `--follows` links the new one to those it names without closing
them. Both take IDs separated by commas, which no ID holds. The creation,
its closures, and its links happen together or not at all: a form to
supersede that is closed already gives `form_closed` and exit code
`5`, an unknown one `form_not_found` and `3`, and nothing is created.

With `--json`, returns the new form. A successful `--page` upload
adds `page_url`, like `GET /forms`. If the upload fails, standard
output still contains the form and standard error contains the error.

### `upload <id> <page.html>`

Sends an HTML file as the page of a form that exists: its first page, or
the one that replaces it. Use it to correct a page, or when `ask` created
the form but not its page. Prints the page link, which stays the same
from one page to the next.

```text
serfa upload logo-color-20261103-2215 page.html
http://127.0.0.1:7777/forms/logo-color-20261103-2215/page?key=…
```

| Case | Result |
|---|---|
| Unknown form | `form_not_found`, exit code `3`. Nothing is created. |
| Empty file, page that displays nothing, invalid UTF-8, or more than 1 MiB | Exit code `4` before the page is sent, as with `ask --page`. The form keeps the page it had. |
| Missing file, or not a regular file | Exit code `2` |
| Closed form | The page is replaced, exit code `0`. The form stays closed. |
| Connection lost after the page left | Exit code `6`: `the page may have been uploaded: check with serfa show <id>`. Sending it again is safe. |

**Old addresses.** The addresses of a form changed from `/questions/…` to
`/forms/…` with [contract v7](contract-v7.md#what-was-made-before-v7). When a
script of the page still calls the old ones, `upload` and `ask --page` say so on
standard error, in both output modes, and send the page as it is:

```text
warning: page.html: its script calls /questions/…, which is /forms/… since contract v7: correct it and send the page again
```

The addresses of other sites, and the text outside the scripts, give no
warning. A page that builds the address in another way is not recognized.

The answers stay. A page already open in a browser shows the new one once
reloaded. To publish a page without a form, use
[`publish`](#standalone-pages-75).

With `--json`, returns `{"url": "…"}`.

### `close <id>… [--superseded-by <id>] [--comment TEXT]`

Closes each form named ([contract v5](contract-v5.md#closure)):
superseded by the form of `--superseded-by`, or cancelled without it.
The closures happen together or not at all. A form closed already
gives `form_closed` and exit code `5`; an unknown one,
`form_not_found` and `3`. The provenance of a CLI closure is
`account_token`.

```text
serfa close retention-v1 retention-draft --superseded-by retention-v2 --comment "doublons"
closed retention-v1: superseded by retention-v2
closed retention-draft: superseded by retention-v2
```

A long comment closes fewer forms at once: past
[1 MiB in all](contract-v8.md#closing-many-forms), nothing closes, with
`closure_too_large` and exit code `4`.

With `--json`, returns the array of `POST /closures`, one `{"id",
"closure"}` per form. It leaves out the comment, which `serfa show` gives.

### `reopen <id>…`

Reopens each form named, together or not at all: its closure goes, its
answers and links stay ([contract v5](contract-v5.md#reopening)). A
form open already gives `form_open` and exit code `5`; an unknown
one, `form_not_found` and `3`.

```text
serfa reopen retention-v1 retention-draft
reopened retention-v1
reopened retention-draft
```

The closure ended every `watch` on the form, and nothing starts them
again. An answer read together with the closure was read, not acted on:
`--after` would skip it. Read the form again with
`serfa show <id> --json` and act on every answer not handled yet, including
those sent while the form was closed. To wait for another, run
`serfa watch <id> --after <N>` with the number of answers just read.

With `--json`, returns the array of `POST /reopenings`, one `{"id",
"reopened_at"}` per form.

### `link <id> --follows <id,…>`

Records that the form follows each form named, separated by
commas, without closing anything. A link already there stays as it is.
Prints the form as `show` does, or with `--json` the form object.

### `watch <id> [--after N]`

Prints one line per answer as it arrives, starting with existing answers
after the first `N`. When the form closes, it prints the closure as
its last line and exits with `8`; a watch on a form closed already
prints its answers, then the closure, and exits with `8` at once.
The command exits with `0` on `SIGTERM`, `130` on
`Ctrl-C` so a shell loop can stop, and `6` if the stream closes, including after a restore
(`serfa closed the stream of <id>`, with the cause). It accepts SSE lines
ending in `\n`, `\r\n`, or `\r`. An event larger than 8 MiB gives exit
code `1` because the stream is inconsistent with Serfa's limits. Line
breaks in comments are shown as `\u{a}` to keep each answer on one line.

```text
3  2026-11-04 10:12  valid  {"choice": "http"}  comment: ok
closed  2026-11-04 10:20  superseded by choice-v2  account_token  comment: see v2
```

With `--json`, prints one answer object per line, equivalent to the SSE
`data`. Multiple data lines are folded into one line of JSON. The closure
line is the data of the `closed` event, `{"closure": {...}}`, which no
answer line has ([contract v5](contract-v5.md#events)). Exit code `8`
leaves standard error empty. To read only the first line, use
`serfa watch <id> --after <N> --json | head -n 1`. The command monitors
standard output and exits silently with `0` as soon as the reader
disconnects, even before the next answer arrives.

### Bounded waits for agents

```sh
serfa watch q1 --after 0 --cycle 1 --json
```

Start with cycle 1 and the number of answers already read (initially 0).
The command uses the same events stream as a continuous watch.

| Outcome | Standard output | Exit |
|---|---|---|
| Open form | First unread answer, in the continuous watch format | `0` |
| Closed form | All unread answers, then `{"closure":{...}}` | `8` |
| Silence | One local checkpoint, never stored as an answer | `0` |

On the first answer the CLI reads the form once to check whether
a closure follows, even across multiple chunks of the stream. If the
deadline interrupts this check or a closure replay, the command exits
with `6`. Read the form again before acting. A cancellation ends
the decision, until someone [reopens](#reopen-id) the form. For a
replacement, inspect `closure.superseded_by`.

After 55 minutes of silence the first cycle returns this checkpoint.

```json
{"watch":"waiting","id":"q1","after":0,"cycle":1,"interval_seconds":3300,"next_cycle":2}
```

The host must deliver this line to the agent. If still waiting, run the
command again with `--cycle 2`, keeping the cursor and interval unchanged.
After an answer, read `serfa show q1 --json` to check for closure or more
responses. Only advance `--after` for answers actually read. A shell loop that hides
checkpoints from the agent cannot refresh model context.

The default leaves five minutes before an assumed one-hour cache expiry.
Set `--interval-seconds` (60 to 43200 inclusive) below the shorter of the cache
lifetime and host timeout. Cache reuse depends on the provider. Each
wake-up can cost a model turn. Cycles start at 1 and cover 12 hours of
silence (13 × 55 minutes and a final 5 minutes by default). The last
timeout emits `"watch":"expired"` and `"next_cycle":null`. Check once for
an answer sent at the deadline, then stop. The form stays open. The CLI derives
the budget from the arguments. Time between calls and repeated cycles
do not count toward it. Cycles run through 43200 divided by the interval,
rounded up. Invalid cycles or intervals, an interval without a cycle,
or a cycle without `--json` give exit `2`.

### Standalone pages (#75)

```sh
serfa publish reports/demo/2026-11-23 ./report.html figures styles.css
serfa pages reports/demo/ --json
serfa unpublish reports/demo/2026-11-23
```

`publish` serves the HTML as `index.html` and preserves relative paths of
the assets listed on the command line. A relative path starts from the
directory of the HTML file, not from the current one. Listing a directory
includes its contents recursively, except the `.DS_Store` files that the
macOS Finder leaves. The CLI rejects paths outside the HTML directory.
It follows no symbolic links when opening the HTML, its parent
directories, or its assets, except macOS aliases `/tmp` and `/var`. The
CLI exits with `4` before uploading if a file is not regular, uses an
extension outside [contract v4](contract-v4.md#http-routes), or the page
exceeds 64 MiB or 1,000 files. An `index.html` that displays nothing is
rejected by the server, also with `4`. For an entry point larger than
1 MiB, the server checks only the first 1 MiB and rejects it if that prefix
has no confirmed body content or frameset. Move large scripts and styles
into separate files so the body starts within that prefix. The 64 MiB
bundle limit is unchanged. Missing relative `src` or `href`
references are reported on standard error. Absolute URLs, paths
starting with `/` (including `//host/…`), fragment-only references,
and empty references are excluded from this check. The CLI names the first
100, then says how many others there are, and cuts the middle of a
reference longer than 1,000 bytes
([contract v9](contract-v9.md#what-publish-and-show-print)). The check has the
node and work bounds of the server's page analysis, and its 30-second
[safety net](contract-v4.md#http-routes): past them, `publish`
reports no reference, says `warning: references not checked: the HTML
file is too complex to analyze`, and uploads the page anyway.

The link uses the numeric address that provided server proof.
With `--json`, `publish` returns `url`. Publishing an existing ID
keeps its URL and replaces the files atomically. The page stays
available until it is removed.

`pages` lists pages in server order and filters IDs by literal prefix. For example,
`annonces` matches both `annonces/notes` and `annonces-archives/notes`.
With `annonces/`, only the first ID matches.
`--json` prints the array from [contract v4](contract-v4.md#http-routes).
`unpublish` is silent on success, or prints the removed ID with `--json`.
An unknown ID gives exit code `3`.

### `dashboard` (#34)

Prints only `http://<address>/#key=<dashboard key>` on standard output, or
`https://HOST[:PORT]/#key=<dashboard key>` if Serfa has a public address.
See [What serfa dashboard computes](dashboard.md#what-serfa-dashboard-computes-34).
The CLI derives the key from the token with the server function
`serfa::token::dashboard_key`. It contacts the server only for proof (#17).
A process holding the port could otherwise serve a page that reads the
fragment. The link keeps the address written in `--addr`, with
`localhost` rejected (exit code `2`). A browser resolves `localhost` on
each request and might connect to `[::1]`, where another account could
listen while Serfa uses `127.0.0.1`. The command prints the link for manual
opening because passing it to `open` would expose the key in `ps`.
Use the command from a human terminal to keep the link out of agent
conversations. It accepts no `--json` option.

### `public-url <https://HOST[:PORT] | off>`

Keeps the address that `serve` otherwise takes from `--public-url`, for a
service whose command line you do not write.

```text
$ serfa public-url https://box.example.ts.net
public address: https://box.example.ts.net, once serfa restarts (brew services restart serfa)
```

- **The same rule as `--public-url`.** Any other form gives exit code `2`, says
  what to write, and leaves the address kept as it was.
- **Where.** In the file `public-url`, mode 0600, beside the database of
  `--data`. Serfa need not run: the command contacts no server, so it refuses
  `--addr`. `dump` does not copy the file.
- **When.** `serve` reads it when it starts, never after. `--public-url` wins,
  and the file is then not read. The log says which one gave the address:
  `serfa links start with https://box.example.ts.net (from /Users/me/.serfa/public-url)`.
- **A file `serve` cannot use stops it** with exit code `2` before it listens,
  for the same reason as the option: a wrong address, a symbolic link, or a file
  that another account owns or can write. That account could otherwise send your
  links, and their keys, to an address of its own.
- **`off`** removes the file. With `--json`, the command returns
  `{"public_url": "https://…"}`, or `null` after `off`.

### `dump <file>` and `restore <file>` (#23)

These commands make and restore an exact SQLite copy. Use them to clean up
data by hand. Serfa currently keeps all data (#14). Both commands use the
running server's API.

```text
serfa dump ~/serfa-2026-11-04.db
dumped 42 forms, 57 answers, 12 form pages to /Users/me/serfa-2026-11-04.db
```

- **`dump`.** The server creates a consistent copy with `VACUUM INTO` in
  a temporary file in its data directory, sends it as
  `application/vnd.sqlite3`, and removes it. The CLI writes the output
  with mode 0600 because it contains all the data. It refuses to overwrite
  an existing file (exit code `2` before the first request). It first
  writes to a hidden neighbor called `.<name>.serfa-partial-<pid>`, then
  gives it the requested name with a hard link, once the full copy is there.
  On a file system without hard links, such as exFAT or FAT32 on a USB stick,
  it copies the neighbor to the requested file instead. That takes twice the
  space for a moment, and only a killed command can leave an incomplete file.
  Such a file system has no mode 0600 either: the way it is mounted decides
  which accounts can read the file.
  A failed transfer or interruption by `Ctrl-C` or `SIGTERM` removes the
  partial files. An interruption gives `130`. `serfa dump -` is rejected
  because the destination must be a file. The counts come from the copy,
  opened read-only. The CLI never opens the live database. With
  `--json`, returns `{"forms", "answers", "pages", "file"}`.
  If the completed copy exceeds the 1 GiB restore limit, the CLI keeps the
  file, exits successfully and warns on standard error in both output modes.
  Both commands include standalone pages and their assets, but do not count
  them: `form pages`, `pages` in JSON, is how many forms have a page.
- **`restore`.** This command replaces the entire database. The CLI
  uploads the backup and the server reads it in read-only mode throughout,
  whether it accepts the backup or rejects it. The server checks:
  - **Schema.** The backup must match the exact table and index definitions for
    its declared schema version. A manually recreated table, generated column, virtual
    table, view, trigger, or extra index is rejected before Serfa reads
    any rows.
  - **Completeness.** A database in WAL mode may have writes in a missing
    `-wal` file and is rejected. Run
    `sqlite3 <backup> 'PRAGMA journal_mode=DELETE'` on the backup to make
    it self-contained.
  - **Integrity and version.** The same checks as startup apply
    (#53, #60). The backup must pass `quick_check` and use a known SQL
    schema. A schema newer than the running server's gives
    `request_invalid` and exit code `4`. The message says that a newer
    Serfa made the backup, whatever tables or columns it adds.
  - **Every row.** Serfa copies rows one at a time into a new database
    created from its schema with foreign keys enabled. This also migrates
    older backups. It rejects rows that no version of Serfa could have
    written. Examples include text stored as a BLOB, unreadable JSON, a
    schema Serfa cannot compile even outside strict mode (`{"type": 12}`),
    an empty ID or an ID with a NUL, an empty page or a page over 1 MiB,
    a timestamp outside RFC 3339, `valid` inconsistent with `errors`,
    an answer sequence number (`seq`) outside 1 to 2³² − 1, an answer
    without its form, and a duplicate ID. The checks of
    [contract v5](contract-v5.md#storage) apply to closures and links.
    Like Serfa databases, the
    backup must be UTF-8. Reading other encodings could silently replace
    invalid characters. Rows keep the rules of the versions that wrote
    them. IDs and comments from before #46 and schemas from before strict
    mode are restored as written and remain accessible as before. This
    keeps `.bak` files from older versions restorable.

  After validation, the server follows these steps.

  1. Copy the live database using `VACUUM INTO`. Write a temporary file
     first, then move it to `serfa.db.<YYYYMMDD-HHMMSS>.bak` beside the
     database with mode 0600. A `-2`, `-3`, or later suffix distinguishes
     restorations started in the same second. An interrupted or
     incomplete copy is never treated as complete. If loading fails,
     Serfa removes the backup because the original database is intact.
  2. Load the new database through the SQLite online backup API while
     the service is running.
  3. Close open `events` streams because the answer positions no longer
     match. The CLI displays the backup path. With `--json`, returns the
     route response `{"forms", "answers", "pages", "backup"}`.

  ```text
  serfa restore ~/serfa-cleaned.db
  restored 30 forms, 41 answers, 9 form pages; the previous base is in /Users/me/.serfa/serfa.db.20261104-113012.bak
  ```

  Forms that are absent from the backup are removed and their IDs
  become available again. Answers posted between the dump and restore
  remain in the `.bak` file only. To undo the restore, restore that file.
  Serfa preserves `created_at`, `valid`, and `errors` without checking
  an answer again (#11). It preserves
  [provenance](contract-v4.md#answer-provenance-17) and uses `unknown`
  for backups that predate the field. Keyed links remain valid because
  the token is stored separately from the database.
- **Full restore only.** `restore` always loads the whole backup.

**Clean up data manually.** Use `serfa dump`, edit the copy with `sqlite3`,
then run `serfa restore` with the edited copy. Delete answers, closures,
and links (`closures`, `follows`, `supersedes`) before their forms because the
foreign keys have no `ON DELETE CASCADE`. This uses
the internal SQL schema, which can change between versions. Make the
copy with the installed version and restore it immediately after editing.

Both routes require the Bearer token, as `POST /forms` does.
`POST /admin/restore` accepts up to 1 GiB and streams its request body to a
temporary file in the database directory in mode 0600. Serfa removes the
file afterward or on the next startup if the process was killed.
`dump` streams its copy to the client, and neither the server nor the CLI
holds it in memory. For `restore`, the CLI reads the whole file into memory
before it sends it. An empty file, an invalid SQLite database, or a file
without Serfa's tables returns `request_invalid` and leaves the current
database intact. A full disk, exhausted quota, or busy database returns
`storage_unavailable` and exit code `6` so the operation can be retried.
A space failure can occur while receiving the backup, creating the new
database or `.bak`, loading the database, or copying it for `dump`.
The current database remains intact.

**Disk space.** A restore temporarily uses about four times the backup
size in the database directory. This covers the upload, the new database,
the `.bak` of the current database, and the loaded database. A dump uses
space equal to the current database size during transfer.

## Enter an answer

| Input | Example | Best for |
|---|---|---|
| JSON argument | `serfa answer q1 '{"color": "blue"}'` | An agent, a script, or a short answer |
| Standard input | `serfa answer q1 - < answer.json`, `jq … \| serfa answer q1 -` | A file, a pipe, or a long answer |
| Comment only | `serfa answer q1 --comment "I don't know"` | Replying without a value |

- You can add `--comment` to a value.
- The CLI sends a value from an argument or standard input byte for byte.
  The server validates it in `flag` mode. The CLI checks only JSON syntax
  before sending (exit code `4`), so the value cannot add a field
  to the body. Whitespace outside JSON, such as a non-breaking space,
  makes it invalid.
- The CLI reads at most 1 MiB from standard input, the server's limit.
  Oversized input or an argument with invalid UTF-8 gives `4` before the
  CLI sends anything.
- Write negative numbers directly. `serfa answer q1 -3` treats `-3` as
  a value.
- With neither a value nor `--comment`, the CLI exits with `2` before any
  request, and its message shows both ways to give the JSON. It reads
  standard input only with `-`.

## Output

- **Text** is the default for people. It has no colors.
- **`--json`** writes JSON objects or arrays to standard output, including
  local checkpoints when `watch --cycle` times out.
  Scripts should use this mode, since the text format may change.
- **Errors** go to standard error. With `--json`, they follow the
  [error contract](errors.md) (#11):
  `{"error": {"code", "message", "request_id", "details"}}`.
  A local error such as invalid usage, an unreachable server, or
  a token rejected before a request has no `request_id`. Text mode
  prints `serfa: <message>` and then any `details`. It includes a
  `request_id` only for `internal` errors. With exit code `6`, it prints
  `serfa: <code>: <message>`: only the code tells a server that does not
  answer from one that asks to retry later.

### Untrusted content (#17)

Treat IDs, schemas (including `title`, `description`, field names, and
`enum` values), answers, comments, and messages from the server as
untrusted. ANSI or OSC sequences reaching a terminal could rewrite
the screen, change the window title, forge a link, or write to the
clipboard.

In **text mode**, the CLI renders the following characters as
`\u{…}` escape sequences.

- C0 controls (U+0000 to U+001F), except line breaks in comments.
- DEL (U+007F) and C1 controls (U+0080 to U+009F), including
  U+009B, the 8-bit CSI.
- Bidirectional controls (U+061C, U+200E, U+200F, U+202A to U+202E,
  U+2066 to U+2069), which can change the displayed order of text.
- The line and paragraph separators U+2028 and U+2029, which some
  terminals treat as line breaks.

The CLI indents continuation lines in a multiline comment so none of
them can look like another answer. Elsewhere, including in error
messages, it displays a line break as `\u{a}`.

The CLI keeps answers as raw JSON and avoids recursively parsing them,
so it can display answers at the server's maximum allowed depth.

With **`--json`**, serde_json escapes C0 controls. The CLI also escapes
DEL, C1, bidirectional controls, U+2028, and U+2029 as `\uXXXX`.
The escapes preserve the decoded JSON value.

Escaping applies even when output goes to a file or pipe. The file
may later be displayed with `cat`.

## Errors and exit codes

The exit codes follow the categories from #11: usage, not found, invalid
request, conflict, unavailable server, and internal error. Code `7`
covers authentication (#12). Code `8` ends `watch` when the form
closes ([contract v5](contract-v5.md#serfa-watch)). The [error contract](errors.md) defines
the mapping to HTTP and CLI. This table groups it by exit code.

| Exit code | Meaning | Contract `code` |
|---|---|---|
| `0` | Success, including an answer with `valid: false` | |
| `1` | Internal error, unexpected server response, or failed write to standard output. A closed pipe exits with `0`. | `internal`, `route_not_found`, `method_not_allowed` |
| `2` | Invalid command, option, argument, or non-loopback address, or `answer` without a value or comment | `usage` (CLI only) |
| `3` | Form or page not found | `form_not_found`, `page_not_found` |
| `4` | Rejected content, including unreadable JSON, invalid ID or schema, empty answer, oversized page, comment too long for the number of forms to close, or backup from a newer version | `request_invalid`, `schema_invalid`, `answer_empty`, `payload_too_large`, `closure_too_large` |
| `5` | Conflict because the ID is already in use, the form to close is closed already, or the form to reopen is open already | `form_exists`, `form_closed`, `form_open`, `form_full` |
| `6` | Server unreachable, or running and temporarily unavailable: the `code` says which. Retry later. | `server_unreachable` (CLI only), `storage_unavailable`, `rate_limited`, `server_busy` |
| `7` | Token missing, unreadable, owned by another account, or rejected, or the server failed to prove it holds the token | `unauthorized`, `forbidden_origin`, `forbidden_funnel`, `server_unverified` (CLI only) |
| `8` | `watch` only: the form closed, its closure printed last. Not an error. | |
| `130` | Interrupted with `Ctrl-C`, or interrupted dump | `interrupted` (CLI only) |

Codes `1` to `8` stay below the ranges reserved for `sysexits.h` (64 and
above) and the shell (126 and above). An unknown code from a newer
server maps to `1`. The mapping is an exhaustive match in
`Code::exit_code` (`server/src/error.rs`). A new code requires an
exit code before the code compiles.

## Changes outside the CLI

- **Contract.** Three routes use the Bearer token. `POST /forms`
  for `ask` (contract v3), and `GET /admin/dump` and
  `POST /admin/restore` for backups. `close`, `reopen`, and `link` use the routes
  of [contract v5](contract-v5.md#http-routes).
- **Formula.** Starts `serfa serve` (#13).
- **Documentation.** The [README](https://github.com/BAPMAU/serfa/blob/main/README.md) shows the quick start. The
  [Serfa skill](../skills/serfa/SKILL.md) describes the CLI workflow for
  agents.
- **Dependencies.** The HTTP client is `reqwest` with its default
  features disabled. It was already a development dependency, and
  the binary already uses `hyper` and `tokio`. Measure binary size
  before and after against `target/release/serfa` after
  `cargo build --release`.

## Implementation decisions

| Topic | Selection | Alternatives considered |
|---|---|---|
| HTTP or direct access | All client commands use the running server's HTTP API with the Bearer token. | Direct database access would hit the server's instance lock (#11), bypass server rules, and leave agents waiting for notifications. A hybrid that used direct access with the server stopped would add a second path for a rare case under `keep_alive`. |
| Answer input | JSON through arguments or standard input. A person answers on the form page. | A guided terminal prompt from the schema existed and was removed: it repeated what the page does. |
| Creating forms through the CLI | `POST /forms` with `{id, schema}`. | Without `ask`, an agent would have to call the HTTP API and handle the token itself. |
| Dump format (#23) | Exact SQLite copy for quick iteration. | JSON Lines is easier to edit by hand but would need stable serialization. Revisit it if editing the copy with `sqlite3` becomes a problem. |
| Partial restore (#23) | `restore` replaces the whole database after creating a `.bak` copy. | Filters such as `--id`, `--since`, and `--until`. |
| Restored rows (#54, 15 November 2026) | Accept rows a version of Serfa could have written. Preserve older rows under the rules they were written with. | Current ID and comment rules (#46) and strict schemas would make older databases and their `.bak` copies unrestorable without cleanup. Trusting the backup without checks could let a non-compiling schema fail every answer. |
