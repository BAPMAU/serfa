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

- **Page links.** The old addresses are gone. A link under `/questions/`
  answers `401 unauthorized` in a browser, and `404 route_not_found` to a
  client that sends the token.
- **Pages.** A page stored before v7 calls the old addresses. Opened through
  its new link, it no longer reads its form nor saves an answer. For a form
  that still waits for an answer, send its page again with `serfa upload`,
  written for the new addresses.
- **Answers.** They all stay, and `serfa show` reads them. Those sent from a
  page show `form_key`.
- **Copies.** `serfa restore` reads a copy made by an earlier `serfa dump`.
- **A serfa not restarted.** After an update, a command tells you to restart
  the serfa that still runs with the old routes.

## What keeps its name

The database keeps its tables and columns, such as `questions` and
`question_id`, and the value `question_key`: nothing migrates. They show only
in the file of `serfa dump`, opened with `sqlite3`.

## Decisions (24 December 2026)

| Topic | Selection | Alternatives considered |
|---|---|---|
| Addresses, keys, and codes | All say `form` | Keeping `question` there, explained in the glossary: every client would have lived with two words for one thing. |
| Links and pages made before | They break | |
| Database | Unchanged | Renaming the tables: a migration, and copies that no longer restore, for names no client reads. |
