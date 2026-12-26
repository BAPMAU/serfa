# Answer from your phone with Tailscale

Serfa listens on its own machine only. [Tailscale Serve](https://tailscale.com/docs/features/tailscale-serve)
can publish it over HTTPS to the devices of your private network. You need
Serfa 0.2.1 or later, Tailscale on both devices, and
[HTTPS certificates](https://tailscale.com/docs/how-to/set-up-https-certificates) enabled for
your network. A certificate puts the full name of the machine in a public
register: the name becomes public, not the access.

## 1. Publish Serfa

First look at what the machine publishes already.

```sh
tailscale serve status
```

If the list does not show port 443, publish Serfa there. On Linux, put `sudo`
before `tailscale` if it asks for it.

```sh
tailscale serve --bg --https=443 http://127.0.0.1:7777
```

If port 443 is taken, use another one, such as `--https=8443`. Serfa needs an
address of its own: never add it with `--set-path` beside another program,
whose pages could then read your forms.

The command prints the address, such as `https://box.example.ts.net/`. Serfa
answers `403` there until the next step.

## 2. Give Serfa its address

Give it without the final `/`, with the port unless it is 443.

```sh
serfa public-url https://box.example.ts.net
```

If you start Serfa with `--data`, give the same `--data` to every `serfa` command
of this guide. Without it, the address goes beside the default database, where
your Serfa does not read it.

```sh
serfa public-url https://box.example.ts.net --data ~/work/serfa.db
```

If you start it with `--addr`, put that address after `http://` in
[step 1](#1-publish-serfa), and give the same `--addr` to `serfa dashboard`.

Serfa keeps the address and reads it each time it starts, so restart it now. On
macOS, with the Homebrew service:

```sh
brew services restart serfa
```

On Linux, with the [service](linux.md):

```sh
systemctl --user restart serfa
```

If you gave `--public-url` to `serfa serve` before, in a terminal or with
`systemctl --user edit serfa`, remove it: it wins over the address kept.

## 3. Open the inbox

On the machine, print the link of the inbox, and open it on your phone.

```sh
serfa dashboard
```

The link opens every form: send it to yourself only. From now on, `serfa ask`,
`serfa show`, and `serfa publish` print links with the same address. Earlier
links in `127.0.0.1` still open on the machine itself. `serfa show <id>` gives
the new one.

If the page says `forbidden_origin`, the address given to Serfa is not the one in
the browser: compare the name and the port. The log of the service says which
address Serfa uses, and where it read it.

If it says `forbidden_funnel`, the address is open to the Internet:
[turn Funnel off](#keep-it-private).

## Keep it private

- **Never use Tailscale Funnel for Serfa.** `tailscale funnel` takes the same
  options as `tailscale serve`, and opens the address to the whole Internet.
  `tailscale serve status` must say `tailnet only`. If Funnel is on, turn it off
  with `tailscale funnel --https=443 off`, or the port you chose, then publish
  Serfa again as in [step 1](#1-publish-serfa).
- **Do not count on Serfa to notice.** Serfa refuses what Funnel brings, with
  `403 forbidden_funnel`, when Tailscale marks it: since Tailscale 1.72, and not
  when Funnel forwards TCP ([contract v9](contract-v9.md#what-is-refused)).
- **Every device your Tailscale rules let in reaches the address.** A key or the
  token is still needed to read or write anything. To let in fewer devices,
  change your [access rules](https://tailscale.com/docs/features/access-control/acls).
- **Other accounts on the machine.** If you do not trust them, do not publish
  Serfa from it. The [security policy](../SECURITY.md#access-from-other-devices)
  says why.

## Stop

```sh
tailscale serve --https=443 off
serfa public-url off
```

Then restart Serfa. Its links use `127.0.0.1` again.
