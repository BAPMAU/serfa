# Answer from your phone with Tailscale

Serfa listens on its own machine only. [Tailscale Serve](https://tailscale.com/docs/features/tailscale-serve)
can publish it over HTTPS to the devices of your private network. You need a
version of Serfa that knows `--public-url` (`serfa --help` lists it), Tailscale
on both devices, and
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

On Linux, with the [service](linux.md), run `systemctl --user edit serfa` and
add these lines.

```ini
[Service]
ExecStart=
ExecStart=%h/.local/bin/serfa serve --public-url https://box.example.ts.net
```

Then restart Serfa.

```sh
systemctl --user restart serfa
```

On macOS, the Homebrew service takes no option. Stop it, and run Serfa
yourself.

```sh
brew services stop serfa
serfa serve --public-url https://box.example.ts.net
```

## 3. Open the inbox

On the machine, print the link of the inbox, and open it on your phone.

```sh
serfa dashboard
```

The link opens every form: send it to yourself only. From now on, `serfa ask`,
`serfa show`, and `serfa publish` print links with the same address. Earlier
links in `127.0.0.1` still open on the machine itself. `serfa show <id>` gives
the new one.

If the page says `forbidden_origin`, `--public-url` is not the address in the
browser: compare the name and the port.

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
```

Then remove `--public-url` and restart Serfa. Its links use `127.0.0.1` again.
