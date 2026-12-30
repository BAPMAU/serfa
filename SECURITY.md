# Security policy

## Supported versions

Security fixes land on `main` and ship in the next
[release](https://github.com/BAPMAU/serfa/releases). Earlier releases do not
receive them:
[update](https://github.com/BAPMAU/serfa/blob/main/README.md#update) to the
latest one.

## Report a vulnerability privately

Open a [private report](https://github.com/BAPMAU/serfa/security/advisories/new)
on GitHub. Only you and the maintainers can read it. Use it for any follow-up,
and keep the details confidential until disclosure is coordinated.

Include the version from `serfa --version`, the commit if known, your operating
system, the relevant browser version, basic reproduction steps
with sample data, the observed behavior, and its impact. Redact log excerpts
and omit tokens, cookies, links containing keys, databases, and real answers.

## Local access

By default, Serfa listens on `127.0.0.1` and stores data in a SQLite
database owned by the account. The server listens on loopback addresses only.
At startup, `serfa serve --addr` accepts `127.0.0.1`, `[::1]`, or `localhost`
and rejects other values, including `0.0.0.0`, even with `--public-url`.

Use the CLI to contact the server. It verifies the server's proof before
sending the token. Open links only while your server is running on that
port, and prefer an explicit loopback IP address to `localhost`.

The token and the [public address](docs/cli.md#public-url-httpshostport--off)
are files beside the database. Serfa checks their mode, not the access control
lists (ACLs) of macOS: one that you add to these files, or that they inherit
from their folder, can open them to another account. `ls -le` shows it.

| Surface | Access and precautions |
| --- | --- |
| Links with keys | A form link grants access to that form, its answers, and the ability to reply, within [limits](docs/contract-v8.md#limits) that keep it from filling the disk. A dashboard link grants access to the form list and its links, and lets its holder close and reopen forms. A standalone page link opens the page and its assets. Treat these links as credentials, including in browser history, screenshots, and logs. |
| Form pages | Their JavaScript shares Serfa's origin. It can act on forms already opened in that browser. If the dashboard has been opened in that browser, it can read every form and close or reopen any of them with the dashboard key. Upload pages from sources you trust. |
| Standalone HTML pages | The browser runs them in a sandbox with an opaque origin, isolated from form pages and the dashboard. They can still load external content and send data to it. |

## Access from other devices

With a public address (`serfa public-url`, or `serfa serve --public-url`), an
HTTPS proxy on the same machine, such as [Tailscale Serve](docs/tailscale.md),
can publish Serfa on a private network. Serfa answers at that address and on
loopback, and refuses any other `Host`. A browser can write only from a page
served at the same address.

Serfa has no user accounts. Whoever reaches the address and holds a link can
use it, from any device. Serfa ignores the identity a proxy sends, because
every account of the machine could forge it.

| Who | What protects you, and what does not |
| --- | --- |
| The Internet | The proxy must keep the address private. Do not publish Serfa with Tailscale Funnel, which opens it to everyone. Serfa refuses the requests that Tailscale marks as coming from Funnel, but [some are not marked](docs/contract-v9.md#what-is-refused). |
| Devices of the private network | They reach the address, but need a link with a key, or the token, to read or write. Your network's rules say which devices get in. |
| Other sites in the same browser, including other machines of the network | They cannot write to Serfa, read its responses, or show a form or the dashboard [in a frame](docs/contract-v9.md#in-a-frame). |
| Another program at the same address, under another path | Nothing: the browser treats both as one site, so its pages can read your forms. Give Serfa a host or a port of its own. |
| Other accounts on the machine | While Serfa runs, they need a key or the token, as on loopback. While it is stopped, one of them can take its port and receive your visitors, with the keys of their links and the dashboard key their browser kept. A browser cannot check the server's proof as the CLI does. If you do not trust those accounts, do not publish Serfa from that machine. |

## Details

See the [server proof in contract v3](docs/contract-v3.md#server-proof-17) and
the threat models in [contract v4](docs/contract-v4.md#threat-model),
[contract v5](docs/contract-v5.md#threat-model),
[contract v8](docs/contract-v8.md#threat-model) and
[contract v9](docs/contract-v9.md#threat-model).
