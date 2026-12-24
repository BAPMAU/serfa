# Serfa contract v7 — A form is called a form

[Contract v6](contract-v6.md) still applies, and through it contracts v5, v4
and v3, with the names below. They call the whole page a person fills in a
*question*. V7 calls it a **form**, as the [glossary](../GLOSSARY.md) does: a
question is one choice in a form. Only names change: the shape of requests and
responses, the statuses, the exit codes, and the rules stay the same.

## What is renamed

| | Before | Since v7 |
|---|---|---|
| List or create | `GET /questions`, `POST /questions` | `GET /forms`, `POST /forms` |
| Read | `GET /questions/{id}` | `GET /forms/{id}` |
| Answer | `POST /questions/{id}/answers` | `POST /forms/{id}/answers` |
| Link | `POST /questions/{id}/links` | `POST /forms/{id}/links` |
| Page | `GET`, `PUT /questions/{id}/page` | `GET`, `PUT /forms/{id}/page` |
| Events | `GET /questions/{id}/events` | `GET /forms/{id}/events` |
| Page link | `…/questions/{id}/page?key=…` | `…/forms/{id}/page?key=…` |
| Error codes | `question_not_found`, `question_exists`, `question_closed`, `question_open` | `form_not_found`, `form_exists`, `form_closed`, `form_open` |
| Provenance of an answer sent from its page | `question_key` | `form_key` |
| Count in `serfa dump --json`, `serfa restore --json`, and `POST /admin/restore` | `questions` | `forms` |

The other routes, keys, and codes had no such name: they do not change.

## What was made before v7

It moves to the new names when the updated serfa first opens the database.

- **Pages.** In the scripts of each form's page, `/questions/` becomes
  `/forms/`: the page reads its form and saves answers as before. The text
  outside the scripts stays, and so do the addresses of other sites. A page
  that builds the address in another way is not recognized: send it again with
  `serfa upload`.
- **Page links.** `GET /questions/{id}/page?key=…` redirects (`307`) to
  `/forms/{id}/page?key=…`, which checks the key. A link lives in
  conversations and emails, where serfa cannot rewrite it, so this redirect
  stays.
- **Browser tabs.** A form's page left open during the update, or found again in
  the history without its key, gets `401`: open it from its link or the inbox.
  An inbox left open shows an error, `404 · no such route`, and keeps its key:
  reload it.
- **The other old addresses** are gone: `404 route_not_found` to a client that
  sends the token, `401 unauthorized` otherwise. `GET /questions` also gives
  `404` to the dashboard key, which an inbox left open sends: at a `401`, it
  would forget that key.
- **Pages sent after the update.** `serfa upload` and `serfa ask --page` do not
  rewrite a page that still calls `/questions/`: they send it and
  [warn](cli.md#upload-id-pagehtml).
- **Answers.** Those sent from a page show `form_key`.
- **Copies.** `serfa restore` reads a copy made by an earlier `serfa dump`, and
  moves its pages in the same way.
- **A serfa not restarted.** After an update, a command tells you to restart
  the serfa that still runs with the old routes.

The database moves to schema 6, in one transaction. An earlier serfa refuses it,
as after any schema change: to go back, keep a copy made with `serfa dump`
before the update.

## What keeps its name

The database keeps its tables and columns, such as `questions` and
`question_id`, and the value `question_key`. They show only in the file of
`serfa dump`, opened with `sqlite3`.

## Decisions (24 December 2026)

| Topic | Selection | Alternatives considered |
|---|---|---|
| Addresses, keys, and codes | All say `form` | Keeping `question` there, explained in the glossary: every client would have lived with two words for one thing. |
| Pages made before | Rewritten once, in the database | Letting them break: their forms could no longer be read or answered. Keeping the old routes for them: two addresses for each form, with no end date. |
| Links made before | Redirected | Letting them break, though they are the one thing serfa cannot rewrite. |
| Tables and columns | Unchanged | Renaming them too: a rewrite of the whole schema for names no client reads. |
