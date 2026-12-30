# Serfa contract v9 — A stricter public address, and work at once

[Contract v8](contract-v8.md) still applies, and through it contracts v7, v6,
v5, v4 and v3. V9 tightens the [public address](contract-v8.md#a-public-address):
Serfa refuses what Tailscale Funnel brings from the Internet, and signs the
public address it gives to the CLI. It adds the error code `forbidden_funnel`.
It also lets a service [keep that address](#where-the-address-comes-from).

It limits the answers and the pages Serfa [works on at once](#work-at-once),
with the error code `server_busy`.

Only a page of Serfa can show Serfa [in a frame](#in-a-frame), and Serfa now has
[an icon](#faviconico).

Last, the [command line](#the-command-line) refuses the options it used to
ignore, and `serfa list` says which Serfa it read. What
[`publish` and `show` print](#what-publish-and-show-print) has bounds.

## What is refused

| Request | Answer |
|---|---|
| Brought by Tailscale Funnel | `403 forbidden_funnel`, on every route, whatever key or token it holds, with or without `--public-url` |
| With more than one `Origin` | `403 forbidden_origin`, on every route, as for more than one `Host` |

**Funnel.** Tailscale adds the header `Tailscale-Funnel-Request` to the HTTP
requests that Funnel brings, after it removes any that the client wrote. Serfa
refuses a request that has it, whatever its value. This is a safety net, not a
permission to use Funnel:

- Tailscale adds the header since version 1.72.
- It adds none when Funnel forwards TCP (`--tcp`, `--tls-terminated-tcp`).
  Serfa cannot tell these requests apart.

The header only closes. Its absence opens nothing: a request still needs the
token or a key.

## In a frame

Every response outside `/p/` carries
`Content-Security-Policy: frame-ancestors 'self'`, refusals included. The browser then shows it in a frame only inside a page of
the same origin, so a form page can still show another page of Serfa.

- **One header.** A response that has a policy of its own, such as the page that
  says a form is archived, gets the directive at its end.
- **Standalone pages are apart.** Under `/p/`, the policy stays
  [the sandbox of contract v4](contract-v4.md), alone. It gives the page an opaque
  origin, which `'self'` never matches: the page could no longer show its own
  files in a frame. That origin already keeps it from reading or writing
  anything in Serfa.

## What `GET /proof` signs

With a public address, the answer has one more member, `public_proof`.

```json
{"proof": "<hex>", "public_url": "https://box.example.ts.net", "public_proof": "<hex>"}
```

| Member | HMAC-SHA256 of | Changed |
|---|---|---|
| `proof` | `<challenge> <local address>` | No |
| `public_proof` | `<challenge> <local address> <public_url>` | New |

Both use the key of the [server proof](contract-v3.md#server-proof-17). Without a
public address, the answer holds `proof` alone, as before.

| CLI | Server | Result |
|---|---|---|
| 0.2.0 | v9 | Works: it checks `proof`, and ignores `public_proof` |
| v9 | 0.2.0, without a public address | Works |
| v9 | 0.2.0, with a public address | Exit code `7`, `server_unverified`, until Serfa restarts: its address is not signed |

## Where the address comes from

`serve` takes the public address from the first of these that gives one, when it
starts:

1. The option `--public-url`, as in [contract v8](contract-v8.md#the-option).
2. The file `public-url`, beside the database. The command
   [`serfa public-url`](cli.md#public-url-httpshostport--off) writes and removes
   it. A service finds the address there without a change to its command line.

Both follow the same rule, and a wrong address in either stops `serve` with exit
code `2`, before it listens or creates a file. With the option, `serve` does not
read the file. Without either, nothing changes. A Serfa of 0.2.0 ignores the
file.

## `/favicon.ico`

`GET /favicon.ico` returns the Serfa icon embedded in the binary with
`200` and `Content-Type: image/png`. `HEAD` returns the same headers without
a body. Both work without a key, like `/` and `/proof`, and leave no line in
the log.

The dashboard and both form templates link to this icon. Browsers can also
request it by default for published pages that declare no icon of their own.

## Work at once

To read an answer or to analyze a page takes many times its size in memory. So
Serfa works on a few at a time, and the others wait for their turn, in the order
they came.

| Work | At once | Sent with |
|---|---|---|
| Read an answer as JSON, validate it and store it | 4 | A form's link, or the token |
| Analyze and store a page: `PUT /forms/{id}/page`, `PUT /pages/{id}` | 2 | The token |

A request that gets no turn within 10 seconds is refused with `503 server_busy`,
and nothing of it is stored: send it again later. The CLI exits with `6`, and
its message now [starts with the code](cli.md#output): `6` also means that Serfa
does not answer.

- **Two limits, not one.** A page costs more than an answer, and only the account
  sends pages: whoever holds a link cannot delay them.
- **The token waits too.** It has no [limit of number, size or
  rate](contract-v8.md#limits), but its answers take their turn like the others.
- **Receiving is not limited.** Serfa receives a request before its turn, and
  keeps its body while it waits: up to 1 MiB for an answer.
- **The limits of a link come first.** A link that can send nothing now gets
  `429 rate_limited` or `409 form_full` before any check of its answer, which
  Serfa drops as it comes. So an answer that is also too large, or not JSON, gets
  that refusal, not `413` or `400` as in v8. When its turn comes, an answer is
  checked again before it is validated, with its size: others may have passed
  since.
- **Leaving does not free the turn.** The work goes on after the client left, and
  counts until it ends.
- **Creating a form is not limited.** Only the token creates one, so checking its
  schema can only slow down the account's own server.
- **Time.** How long one validation takes follows the schema of the form, which
  the account wrote, within the bound on what a schema may cost. It gets no other
  bound: a link cannot run more of them at once than the limit.
- **One more bound on the analysis of a page.** It also stops at 2,097,152
  attributes. As past its [other bounds](contract-v4.md#http-routes), the page is
  accepted.

## The command line

| Command | 0.2.0 | v9 |
|---|---|---|
| `serfa` or `serfa serve`, with an option of another command, such as `--comment` | Starts, and ignores the option | Exit code `2`, `usage`, before it listens or creates a file |
| `serfa public-url --addr ADDR` | No such command | Exit code `2`, `usage`: the command contacts no server |
| `serfa list` | Prints the list | Prints the same list, then one line on standard error: the address, and [where it comes from](cli.md#list) |

The other commands refused such options already. `serfa list --json` does not
change. A service whose command line holds an option that `serve` ignored stops
at its next start, and its log names the option: remove it.

## What `publish` and `show` print

The text of these two commands could grow far larger than the page or the schema
it describes. It now has bounds. `--json` does not change, and neither does what
Serfa stores or serves.

| Output | Bound | Past it |
|---|---|---|
| Missing references that `publish` names | 100 | One last line counts the others: `warning: other references outside this bundle, not listed: 12` |
| A reference in such a line | 1,000 bytes | Its start and its end, around `[…]`. The longest path of a page, percent-encoded, still shows whole. |
| Width of a column of fields in `show` | 64 characters | The longer name or type shows whole, and only its own row leaves the alignment |
| Indentation of a schema that `show` prints as JSON | 16 levels | Deeper lines stay at this level. Nothing is left out. |

## Threat model

| Surface | Protection | Test |
|---|---|---|
| Address opened to the Internet by Tailscale Funnel | Refused from its header, before the token and the keys. Not covered: Funnel in TCP mode, or Tailscale before 1.72. | `what_funnel_brings_is_refused` |
| Two `Origin` in one write, one of them allowed | Refused: Serfa does not choose. No browser sends two. | `a_repeated_origin_is_refused` |
| Serfa shown in a frame by a page of another origin | Refused by the browser, from the policy of every response outside `/p/`. Not covered: a program at the same address under another path, as in [v8](contract-v8.md#threat-model), and standalone pages, which hold no form. | `only_serfa_frames_its_pages`, `the_page_link_of_a_closed_question_says_so`, `server/tests/browser/https.test.mjs` |
| Public address changed on its way to the CLI | Signed with the token, for this challenge and this local address. If the address is removed, the links use loopback. | `the_proof_covers_the_public_address`, `an_unsigned_public_address_is_refused` |
| Memory filled by many answers at once, which v8 did not cover | A few are read as JSON and validated at a time, whoever sends them. | `answers_sent_at_once_are_validated_a_few_at_a_time`, `a_busy_serfa_says_so`, `a_turn_lasts_as_long_as_the_work` |
| Work asked by a link past its limits | Refused before the answer is read, and again before it is validated. | `a_link_too_fast_is_refused_before_its_answer_is_read`, `a_full_link_is_refused_before_its_answer_is_read`, `an_answer_past_a_limit_is_not_validated` |
| Memory filled by the analysis of pages | A few at a time, and one more bound on each. | `a_busy_serfa_says_so`, `page_analysis_caps_the_attributes_it_holds` |
| Key of one form used on another, at the public address | Refused, as on loopback. | `a_form_key_opens_no_other_form` |
| Key of the inbox used on `/admin/*` or `/pages`, at the public address | Refused, as on loopback. | `the_inbox_key_opens_no_admin_route_and_no_page` |
| Cookie of a form, and a page of another port of the same host, in a real browser | The cookie is `Secure`. The browser sends it to every port, and Serfa refuses the write. | `server/tests/browser/https.test.mjs` |
| Public address chosen by another account of the machine, to receive the links and their keys | `serve` stops on a file that is a symbolic link, that another account owns, or that one can write. | `a_public_url_others_could_write_is_refused`, except for the owner: that needs a second account |

## Decisions (26 December 2026)

| Topic | Selection | Alternatives considered |
|---|---|---|
| Code of a request from Funnel | `forbidden_funnel` | `forbidden_origin`: the guide says to compare `--public-url` with the address, which would be right here. |
| Value of the Funnel header | Any | Only `?1`, which Tailscale writes: another value, one day, would open. |
| Signature of the public address | A member of its own | In `proof`: a CLI of 0.2.0 would refuse the server. |
| Public address without a signature | Refused | Links in `127.0.0.1`: the person would get, without a word, a link that opens nowhere else. Accepted: the signature would protect nothing. |
| `/favicon.ico` | The Serfa icon | `204`: the tab would have no icon. `404`: a refusal in the log as well. |
| Where the frame policy is set | In one layer around every route, except `/p/` | Route by route: a new route could lack it. |
| Who can show Serfa in a frame | `'self'` | `'none'`: a form page could no longer show another page of Serfa. |
| How a service gets the address | A command of Serfa, which writes a file beside the database | An environment variable: each service manager has its own file for it, and a mistake would show only in the log of a service that no longer starts. |
| A file `serve` cannot use | `serve` stops | Starting without the address: links in `127.0.0.1`, without a word. |
| Work past the limit | Wait 10 seconds, then refuse | Refuse at once: two people who answer together would see an error for nothing. Wait without end: a client would not know whether Serfa still works. |
| Limits of answers and of pages | One each | One for both: whoever holds a link could keep the account from publishing. |
| Code past the wait | `server_busy`, `503` | `rate_limited`: the one who waited did nothing too fast. `storage_unavailable`: it sends the reader to the log, where there is no cause to find. |
| An option that a command does not take | Refused | Ignored: the person believes it took effect. |
| `serfa public-url --addr` | Refused | Taking effect: the command writes a file and contacts no server, so there is nothing to aim at. |
| Where `serfa list` says the address | Standard error, after the list | Standard output: a script that reads the list would get one more line. |
| Long name or type in `show` | Whole, out of the alignment | Cut: the name is what an answer has to repeat. |
