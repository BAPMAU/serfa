#!/bin/sh
# Checks the relative links of the Markdown files that an installation carries,
# anchors included: a file may be in the repository and missing from there.
# The trees are those that the Homebrew formula and archive.sh make from HEAD,
# so commit first. Fetches nothing, builds nothing. Needs Ruby, and GNU tar and
# coreutils for archive.sh.
set -eu
cd "$(dirname "$0")/../.."
trees=$(mktemp -d)
trap 'rm -rf "$trees"' EXIT
mkdir "$trees/source" "$trees/formula" "$trees/archive"

git archive --output "$trees/source.tar" HEAD
tar -xf "$trees/source.tar" -C "$trees/source"
ruby tools/formula/replay.rb "$trees/source/Formula/serfa.rb" "$trees/source" "$trees/formula" --skip-build

# Any file stands for the program.
packaging/linux/archive.sh tools/links/installed.sh links "$trees"
tar -xzf "$trees/serfa-linux-links.tar.gz" -C "$trees/archive"

find "$trees/formula" "$trees/archive" -name '*.md' -print0 |
  xargs -0 lychee --offline --include-fragments --no-progress
