# Serfa contract v9 — A public address

[Contract v8](contract-v8.md) still applies, and through it contracts v7, v6,
v5, v4 and v3. V9 lets a person open a form, answer it, and read the inbox from
another device, through an HTTPS proxy that runs on Serfa's machine. The
[Tailscale guide](tailscale.md) sets one up. Serfa itself still listens on
loopback only. Without the new option, nothing changes.

## The option

`serfa serve --public-url https://HOST[:PORT]` gives the address at which the
proxy publishes Serfa. It takes that and nothing else: no path, no final `/`,
no `http://`. Any other value stops `serve` with exit code `2`, before it
listens or creates a file. An international host name is written in punycode.
Case does not matter, and `:443` is dropped, as browsers do.

`--addr` keeps its rule: an address outside loopback is refused, with or
without `--public-url`.

## What changes with it

| | Rule |
|---|---|
| `Host` | Loopback as before, or the public `HOST[:PORT]` exactly. Another name, a name that contains it, another port, or no port where it has one: `403 forbidden_origin`. |
| `Origin` of a write to the public address | `https://HOST[:PORT]` exactly. `http://`, `null`, another port, or another host: `403 forbidden_origin`. A client that sends no `Origin`, which no browser omits on a write, still needs the token or a key. |
| `Origin` of a write to loopback | Unchanged. The public origin is refused there. |
| Links | They all start with the public address, even when the request comes from loopback: `url` of `PUT /forms/{id}/page`, `PUT /pages/{id}` and `GET /pages`, `page_url` of `GET /forms`, and what the CLI prints. An agent beside Serfa gives a link that opens on a phone. |
| Form cookie | `Secure` too, when the link is opened at the public address. |
| `GET /proof` | Adds `"public_url": "https://HOST[:PORT]"`. The CLI reads it once the proof is verified, to write its links. |

`X-Forwarded-*`, `Forwarded`, and the identity headers of a proxy, such as
`Tailscale-User-Login`, are ignored.

## What the proxy must do

- Run on the same machine, and connect to Serfa on loopback.
- Serve HTTPS, and send HTTP/1.1 to Serfa.
- Pass `Host` and `Origin` on unchanged. Tailscale Serve does. A proxy that
  rewrites `Host` gets `403` on the answers sent from a page.
- Give Serfa the whole address, from `/`. See the threat model.
- Pass event streams on as they come, without buffering.

The CLI does not use the public address: it still talks to the Serfa of its
own machine, and the proof still signs the loopback address.

## Threat model

The proxy brings requests from other machines to a server that trusted its
loopback address. The token and the keys still decide what opens.

| Surface | Protection | Test |
|---|---|---|
| Network | Serfa refuses to listen outside loopback, public address or not. Only the proxy is reachable, by whoever it lets in. | `a_public_address_does_not_open_the_network` |
| A site whose name points to Serfa (DNS rebinding) | One more `Host` is accepted, compared whole. The refusal does not tell the public address. | `a_host_close_to_the_public_one_is_refused` |
| Another site in the person's browser | One `Origin` can write. This matters on a Tailscale network: browsers see all its machines as one site, so `SameSite=Strict` lets the cookie go from one to the other, and to every port. The page of another machine can send a request with the cookie; the guard refuses the write, and without CORS the page cannot read the answer. | `a_write_from_another_origin_is_refused` |
| Forged proxy headers | Ignored. Every account of the machine can reach the loopback port and write them. | `the_headers_of_a_proxy_open_nothing` |
| Whoever reaches the proxy | `/` and `/proof` open without a key, and hold no data. The rest needs the token or a key, 256 bits each. Serfa does not know who sends a key. | `the_headers_of_a_proxy_open_nothing` |
| Cookie sent in clear | `Secure` at the public address. | `a_person_answers_through_the_public_address` |
| Public address in `/proof` | Any account of the machine, or whoever reaches the proxy, can read it. It is not a secret, and opens nothing. | — |
| Another program at the same address | Not covered: one proxy can serve several programs under different paths, and the browser gives them one origin. A page of the other one could read every form. Give Serfa its own host or port. | — |
| Another account of the machine, while Serfa is stopped | Not covered: it can listen on Serfa's port, and the proxy sends it the visitors. The CLI checks the server's proof, a browser cannot. The impostor gets the keys of the links opened then, and the dashboard key kept by a browser that opened the inbox. Do not publish Serfa from a machine whose other accounts you do not trust. | — |

## Decisions (23 and 24 December 2026)

| Topic | Selection | Alternatives considered |
|---|---|---|
| HTTPS | A proxy on the machine | In Serfa: certificates to get and renew, and a server open to the network. |
| Accepted `Host` | One address, given at start | A list, or any name under a domain: more to get wrong, for a need nobody has yet. |
| Where the address comes from | An option of `serve` | `X-Forwarded-Host`: any account of the machine could choose it, and with it the links Serfa gives. |
| Links asked on loopback | Public | Following the request: the agent on the server would hand over a link that opens nowhere else. |
| Who may enter | Whoever has a key | Tailscale's identity headers: they would let any account of the machine in under any name. |
| How the CLI learns the address | `GET /proof` | Its own option: two settings to keep equal. |
