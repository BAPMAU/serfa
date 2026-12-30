# Serfa dashboard

Use the dashboard as an inbox: it opens on the forms still to answer,
and empties to `Inbox zero` once each has a valid answer or is archived.
Serfa serves it at `/`. Four tabs split the forms: `To answer` (no
answer yet, or a last answer that does not match the schema),
`Answered`, `Archived` (closed, cancelled or superseded, see
[Archiving forms](#archiving-forms)), and `All`, each with its
count. A closed form leaves `To answer` and `Answered`, and goes back
to one of them when it reopens. The browser tab title carries the count to answer,
for example `(3) serfa`. Rows are grouped by the date the form last
moved (`Today`, `Yesterday`, `This week`, `Older`), latest
first. The search box filters the current tab as you type. Open a row to
answer on its page; back on the dashboard tab, the list reloads. The interface
is in English, whatever the language of the browser; a title stays in the
language of its form.

The example pages of the skill come back to the dashboard by themselves once
a valid answer is saved, through `/#answered=<id>`: the dashboard confirms
it (`Answer to “…” saved.`) and removes the fragment. The person
stays on the form when the browser has no dashboard key, since a form link
alone does not open the dashboard, when the answer does not match the
schema, when the form is archived, and when an
[authorization](https://github.com/BAPMAU/serfa/blob/main/docs/decision-workflow.md) is left to copy.

The binary embeds [server/src/dashboard.html](https://github.com/BAPMAU/serfa/blob/main/server/src/dashboard.html).
[Contract v3](contract-v3.md) defines its API.

## Request flow

```mermaid
sequenceDiagram
  participant T as Terminal
  participant B as Browser
  participant S as serfa
  T->>T: serfa dashboard (read the token and compute the key)
  T-->>B: http://127.0.0.1:7777/#key=<dashboard key>
  B->>S: GET / (the fragment stays in the browser)
  S-->>B: 200, dashboard page
  B->>B: Save the key in localStorage and remove the fragment
  B->>S: GET /forms (Authorization: Bearer <dashboard key>)
  S-->>B: 200, newest forms first, with page_url
  B->>S: On row click, GET /forms/{id}/page?key=… (contract v2)
```

## Dashboard key

The dashboard reads every form, and its links open all form pages.
Anyone with the dashboard key can read every form, answer those
with a page, and close or reopen any of them
([contract v5](contract-v5.md#dashboard-key)). Protect the dashboard key
accordingly.

- **Key.** The hexadecimal HMAC-SHA256 of the empty message, using the
  token as the HMAC key. The core rejects empty form IDs, so a
  form-page key cannot match it. A test verifies this property.
- **Link.** `serfa dashboard` prints `http://<host>/#key=<key>`. It
  derives the key from the token file, as it does for form page
  links ([CLI reference](cli.md)). Keep it out of agent conversations
  and the `brew services` log, which other accounts can read (#17).
- **Fragment.** The browser keeps it out of the request and
  `Referer`. The page reads it, saves the key in `localStorage`, and
  removes it from the address with `history.replaceState`. The
  original URL can remain in browser history, as can a form
  link with `?key=`.
- **Browser storage.** A cookie goes to every port on `127.0.0.1`
  (#20), so it would reach another account's server when one of
  its pages opens. `localStorage` is scoped to the origin and port.
  On 4 November 2026, Chrome testing confirmed that a key saved
  by `127.0.0.1:7792` stayed hidden from `127.0.0.1:7793` and
  persisted across browser sessions.
- **Sending the key.** The dashboard sends it in
  `Authorization: Bearer <dashboard key>` only on `GET /forms`,
  `POST /closures`, and `POST /reopenings`. The key alone grants no access
  to individual forms, pages, or other writes. It closes
  forms, one or several at once, with the provenance `dashboard_key`,
  and reopens them: no form or answer is deleted. The browser does not send the key automatically, so it
  adds no CSRF surface, and the origin guard refuses a write from
  another origin.
- **In a frame.** Only a page of Serfa can show the dashboard in a frame
  ([contract v9](contract-v9.md#in-a-frame)).
- **A `401` response.** The page clears the stored key and asks
  for the link from `serfa dashboard`. Rotating the token invalidates
  dashboard and form-page keys.
- **No list.** When Serfa answers with another error, or does not answer,
  the list on screen stays. A line above it gives the reason, for example
  `Serfa cannot give the list now: 503 · …` or `Cannot reach Serfa: …`,
  with a `Try again` button.
- **Trusted form pages.** A form-page script can read its origin's
  `localStorage` and therefore the dashboard key. Form pages are trusted
  under contract v2 and can already read any form whose page the browser
  has opened.

## Server endpoints

| Route | Access | Behavior |
|---|---|---|
| `GET /` | None | Serves the dashboard HTML embedded in the binary. It contains no form data. Like `GET /proof` (#17) and [`/favicon.ico`](contract-v9.md#faviconico), it opens without a token or key. Serfa still validates `Host`. |
| `GET /forms` | Bearer or dashboard key | Returns forms newest first, with a `page_url` containing the same keyed link as `PUT /forms/{id}/page`, or `null` if there is no page. Since [contract v5](contract-v5.md#question-view), each form also carries its `closure`, `links`, and `reopened_at`. |
| `POST /closures` | Bearer or dashboard key | Closes one or several forms, all or none ([contract v5](contract-v5.md#http-routes)). |
| `POST /reopenings` | Bearer or dashboard key | Reopens one or several forms, all or none ([contract v5](contract-v5.md#reopening)). |

`GET /forms` still returns full forms, including schemas and
answers, as in `serfa list --json`. The dashboard builds the rows from
them. Each load downloads everything. The payload was 4 KB for 12
forms and could reach a few MB after thousands, since Serfa keeps all
data. Measure the payload before adding a summary endpoint. Pagination
remains an [open question](contract-v3.md#open-questions).

These changes are in [contract v3](contract-v3.md). Ordering is reverse
insertion order (`rowid`) and stays stable when `created_at` is identical.
`VACUUM` can renumber the implicit `rowid`, as noted in v3's open questions.

## Form row

```text
● Keep the answers for 90 days?                            [Answer | ⌄]
  invalid · 1 answer · last answer 2 h ago · retention-90d
```

- **Title.** The schema's `title`, or the ID when the title is absent.
  It links to `page_url`, as does the button: `Answer` in the inbox,
  `View` once answered. A form without a page appears in gray
  without a link and shows `no page`.
- **Menu.** The arrow of the button opens the other actions: `Archive`,
  or `Reopen` on an archived row. On a phone, the button goes below the
  text, which takes the whole width.
- **Status.** The latest answer determines the status:
  `pending` means no answer yet, `answered` means a valid answer
  or a comment only, and `invalid` means `valid: false`.
- **Other fields.** Each row shows the number of answers, the time since
  the form last moved (`created` without an answer, then `last answer` or
  `answered` with the time of the last answer, as in `2 h ago`), and the
  form ID. A form that reopened
  since its last answer shows `reopened` and that time.
- **Closed form.** The status reads `archived`. The closure comment
  follows the ID, between `“` and `”`. The row dates from its closure
  (`archived 2 h ago`), whatever was answered since, and its button
  reads `View`: the page shows the closure banner ([contract v5](contract-v5.md#transition-page)).
- **Superseded form.** `replaced by →` follows the status, with the
  successor's ID, linked to its page when the list has one. The link shows
  whether the form is closed or reopened.
- **Untrusted content (#17).** IDs, titles, and other data come from
  untrusted clients. The dashboard inserts them as text with
  `textContent`. The prototype was tested with an ID containing
  `<script>…` and a title containing `<img onerror>`.

## Archiving forms

The dashboard says `Archive` where the CLI and the contract say `close`
with `cancelled`: in an inbox, it also fits a form already answered.
Each open row has a checkbox, and `Archive` in its menu. Picking a form
opens a bar above the list: the count picked, an optional comment,
`Archive` and `Cancel`, and a reminder that an agent waiting for the
answer stops. The menu picks its form alone. `Archive`, or Enter
in the comment, cancels every picked form at once with that one
comment, through `POST /closures` with the dashboard key
([contract v5](contract-v5.md#http-routes)).

```text
[2 selected] [No longer needed after the meeting   ] [Archive] [Cancel]
☑ ● Language of the public docs                            [Answer | ⌄]
```

The server closes all the picked forms or none. On a refusal, for
example a form closed meanwhile in another tab, the bar shows
`Nothing was archived:` and the reason, keeps the selection, and the list
reloads. A comment [too long for the forms picked](contract-v8.md#closing-many-forms)
stays in the bar, which says to shorten it or to archive fewer forms at once:
1,000 forms, the most at once, take a comment of 1,048 bytes. The dashboard only cancels: superseding a form with another
goes through `serfa close --superseded-by`.

The menu of an archived row has `Reopen` instead, which reopens that form
through `POST /reopenings`. The agent that waited for the answer left at
the closure, and serfa cannot call it back. A notice says so and gives a
message to paste to it, with a `Copy` button. An answer sent just before
the closure may not have been handled, and serfa cannot tell: the message
has the agent read the form again, handle the answers it has not
handled, then watch after the answers it read, if it still needs one.

```text
“Language of the public docs” is reopened. The agent that waited for it does not come back by itself:
paste this message to it.
[The Serfa form docs-language is reopened. Read it again with serfa show docs-language --json and handle
 the answers you have not handled yet. If you still need an answer, resume the wait with serfa watch
 docs-language --after N --json, where N is the number of answers you just read.] [Copy] [Dismiss]
```

## Search

The page matches substrings in the title or ID, ignoring case and accent
marks. For example, `resume` matches `Résumé`. It filters on every
keystroke in the browser, within the current tab. An empty search shows
the whole tab. An empty result shows `No results.`.
An empty `To answer` tab, with forms elsewhere, shows `Inbox zero`.

## Prototype decisions

| Topic | Selection | Alternatives considered |
|---|---|---|
| Implementation | A self-contained HTML page with native JavaScript, embedded with `include_str!` like `skills/serfa/page.html`. | htmx or an SPA would add a dependency or build for a list and a search field. |
| Real-time updates | Reload the list when the dashboard tab becomes visible again (`visibilitychange`), for example after answering in another tab. | An SSE feed for the whole list would add an endpoint without a known use case. |
| Form without a page | Show the row without a link. | Hiding the row would hide a form that might be waiting for a CLI answer. |

## Decisions (4 November 2026)

| Topic | Selection | Alternatives considered |
|---|---|---|
| Authentication | A dashboard key in the link fragment, stored in `localStorage` and sent in `Authorization`. | A cookie would reach another account's server on another port with a key that can read every form and enable replies, close to the rejected idea of putting the account token in a cookie. A single-use code would require server state and a command for each open, for little benefit over a fragment that stays in the browser. |
| Row and API | Keep the prototype row and the shape of `GET /forms`. Return the newest forms first and add `page_url`. The page computes the status and count. | A summary API would add a second form representation to maintain and test. Showing an answer excerpt would double the row height and add untrusted content. |

## Prototype browser checks

The prototype ran in the built-in browser against the Rust server from
`main` with disposable data. Before `/` and the dashboard key existed,
a temporary proxy implemented the two new routes on one origin. It
served the page, accepted the key on `GET /forms`, reversed the
order, added `page_url`, and forwarded other requests unchanged.

- Without a key, the page asks for the link.
- The link saves the key, removes it from the address, and loads the
  newest forms first.
- Search filters for `retention`, `POC`, and a term with no match.
- A row opens the form page through the v2 transition page and
  the submitted answer is accepted.
- An invalid key clears the stored key.

Pasting a link into a tab already open at `/` changes only the fragment
by default. The dashboard reloads on `hashchange` to handle this.
The built-in browser isolates storage by tab, so a second tab cannot
retrieve the saved key. Persistence was verified in Chrome with a
persistent profile.

## What `serfa dashboard` computes (#34)

The command prints the link. The server already accepts it (#33).

- **Token.** Read `token` beside the database, as for other commands.
  A missing token gives exit code `7`. See the [CLI reference](cli.md).
- **Key.** The command uses `serfa::token::dashboard_key(token)`,
  the same function as the server. It computes the lowercase
  hexadecimal HMAC-SHA256 of the empty message using the token's
  64 characters as the HMAC key. The key is based on those literal
  characters rather than the decoded 32 bytes.
- **Link.** `http://<addr>/#key=<key>`. `<addr>` comes from
  `--addr` or `SERFA_ADDR` and defaults to `127.0.0.1:7777`.
  Only loopback addresses are allowed, with `localhost` rejected
  (#17) because a browser could resolve it to `[::1]`, where another
  account can listen while Serfa runs on `127.0.0.1`. The command keeps the
  written address. Form page links use the host from the browser
  request and stay on that origin. With a
  [public address](contract-v8.md#a-public-address), both start with the public address.
- **Destination.** The link goes to terminal standard output. Keep it
  out of command arguments, since `open <link>` exposes it to `ps`,
  and out of the `brew services` log. Run `serfa dashboard` as a person
  so the link stays out of agent conversations.

## Production browser checks (#33)

The server from the implementation branch ran on a temporary port with
disposable data in the built-in browser. Without a key, the page asks for
the link. Pasting it into a tab at `/` reloads the page, saves the key,
and clears the fragment. The forms appear newest first. An ID with
`<script>alert(1)</script>` and a title with `<img src=x onerror=alert(2)>`
render as plain text. Search filters correctly: `couleur` works,
`retention` matches `Rétention`, `POC` works, and an absent term gives
`No results.`. A form without a page is gray and has no link.
Clicking a row passes through the v2 transition page to the form.
After submitting an answer, the row shows `answered`. A wrong key clears
the stored one.

## Implementation issues

Milestone 4.

| Issue | Scope | Depends on |
|---|---|---|
| #33 | `GET /` and the page, dashboard key, ordered `GET /forms` with `page_url`, and contract | #13 |
| #34 | `serfa dashboard` prints the link | #33, #25 |
