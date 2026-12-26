# Serfa contract v9 — A stricter public address

[Contract v8](contract-v8.md) still applies, and through it contracts v7, v6,
v5, v4 and v3. V9 tightens the [public address](contract-v8.md#a-public-address):
Serfa refuses what Tailscale Funnel brings from the Internet, and signs the
public address it gives to the CLI. It adds one error code, `forbidden_funnel`.
It also lets a service [keep that address](#where-the-address-comes-from).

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

Browsers ask for it by themselves, without a key. `GET` and `HEAD` answer `204`
without a body, and leave no line in the log. They used to write
`401 unauthorized`, which looked like somebody turned away. The route opens
without a key, like `/` and `/proof`, and holds no data either.

## Threat model

| Surface | Protection | Test |
|---|---|---|
| Address opened to the Internet by Tailscale Funnel | Refused from its header, before the token and the keys. Not covered: Funnel in TCP mode, or Tailscale before 1.72. | `what_funnel_brings_is_refused` |
| Two `Origin` in one write, one of them allowed | Refused: Serfa does not choose. No browser sends two. | `a_repeated_origin_is_refused` |
| Public address changed on its way to the CLI | Signed with the token, for this challenge and this local address. If the address is removed, the links use loopback. | `the_proof_covers_the_public_address`, `an_unsigned_public_address_is_refused` |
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
| `/favicon.ico` | `204` | `404`: still a refusal in the log. |
| How a service gets the address | A command of Serfa, which writes a file beside the database | An environment variable: each service manager has its own file for it, and a mistake would show only in the log of a service that no longer starts. |
| A file `serve` cannot use | `serve` stops | Starting without the address: links in `127.0.0.1`, without a word. |
