# Security policy

## Supported versions

Until the first stable release, security fixes go to `main`. Use the latest
build of `main` through Homebrew `--HEAD` or build it from source. Security
fixes cover the current Rust build.

## Report a vulnerability privately

Open the [repository security advisories](https://github.com/BAPMAU/serfa/security/advisories)
and choose **Report a vulnerability**. If the button is unavailable, contact
the maintainer through a private channel you already use. Keep the details
confidential until disclosure is coordinated. Use the private channel for the
report and any follow-up.

Include the version from `serfa --version`, the commit if known, your operating
system, the relevant browser version, basic reproduction steps
with sample data, the observed behavior, and its impact. Redact log excerpts
and omit tokens, cookies, links containing keys, databases, and real answers.

## Local access

By default, Serfa listens on `127.0.0.1` and stores data in a SQLite
database owned by the account. The server accepts only loopback addresses.
At startup, `serfa serve --addr` accepts `127.0.0.1`, `[::1]`, or `localhost`
and rejects other values, including `0.0.0.0`.

Use the CLI to contact the server. It verifies the server's proof before
sending the token. Open links only while your server is running on that
port, and prefer an explicit loopback IP address to `localhost`.

| Surface | Access and precautions |
| --- | --- |
| Links with keys | A form link grants access to that form, its answers, and the ability to reply, within [limits](docs/contract-v8.md#limits) that keep it from filling the disk. A dashboard link grants access to the form list and its links, and lets its holder close and reopen forms. A standalone page link opens the page and its assets. Treat these links as credentials, including in browser history, screenshots, and logs. |
| Form pages | Their JavaScript shares Serfa's origin. It can act on forms already opened in that browser. If the dashboard has been opened in that browser, it can read every form and close or reopen any of them with the dashboard key. Upload pages from sources you trust. |
| Standalone HTML pages | The browser runs them in a sandbox with an opaque origin, isolated from form pages and the dashboard. They can still load external content and send data to it. |

See the [server proof in contract v3](docs/contract-v3.md#server-proof-17) and
the threat models in [contract v4](docs/contract-v4.md#threat-model),
[contract v5](docs/contract-v5.md#threat-model) and
[contract v8](docs/contract-v8.md#threat-model) for details.
