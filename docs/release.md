# Prepare and publish the first stable release

The proposed first tag is `v0.1.0`. The release includes a source archive,
two Linux archives, and their SHA-256 checksums. Homebrew builds with the `Cargo.lock` in the
archive. This repository remains the Homebrew tap, and the `--HEAD`
channel follows `main`.

## Build the candidate archive

Choose the release commit from the repository root. The following block
uses the current `HEAD` and stops if the commit is absent from
`origin/main`. Before publishing, verify that the
[release notes](releases/v0.1.0.md) match that commit.

Run the blocks in this guide in a dedicated POSIX shell (`sh`). With
`set -eu`, the shell stops at the first error and your terminal stays open.

```sh
set -eu
tag=v0.1.0
version=${tag#v}
commit=$(git rev-parse --verify 'HEAD^{commit}')
git fetch --quiet origin main
git merge-base --is-ancestor "$commit" origin/main
stage=$(mktemp -d)
asset="serfa-$version.tar.gz"

git -c tar.umask=0022 -c 'tar.tar.gz.command=gzip -n -6' \
  archive --format=tar.gz --prefix="serfa-$version/" "$commit" > "$stage/$asset"
(cd "$stage" && shasum -a 256 "$asset" > "$asset.sha256")
sha256=$(cut -d ' ' -f 1 "$stage/$asset.sha256")
tar -xzf "$stage/$asset" -C "$stage"
test -f "$stage/serfa-$version/LICENSE"
grep -qx "version = \"$version\"" "$stage/serfa-$version/Cargo.toml"
```

`git archive` takes the tracked files from the commit. This includes the
Rust workspace, lockfile, agent skill, example pages, and contracts. The
fixed prefix, normalized permissions, and `gzip -n` make the archive
reproducible when using the same Git and gzip versions. Keep the verified
archive and publish those exact bytes. If the temporary directory is gone
by publication time, regenerate the archive from the same commit and
verify that its checksum matches.

## Test the installation before publishing

On a test Mac without a Serfa tap or installation, create a local tap in
the temporary directory. The tap uses the candidate archive through
`file://` and clones the same commit for the HEAD test. Run these blocks
in the same shell as the previous step.

```sh
git init --bare --initial-branch=main "$stage/source.git"
git -C "$stage/source.git" fetch --no-tags "$(pwd -P)" "$commit:refs/heads/main"
mkdir -p "$stage/tap/Formula"
git init --initial-branch=main "$stage/tap"
git show "$commit:Formula/serfa.rb" > "$stage/tap/Formula/serfa.rb"
printf '  url "file://%s/%s"\n  sha256 "%s"\n' "$stage" "$asset" "$sha256"
printf '  head "file://%s/source.git", branch: "main", using: :git\n' "$stage"
```

In `$stage/tap/Formula/serfa.rb`, add the printed `url` and `sha256` lines
after `homepage` and replace `head` with the third line. If Homebrew asks
you to trust the tap, inspect the formula and run
`brew trust --tap bapmau/serfa` after `brew tap`. The local tap contains
only the candidate formula. The approval covers both installations,
even after uninstalling the stable version. After `brew untap`, remove
the approval with `brew untrust --tap bapmau/serfa` so the public tap
test in step 4 asks for its own approval.

```sh
git -C "$stage/tap" add Formula/serfa.rb
git -C "$stage/tap" -c user.name=Serfa -c user.email=serfa@example.invalid \
  commit -m "Stage the local release candidate"
brew tap bapmau/serfa "$stage/tap"
brew install serfa
brew test serfa
test "$(serfa --version)" = "$version"
share="$(brew --prefix serfa)/share/serfa"
diff -r "$stage/serfa-$version/skills" "$share/skills"
docs="$stage/serfa-$version/docs"
for doc in "$docs"/contract-v*.md "$docs/cli.md" "$docs/dashboard.md" "$docs/errors.md" "$docs/adr/0001-reecriture-rust.md"; do
  cmp "$doc" "$share/docs/${doc#"$docs"/}"
done
brew uninstall serfa
brew install --HEAD serfa
brew test --HEAD serfa
brew uninstall serfa
brew untap bapmau/serfa
```

## Publish and enable the stable channel

1. Verify that CI passed on `main` for this commit. The following command
   must print only `success`.

   ```sh
   gh run list --commit "$commit" --workflow ci.yml --event push --json conclusion --jq '.[].conclusion' | sort -u
   ```

   Once the maintainer approves publication, create an annotated tag at
   the verified commit with `git tag -a "$tag" "$commit" -m "serfa $version"`
   and push it with `git push origin "refs/tags/$tag"`.
   Pushing the tag starts the [Linux workflow](../.github/workflows/linux.yml).
   It builds and tries the Linux archives, and publishes nothing. Wait for
   it to pass, then download and check the archives.

   ```sh
   run=$(gh run list --workflow linux.yml --event push --branch "$tag" --json databaseId --jq '.[0].databaseId')
   gh run watch "$run" --exit-status
   gh run download "$run" --dir "$stage/linux"
   for arch in x86_64 aarch64; do
     (cd "$stage/linux/serfa-linux-$arch" && shasum -a 256 -c "serfa-linux-$arch.tar.gz.sha256")
   done
   ```

2. Publish the verified archives and checksums with the release notes from
   the same commit. Use the uploaded release asset as the source, so
   you control the archive bytes. The [Linux guide](linux.md#download)
   downloads the Linux archives by name from the latest release: keep their
   names.

   ```sh
   gh release create "$tag" "$stage/$asset" "$stage/$asset.sha256" \
     "$stage"/linux/serfa-linux-*/serfa-linux-* \
     --verify-tag --title "serfa $version" \
     --notes-file "$stage/serfa-$version/docs/releases/$tag.md"
   ```

3. Once the release is public, verify the download without credentials.
   In `Formula/serfa.rb`, insert the printed lines after `homepage` so
   they appear before `license`, as required by `brew style`. In the
   same pull request, change the end-user commands from `--HEAD` to
   `brew install serfa` in the README and Go migration guide. An existing
   HEAD installation must be stopped, uninstalled, then installed without
   `--HEAD` and started again; `brew reinstall` preserves its channel.
   Link to the Cargo instructions below. Keep the
   release assets associated with the tag.

   ```sh
   url="https://github.com/bapmau/serfa/releases/download/$tag/$asset"
   curl --disable --fail --silent --show-error --location "$url" -o "$stage/download.tar.gz"
   cmp "$stage/$asset" "$stage/download.tar.gz"
   printf '  url "%s"\n  sha256 "%s"\n' "$url" "$sha256"
   ```

4. Before merging the activation pull request, rerun the first two
   sections from a clone at the tag on a clean Mac. Put the public
   `url` and `sha256` from step 3 in the local tap formula. Use the
   published checksum since a different Git or gzip version can
   produce different bytes that Homebrew would reject. After the
   pull request is merged, run the following public installation
   check on a clean Mac with port `7777` free. If Homebrew asks you
   to trust the public formula, run
   `brew trust --formula bapmau/serfa/serfa` after `brew tap`.

   ```sh
   set -eu
   tag=v0.1.0
   version=${tag#v}
   stage=$(mktemp -d)
   curl --disable --fail --silent --show-error --location \
     "https://github.com/bapmau/serfa/releases/download/$tag/serfa-$version.tar.gz" | tar -xzf - -C "$stage"
   brew tap bapmau/serfa https://github.com/bapmau/serfa
   brew install serfa
   brew test serfa
   test "$(serfa --version)" = "$version"
   share="$(brew --prefix serfa)/share/serfa"
   diff -r "$stage/serfa-$version/skills" "$share/skills"
   docs="$stage/serfa-$version/docs"
   for doc in "$docs"/contract-v*.md "$docs/cli.md" "$docs/dashboard.md" "$docs/errors.md" "$docs/adr/0001-reecriture-rust.md"; do
     cmp "$doc" "$share/docs/${doc#"$docs"/}"
   done
   brew services start serfa
   trap 'brew services stop serfa' EXIT
   for attempt in 1 2 3 4 5 6 7 8 9 10; do
     if serfa list --json >/dev/null 2>&1; then break; fi
     sleep 1
   done
   serfa list --json
   ```

## Install from the tag with Cargo

With Rust and Cargo installed, clone the tag and build from it. The agent
skill, example pages, and contracts are available in the clone.

```sh
git clone --branch v0.1.0 --depth 1 https://github.com/bapmau/serfa.git serfa-v0.1.0
cd serfa-v0.1.0
cargo install --locked --path server
serfa --version
```

Run `serfa` to start the server. Follow the README to set up the skill
and MCP. Use `$PWD/skills/serfa` as the skill location and
`$HOME/.cargo/bin/serfa mcp-headers` as the `headersHelper`.
