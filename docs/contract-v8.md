# Serfa contract v8 — What a form's link can write

[Contract v7](contract-v7.md) still applies, and through it contracts v6, v5,
v4 and v3. V8 limits the answers a form takes from its link, so that a link is
not enough to fill the disk, and the [size of the errors](#errors) Serfa lists,
so that one answer is not enough to fill its memory. It adds one error code,
`form_full`, and the first use of `rate_limited`, reserved until now. It changes
the text of long errors.

It also bounds the comment of a [closure](#closing-many-forms) of many forms,
with the error code `closure_too_large`, and no longer repeats that comment in
the result of `POST /closures`.

## Limits

They apply to each form, to the answers whose `provenance` is `form_key`.

| Limit | Value | Past it |
|---|---|---|
| Answers | 1,000 | `409 form_full` |
| Their total size | 64 MiB | `409 form_full` |
| Rate | 30 a minute | `429 rate_limited`, with `Retry-After` |

- **The account token has no limit.** An answer sent with it is never counted,
  and always passes: `serfa answer` works on a full form.
- **A refused answer is not stored.** It wakes no `events` stream and does not
  count in the rate: trying again too early does not lengthen the wait.
- **Size.** What an answer takes in the database, in UTF-8 bytes: its `answer`
  as sent, its `comment`, and the list of its `errors`. The answer that reaches
  64 MiB exactly is kept. A form refuses an answer that does not fit, and can
  still take a smaller one.
- **Rate.** The minute slides: an answer passes when fewer than 30 came from
  the link in the 60 seconds before it. `Retry-After` gives the seconds left,
  rounded up. The count survives a restart.
- **`form_full` first.** A form both full and too fast says it is full, since
  waiting would change nothing.
- **Answers sent at once** are counted one after the other. They cannot pass a
  limit together.

## What counts

| Answer | Counted |
|---|---|
| That breaks the schema (`valid: false`) | Yes: it is kept |
| Sent while the form was closed | Yes: it is kept |
| Sent before the form closed and reopened | Yes: reopening keeps the answers, so a full form reopens full |
| With the provenance `account_token` | No |
| With the provenance `unknown`, from before contract v4 | No: nothing says it came from the link |

Serfa never deletes an answer, so a full form stays full. To hear from more
people, create another form, which can [follow](contract-v5.md#links) the first.

## Errors

These bounds apply to the `errors` of an answer, whoever sends it, and to the
`details` of a schema refused with `schema_invalid`.

| Bound | Value | Past it |
|---|---|---|
| A `path` | 1,000 bytes | Its start and its end, around `[…]` |
| A `message` | 1,000 bytes | The value it repeats gives its first 100 bytes, then `[…]`: what is wrong with it still shows |
| A list | 100 errors, 64 KiB as JSON | One last error, with an empty `path`, says that more are not listed |
| Listing the errors | 64 MiB of memory, estimated before | One error alone, with an empty `path`, says that the value does not match and why its errors are not listed |

- **The verdict does not change.** `valid` is the same with or without the list,
  and the answer is kept whole. A valid answer has no bound but its size.
- **Ordinary errors do not change.** A form of 300 questions, or a table of
  5,000 rows, still gets its errors at their places.
- **A path that was cut is no longer a JSON Pointer.** `[…]` shows it. A name
  that really holds these characters keeps them.
- **A refused schema gives each error once**, in `details`. `message` only says
  `invalid schema`; it used to repeat them all.
- **`serfa watch` reads every answer Serfa takes.** It used to stop at 4 MiB,
  which an answer full of line breaks could pass.

```json
{"valid": false, "errors": [
  {"path": "/notes", "message": "\"Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore[…] is longer than 500 characters"},
  {"path": "", "message": "more errors are not listed: a list stops at 100 errors or 65536 bytes"}
]}
```

## Closing many forms

Each form keeps its own copy of the comment it was closed with, and `GET /forms`
gives them all back. So the more forms `POST /closures` closes at once, the
shorter the comment: `number of forms × bytes of the comment` is at most 1 MiB.

| Forms closed at once | Longest comment, in UTF-8 bytes |
|---|---|
| 1 to 16 | 64 KiB, the limit of any comment |
| 100 | 10,485 |
| 1,000, the most | 1,048 |

Past it, `413 closure_too_large` closes nothing, and its message gives the
longest comment for that many forms. Shorten the comment, or close the forms in
several requests. The limit is the same for the token and the dashboard key.

**The result no longer holds the comment.** It would come back once per form, to
the client that just sent it. The rest of each `closure` is as in
[contract v5](contract-v5.md#http-routes):

```json
[{"id": "retention-v1", "closure": {"reason": "cancelled", "closed_at": "2026-12-24T10:00:00Z", "provenance": "account_token"}},
 {"id": "retention-draft", "closure": {"reason": "cancelled", "closed_at": "2026-12-24T10:00:00Z", "provenance": "account_token"}}]
```

The comment still shows wherever a form is read: `GET /forms`,
`GET /forms/{id}`, the `closed` event, `serfa show`, `serfa watch`, the
dashboard, and the banner of the page. Of the CLI, only `serfa close --json`
changes: its text output never held the comment.

Forms closed before v8 keep their comments, whatever their size. They read,
dump, and restore as before.

## A database from before v8

A form already past a limit keeps all its answers. It reads, dumps, and restores
as before. Only the next answers from its link are refused.

The database moves to schema 7 when the updated Serfa first opens it, in one
transaction: the errors stored before take the bounds above. Nothing else in an
answer changes. `serfa restore` does the same to a copy. An earlier Serfa refuses
the database, as after any schema change: to go back, keep a copy made with
`serfa dump` before the update. The file does not shrink; the room it gains
serves the next answers.

## What the person sees

The page gets the refusal like any other. The pages of the
[skill](../skills/serfa/SKILL.md) show its status and message, and keep what
the person entered, to send again:

```text
429 · this form takes at most 30 answers a minute from its link: send yours again in 13 s
409 · this form is full: it takes at most 1000 answers from its link
409 · this form has no room for this answer: those from its link take at most 64 MiB
```

For an answer kept with `valid: false`, they show each error as before, and so
the last one, that says the list was cut.

On the dashboard, a comment too long for the forms picked archives nothing. The
bar says so and what to do, and keeps the comment and the forms picked:

```text
Rien n’a été archivé : ce commentaire est trop long pour 1000 formulaires à la fois. Raccourcis-le, ou archive moins de formulaires à la fois.
```

A page that knew nothing of these codes reads their status, as for any
[unknown code](errors.md#error-codes).

## Threat model

| Surface | Protection | Test |
|---|---|---|
| Disk filled by whoever holds a link | The three limits, checked with the write. One link adds at most 64 MiB of answers. | `a_link_sends_a_thousand_answers`, `a_link_sends_64_mib`, `a_link_fills_its_bytes_and_no_more`, `a_link_too_fast_says_when_to_retry`, `answers_sent_at_once_stop_at_the_limits` |
| Memory filled by one answer from whoever holds a link | What the errors may take is estimated before the validator lists them, and the list is bounded while it is built. The estimate itself ends within that budget. | `the_listing_counts_every_keyword`, `the_listing_counts_every_step`, `an_unlisted_answer_keeps_its_verdict`, `errors_are_bounded_whatever_the_size_sent` |
| Memory filled by many answers at once | Not covered: the bound is for each answer, and what several take at the same time adds up. | — |
| `serfa watch` stopped by an answer | Every answer Serfa takes fits in an event the CLI holds, checked when it compiles. | `watch_reads_the_largest_answers` |
| Memory and disk filled by closing many forms with a long comment | The comments of one closure take at most 1 MiB, checked before the write, and its result leaves them out. | `a_closure_bounds_its_comment_by_its_forms`, `closing_many_forms_bounds_the_comment` |
| Form saturated by whoever holds its link | Not covered: they can use up its 1,000 answers, and nobody else can answer from the page. The token still can. Send a link only to people you expect an answer from. | — |
| Disk filled with the account token | Not covered: the token already gives full access. | — |

## Decisions (23 and 24 December 2026)

| Topic | Selection | Alternatives considered |
|---|---|---|
| Who is limited | Links | Nobody: an answer is at most 1 MiB, but nothing bounded their number. The token and the whole database too: Serfa would end up refusing its owner's own forms. |
| Counted by | Form | IP address: behind a proxy on the same machine, every request comes from `127.0.0.1`. |
| Code of a full form | `form_full`, `409` | `rate_limited`: a client would retry for nothing. `403`: the skill's briefing page takes it for a lost access and offers the answer to copy, without the reason. |
| Errors too costly to list | The verdict without its list | Refusing the answer: what the person wrote would be lost. The first error alone: finding it can cost as much as listing them all. |
| Size of a list | 64 KiB, 1,000 bytes a text | Smaller: a hundred ordinary errors take about 16 KiB, and a path 64 levels deep needs its room. Larger: an event of `serfa watch` would grow with it. |
| Errors stored before | Shortened once, in the database | Shortened at each read: every reader would have to know. Left: they would still stop `serfa watch`. |
| Closing many forms with a long comment | Refused, past 1 MiB for the whole closure | The comment stored once per closure: a migration, and another shape for whoever reads a form. A shorter comment for every closure: one form alone would lose room for nothing. |
| Code of a closure too large | `closure_too_large`, `413` | `request_invalid`: the comment is valid, and passes with fewer forms. A client could not tell what to do, nor the dashboard say it. |
| Where the counts live | Read from the stored answers at each write | Counters in memory restart from zero with Serfa. Counters in the database need a migration, and can disagree with a restored copy. |
