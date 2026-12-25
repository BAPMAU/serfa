# Install Serfa on Linux

The archives run on x86_64 and aarch64 without Rust, Homebrew, or a
particular C library. They are part of each release since 0.2.0. The
service needs systemd. Serfa runs under your account, listens on
`127.0.0.1:7777`, and keeps its data in `~/.serfa`.

| Installed file | Location |
| --- | --- |
| Program | `~/.local/bin/serfa` |
| Service | `~/.local/share/systemd/user/serfa.service` |
| Agent skill, contracts, and license | `~/.local/share/serfa` |

## Download

From a session opened by login or SSH, download the latest release and
check the download. `uname -m` prints your architecture.

```sh
cd "$(mktemp -d)"
asset="serfa-linux-$(uname -m).tar.gz"
url="https://github.com/bapmau/serfa/releases/latest/download/$asset"
curl -fsSL --remote-name-all "$url" "$url.sha256"
sha256sum -c "$asset.sha256"
```

## Install

Unpack the archive in `~/.local` and start the service. With
`enable-linger`, Serfa starts with the machine and keeps running after you
log out.

```sh
mkdir -p ~/.local
tar -xzf "$asset" --strip-components=1 -C ~/.local
systemctl --user daemon-reload
systemctl --user enable --now serfa
loginctl enable-linger "$USER"
sleep 1 # The first start creates the token.
~/.local/bin/serfa list
```

The last command prints an empty table on a new installation. If your shell
does not find `serfa`, open a new session. Most distributions add
`~/.local/bin` to `PATH` at login once the directory exists. Otherwise, add it
in your shell profile.

`systemctl --user status serfa` shows the state of the service and
`journalctl --user -u serfa` its log.

To use Serfa from Claude Code on the same machine, link the skill.

```sh
mkdir -p ~/.claude/skills
ln -sfn ~/.local/share/serfa/skills/serfa ~/.claude/skills/serfa
```

## Update

Save a copy of the database, repeat the [download](#download), then replace
the files and restart the service. The database and the token stay in
`~/.serfa`.

```sh
~/.local/bin/serfa dump ~/"serfa-$(date +%F).db"
rm -rf ~/.local/share/serfa
tar -xzf "$asset" --strip-components=1 -C ~/.local
systemctl --user daemon-reload
systemctl --user restart serfa
~/.local/bin/serfa --version
```

## Remove

```sh
systemctl --user disable --now serfa
rm ~/.local/bin/serfa ~/.local/share/systemd/user/serfa.service
rm -rf ~/.local/share/serfa
systemctl --user daemon-reload
```

Your forms and answers remain in `~/.serfa`. Delete that directory to
erase them. If no other service of your account needs to run while you are
logged out, run `loginctl disable-linger "$USER"`. If you changed the unit with
`systemctl --user edit serfa`, also delete
`~/.config/systemd/user/serfa.service.d`.

## Use it from another computer

To open forms and answer from your phone or another computer, publish Serfa on
your private network: see the [Tailscale guide](tailscale.md).

Serfa itself accepts connections from its own machine only. To reach it from
another computer without Tailscale, or with the CLI, open an SSH tunnel there and leave it running.

```sh
ssh -N -L 7777:127.0.0.1:7777 you@server
```

Use the same port on both sides. Links contain the port, and the CLI rejects
a server that proves its identity for a different one. The links Serfa prints
on the server then open in a browser on your computer.

To use the CLI through the tunnel, install Serfa on your computer too and copy
the server's token to a directory of its own. The token opens every form,
so keep it private.

```sh
mkdir -m 700 ~/.serfa-server
scp -p you@server:.serfa/token ~/.serfa-server/token
serfa list --data ~/.serfa-server/serfa.db
```

If port 7777 is already taken on your computer, for example by its own Serfa,
move the server to another port. Run `systemctl --user edit serfa` on the
server, add these lines, and restart the service.

```ini
[Service]
ExecStart=
ExecStart=%h/.local/bin/serfa serve --addr 127.0.0.1:17777
```

Open the tunnel with `-L 17777:127.0.0.1:17777`, and set
`SERFA_ADDR=127.0.0.1:17777` for the CLI on both machines.
