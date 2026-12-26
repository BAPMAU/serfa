#!/bin/sh
# Checks the links of the tracked Markdown files to a version of this
# repository (…/blob/v1.2.3/PATH and …/tree/v1.2.3/PATH), anchors included.
# The release notes hold them, and are merged before their tag exists.
# Fetches nothing: a tagged version is read from its local tag, and the version
# of Cargo.toml, while it has no tag, from the working tree. Any other version
# is a dead link. The links to main are read from the working tree too.
set -eu
cd "$(dirname "$0")/../.."
trees=$(mktemp -d)
trap 'rm -rf "$trees"' EXIT
current=v$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml)
repository='github\.com/bapmau/serfa/(blob|tree)'

for version in $(git grep -hoiE "$repository/v[0-9][^/[:space:]]*/" -- '*.md' | sed 's|/$||; s|.*/||' | sort -u); do
  if git rev-parse --quiet --verify "refs/tags/$version" >/dev/null; then
    mkdir "$trees/$version"
    git archive --output "$trees/$version.tar" "refs/tags/$version"
    tar -xf "$trees/$version.tar" -C "$trees/$version"
  elif [ "$version" = "$current" ]; then
    ln -s "$PWD" "$trees/$version"
  else
    echo "$version: neither a local tag (git fetch --tags) nor the version of Cargo.toml" >&2
  fi
done

git ls-files -z '*.md' | xargs -0 lychee --offline --include-fragments --no-progress --root-dir "$PWD" \
  --remap "(?i)^https://$repository/main/(.*)\$ file://$PWD/\$2" \
  --remap "(?i)^https://$repository/(v[0-9][^/]*)/(.*)\$ file://$trees/\$2/\$3"
