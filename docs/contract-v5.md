# Serfa contract v5 — Closing and reopening questions

> **An earlier contract.** `/questions` is `/forms` since [v7](contract-v7.md),
> and MCP is gone since [v6](contract-v6.md).
> For what Serfa does now, read the [CLI reference](cli.md) and the
> [current contract](https://github.com/BAPMAU/serfa/blob/main/README.md#reference-and-contribution).

[Contract v4](contract-v4.md) still applies, and through it contract v3.
V5 lets a question be closed, cancelled or superseded by another one, then
reopened, and links questions that replace or follow each other. It only
adds: fields, routes, MCP tools, an event, and the error codes
`question_closed` and `question_open`. No v4 field, route, tool, or code is
removed or renamed, and an open question that never closed and has no links
reads exactly as in v4.

## Closure

A question closes in one of two ways.

| `reason` | Meaning |
|---|---|
| `cancelled` | Nobody needs the answer anymore. |
| `superseded` | Another question, named in `superseded_by`, replaces it. |

- **Once at a time.** Closing a closed question again, for any reason,
  returns `409 question_closed`. It can [reopen](#reopening).
- **Answered or not.** A question that already has answers can be closed.
  It stays readable, with its schema, answers, and page. An answer posted
  to a closed question is stored like any other (`201`), but nobody waits
  for it: the closure ended the streams.
- **Comment.** Optional, with the rules of an answer comment: at most
  64 KiB, and no control character other than tab and line breaks.
- **`closed_at`.** The RFC 3339 instant of the closure. A question closed
  by the creation of the one that supersedes it has that question's
  `created_at`.
- **`provenance`.** The credential the server verified: `account_token`,
  or `dashboard_key` for a closure from the dashboard. As for answers,
  it tells nothing of who acted.

### Reopening

`serfa reopen`, the dashboard, and `POST /reopenings` reopen closed
questions. MCP has no tool for it.

- **What goes.** The closure, with its comment. No history of closures is
  kept.
- **What stays.** The answers, those posted while the question was closed
  included, the page, and the [links](#links).
- **`reopened_at`.** The RFC 3339 instant of the last reopening. It stays
  when the question closes again.
  Unlike a closure, a reopening does not record its
  provenance: it leaves an instant, and nothing else.
- **Whoever watched is not called back.** The closure ended their stream,
  and serfa does not know them. Start the watch again, after the answers
  already read: `serfa watch <id> --after <N>` prints the answers posted
  while the question was closed, then the new ones.
- **Open already.** Reopening an open question returns `409 question_open`.

## Links

| Link | Declared | Effect |
|---|---|---|
| Supersedes | At creation (`supersedes`), or by closing the old question with `reason: superseded` | Closes the old question, superseded by the new one |
| Follows | At creation (`follows`), or later (`link_question`, `POST /questions/{id}/links`) | A link only: nothing closes |

- A link does not depend on the state of the questions it joins. When a
  superseded question reopens, the other still supersedes it: both are
  open, and each lists the other under the same `relation` as before.
- Every question a link names must exist: otherwise `404
  question_not_found`, whose message names it.
- A list names each question once, and never the question it links from:
  otherwise `400 request_invalid`.
- A closed question cannot be superseded again (`409 question_closed`).
  The question that supersedes can be open or closed.
- A creation, with what it supersedes and follows, happens whole or not
  at all. So does a closure of several questions.
- A link declared twice stays one link.
- A question superseded, reopened, then superseded by another one has
  several `superseded_by` links. `closure.superseded_by` names the one
  that closed it last.
- One request names at most 1,000 questions in each list (`ids`,
  `supersedes`, `follows`): otherwise `400 request_invalid`, before any
  lookup.
- Links can form cycles: `a` follows `c` and `c` follows `a`, or `a`
  superseded by `c` then `c` superseded by `a`. serfa does not look for
  them. A client that walks links keeps track of the questions it has
  seen.

## Question view

V5 adds three fields to the question, in MCP, HTTP, and the CLI's
`--json`. Each is absent when it would say nothing.

| Field | Present | Content |
|---|---|---|
| `closure` | While the question is closed | `reason`; `superseded_by` with `superseded` only; `comment` when not empty; `closed_at`; `provenance` |
| `links` | When the question has links | One object per linked question: `id`, `relation`, `state`. Nothing of its content. |
| `reopened_at` | Once the question has reopened | The instant of the last reopening |

`relation` says what the linked question is to the one that lists it:
`superseded_by` (it replaces this one), `supersedes` (this one replaces
it), `follows` (this one follows it), `followed_by` (it follows this one).
`state` is `open`, `superseded`, or `cancelled`. Links come in that order
of relations, then in the order the linked questions were created.

```json
{
  "id": "retention-v1",
  "schema": {"title": "Rétention des réponses"},
  "created_at": "2026-12-21T09:00:00Z",
  "answers": [
    {"comment": "90 jours", "valid": true, "created_at": "2026-12-21T09:05:00Z", "provenance": "question_key"},
    {"comment": "ou 60 ?", "valid": true, "created_at": "2026-12-21T11:00:00Z", "provenance": "question_key"}
  ],
  "closure": {
    "reason": "superseded",
    "superseded_by": "retention-v2",
    "comment": "la v2 ajoute la durée",
    "closed_at": "2026-12-21T10:00:00Z",
    "provenance": "account_token"
  },
  "links": [{"id": "retention-v2", "relation": "superseded_by", "state": "open"}]
}
```

## HTTP routes

| Route | Access | Change |
|---|---|---|
| `POST /questions` | Bearer | Also takes `supersedes` and `follows`, two optional arrays of question IDs. `null` counts as absent. |
| `POST /closures` | Bearer or dashboard key | New. Closes one or several questions, all or none. |
| `POST /reopenings` | Bearer or dashboard key | New. Reopens one or several questions, all or none. |
| `POST /questions/{id}/links` | Bearer | New. `{"follows": [...]}`, required and not empty. Returns `200` with the question. |
| `GET /questions/{id}/events` | Bearer or question key | Ends with a `closed` event. See [Events](#events). |
| `GET /questions/{id}/page?key=…` | Question key | For a closed question, a banner. See [Transition page](#transition-page). |

`POST /closures` takes this body, and nothing else:

```json
{"ids": ["retention-v1", "retention-draft"], "reason": "superseded", "superseded_by": "retention-v2", "comment": "doublons"}
```

`ids` and `reason` are required. `superseded_by` goes with `superseded`
only, and is required with it. `comment` is optional; `null` counts as
absent for both. The answer is `200`, one object per ID, in the order of
`ids`, each with the same closure. Since
[contract v8](contract-v8.md#closing-many-forms), it leaves out the comment,
and a long comment closes fewer questions at once.

```json
[{"id": "retention-v1", "closure": {"reason": "superseded", "superseded_by": "retention-v2", "comment": "doublons", "closed_at": "2026-12-21T10:00:00Z", "provenance": "dashboard_key"}},
 {"id": "retention-draft", "closure": {"reason": "superseded", "superseded_by": "retention-v2", "comment": "doublons", "closed_at": "2026-12-21T10:00:00Z", "provenance": "dashboard_key"}}]
```

`POST /reopenings` takes `{"ids": [...]}`, required, and nothing else. The
answer is `200`, one object per ID, in the order of `ids`:

```json
[{"id": "retention-v1", "reopened_at": "2026-12-23T10:00:00Z"}]
```

A route outside `/questions/{id}` keeps every question ID usable: a
`POST /questions/close` would have hidden a question named `close`. A
body field that is missing, of the wrong type, or unknown gives `400
request_invalid` with its pointer in `details` (`/ids`, `/reason`,
`/superseded_by`, `/comment`, `/follows`, `/supersedes`).

## MCP tools

| Tool | Arguments | Result |
|---|---|---|
| `create_question` | Adds `supersedes` and `follows`, optional arrays of IDs | The question, with its links |
| `close_question` | `id`, `reason` (`cancelled` or `superseded`), `superseded_by`, `comment` | `{"id", "closure"}` |
| `link_question` | `id`, `follows` (array of IDs) | The question, with its links |
| `get_question`, `list_questions` | Unchanged | Questions with `closure`, `links`, and `reopened_at` |

The token authorizes every MCP call, so an MCP closure has the provenance
`account_token`. Errors follow the [error contract](errors.md): a closed
question gives `question_closed`, an unknown one `question_not_found`, a
wrong argument `request_invalid` with its pointer.

## Events

The closure ends the `GET /questions/{id}/events` stream. Its last event
is named `closed`, carries no `id`, and its data is the closure under
`closure`; then the server ends the response.

```text
id: 2
data: {"answer":{"color":"blue"},"valid":true,"created_at":"2026-12-21T09:58:00Z","provenance":"question_key"}

event: closed
data: {"closure":{"reason":"cancelled","comment":"plus utile","closed_at":"2026-12-21T10:00:00Z","provenance":"dashboard_key"}}

```

- Answers come first, each once, under its position. A stream opened on a
  closed question sends the answers after `?after=N`, then `closed`, then
  ends.
- `EventSource.onmessage` ignores a named event: listen with
  `addEventListener("closed", …)`, and close the `EventSource` there, or
  the browser reconnects and receives the stream again.

### `serfa watch`

`serfa watch` prints the closure as its last line, then exits with `8`.
Every line before it is an answer. With `--json`, that line is the
`closed` event's data, `{"closure": {...}}`, on one line; an answer line
never has a `closure` member. In text mode:

```text
closed  2026-12-21 10:00  superseded by retention-v2  account_token  comment: la v2 ajoute la durée
```

`8` is not an error: nothing goes to standard error. A watch started on
a question already closed prints its remaining answers and the closure,
then exits with `8` at once. This also applies to a
[bounded watch](cli.md#bounded-waits-for-agents). On an open question
`--cycle` stops after one answer or a local timeout checkpoint.
Checkpoints never appear in the events stream.

## Transition page

A question link (`GET /questions/{id}/page?key=…`) sets the question
key's cookie on a transition page. For an open question, it reloads the
page at once, as in v2. For a closed question, it stays on a banner:

- the question's title (its schema's `title`, else its ID);
- `Archivée` for a cancelled question, or `Archivée, remplacée par <id>`,
  with an `Ouvrir <id>` button to the page of the question that replaces it
  when that question has a page;
- the closure comment, if any;
- `Répondre quand même`, to the question's own page, with a note that the
  answer is kept but nobody is told.

The banner escapes every text it shows and is served with
`Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'`.

## Dashboard key

The dashboard key also opens `POST /closures`, with the provenance
`dashboard_key`, and `POST /reopenings`. It still opens nothing else but
`GET /questions`. The dashboard uses it to archive the questions picked in
its list, several at once with one comment, and to reopen one; see
[Archiving questions](dashboard.md#archiving-forms) and the
[dashboard key](dashboard.md#dashboard-key).

## Storage

SQLite schema version 4 adds the `closures` and `follows` tables. Version
5 adds the `supersedes` table, filled from the closures, and the
`reopened_at` column of `questions`. It drops the `late` column of
`answers`, which only unreleased builds of version 4 wrote: those answers
stay, unmarked. A base of an earlier version migrates when serfa opens it.

`dump` copies closures, links, and `reopened_at`. `restore` migrates an
older copy, and checks the closures and links of a newer one: a `closed_at`
or `reopened_at` outside RFC 3339, a `reason` that disagrees with
`superseded_by`, a provenance other than `account_token` or
`dashboard_key`, a question that supersedes or follows itself, or a link to
a question that is not in the copy is refused (`400 request_invalid`). To delete a
question by hand from a copy, delete its closures and links first, as its
answers: the foreign keys have no `ON DELETE CASCADE`.

## Threat model

| Surface | Protection | Test |
|---|---|---|
| Dashboard key closing and reopening questions | Both are writes: the key goes in `Authorization`, which a browser never adds by itself, so no other site can close or reopen a question; the origin guard refuses a write from another origin. A leaked key lets its holder close every question, and so end the watches of the agents waiting on them (exit `8`), or reopen what was closed, losing the closure's comment. The questions and answers stay, and an answer to a closed question is still kept. Protect the key as in v3. | `the_dashboard_key_closes_questions` |
| Question page scripts | A page runs on serfa's origin and can read the dashboard key from the browser's storage once the dashboard has been opened there. It can then close any question, with the provenance `dashboard_key`, or reopen it. Upload pages from sources you trust, as in v4; [SECURITY.md](../SECURITY.md) says so. | — |
| Size of a closure, reopening or link request | At most 1,000 questions named per list, checked in linear time: a body near 1 MiB of IDs is refused at once. | `closing_a_question` |
| Other writes with the dashboard key | Still refused: creation, links, answers, pages, administration. | `the_dashboard_key_closes_questions` |
| Banner of a superseded question | It links to the page of the question that replaces it, with that question's key: whoever holds the old link gets the new one. Only the token or the dashboard key can supersede, and superseding says the new question takes over the old one. | `the_page_link_of_a_closed_question_says_so` |
| Comment and title on the banner | Escaped, under a CSP that runs and loads nothing. | `the_page_link_of_a_closed_question_says_so` |
| Links read with a question key | A question key reads the IDs and states of the questions linked to its question, never their content. | `closing_a_question` |
| Closures in a restored copy | Checked as rows are, under the schema's constraints and foreign keys. | `closures_survive_migration_dump_and_restore` |

## Decisions (21 and 23 December 2026)

Baptou settled the product design on 21 December: two reasons, links both
at creation and after, a dashboard key that closes, the banner, and a
contract that only adds. On 23 December, before any release of v5, he
replaced the final closure with one that reopens, dropped the mark on
answers sent after a closure, and named the gesture `Archiver` on every
screen. The implementation chose the rest.

| Topic | Selection | Alternatives considered |
|---|---|---|
| Open question in the view | `closure` and `links` absent, as `errors` and `comment` are | `null` and `[]` would change every v4 response. |
| Closing a closed question | `409 question_closed` | Returning the existing closure would hide a closure that differs from the one asked for. |
| Superseding a closed question at creation | Refused, nothing created | Creating the question and dropping the link would hide the refusal. |
| Route for several closures | `POST /closures` | `POST /questions/close` would hide a question named `close`; one request per question would not close several at once. |
| End of `serfa watch` | Exit code `8`, the closure last on standard output | `0` would read as stopped by hand; `6` as a server gone. |
| Reopening a superseded question | The link stays, whatever the state of either question | Turning it into a follows link, or refusing to reopen, would tie the nature of a link to a state. |
| Agents stopped by the closure | A message to paste, from the dashboard | serfa knows neither their session nor their tool. A watch that outlives the closure would keep an agent waiting on every closed question. |
| Version | V5 changed in place | A v6 would undo what no release ever contained. |
| `closed` event | Named, without `id` | Without a name, `onmessage` would read the closure as an answer; an `id` would take a position no answer has. |
