#!/bin/sh
# Packs a built serfa for Linux: archive.sh BINARY ARCH OUTDIR writes
# serfa-linux-ARCH.tar.gz and its .sha256 in OUTDIR. Needs GNU tar.
# Under its top folder, the tree is the one of ~/.local (docs/linux.md).
set -eu
binary=$(realpath "$1") arch=$2 out=$(realpath "$3")
cd "$(dirname "$0")/../.."
asset="serfa-linux-$arch.tar.gz"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
share="$stage/serfa/share/serfa"

install -D -m 755 "$binary" "$stage/serfa/bin/serfa"
install -D -m 644 packaging/linux/serfa.service "$stage/serfa/share/systemd/user/serfa.service"
# Committed files only. They link to one another: tools/links/installed.sh fails if one
# is missing.
mkdir -p "$share"
git archive HEAD LICENSE GLOSSARY.md SECURITY.md skills 'docs/contract-v*.md' docs/cli.md docs/dashboard.md \
  docs/errors.md docs/linux.md docs/tailscale.md docs/adr/0001-reecriture-rust.md | tar -x -C "$share"

# Files only: an entry for bin/ or share/ would reset the mode of the folders
# already in ~/.local. Fixed order, owner, modes and date: the same files
# give the same bytes.
(cd "$stage" && find serfa -type f | LC_ALL=C sort) > "$stage/files"
tar -C "$stage" -c -T "$stage/files" --owner=0 --group=0 --numeric-owner \
  --mode='u=rwX,go=rX' --mtime="@$(git log -1 --format=%ct)" -f "$stage/serfa.tar"
gzip -n -9 < "$stage/serfa.tar" > "$out/$asset"
cd "$out"
sha256sum "$asset" > "$asset.sha256"
