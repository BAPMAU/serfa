# Prepare and publish a release

A pull request first sets the version in `Cargo.toml` and in both `Cargo.lock`
files, and adds the release notes, `docs/releases/v<version>.md`. The release
includes a source archive, two Linux archives, and their SHA-256 checksums.
Homebrew builds with the `Cargo.lock` in the archive. This repository remains the Homebrew tap, and the `--HEAD`
channel follows `main`.

Before a minor version, run the [mutation workflow](../.github/workflows/mutation.yml) on all of `main`
with `gh workflow run mutation.yml --ref main -f scope=workspace`, and review each
survivor as the [coding standards](../CODING_STANDARDS.md) ask.

## Build the candidate archive

Choose the release commit from the repository root. The following block
uses the current `HEAD` and stops if the commit is absent from
`origin/main`. Before publishing, verify that the
[release notes](releases/) match that commit.

Run the blocks in this guide in a dedicated POSIX shell (`sh`). With
`set -eu`, the shell stops at the first error and your terminal stays open.

```sh
set -eu
commit=$(git rev-parse --verify 'HEAD^{commit}')
version=$(git show "$commit:Cargo.toml" | sed -n 's/^version = "\(.*\)"$/\1/p')
tag=v$version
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
test -f "$stage/serfa-$version/docs/releases/$tag.md"
```

`git archive` takes the tracked files from the commit. This includes the
Rust workspace, lockfile, agent skill, example pages, and contracts. The
fixed prefix, normalized permissions, and `gzip -n` make the archive
reproducible when using the same Git and gzip versions. Keep the verified
archive and publish those exact bytes. If the temporary directory is gone
by publication time, regenerate the archive from the same commit and
verify that its checksum matches.

## Test the installation before publishing

The [Homebrew workflow](../.github/workflows/homebrew.yml) runs the blocks of
this section and of the previous one on a clean macOS runner, for each version
tag and for pull requests that touch the version, the formula, or this guide.
To run them yourself, use a test Mac without a Serfa tap or installation, and
the same shell as the previous step.

They create a local tap in the temporary directory. The tap uses the candidate
archive through `file://` and clones the same commit for the HEAD test.

```sh
git init --bare --initial-branch=main "$stage/source.git"
git -C "$stage/source.git" fetch --no-tags "$(pwd -P)" "$commit:refs/heads/main"
mkdir -p "$stage/tap/Formula"
git init --initial-branch=main "$stage/tap"
git show "$commit:Formula/serfa.rb" | sed \
  -e "s|^  url .*|  url \"file://$stage/$asset\"|" \
  -e "s|^  sha256 .*|  sha256 \"$sha256\"|" \
  -e "s|^  head .*|  head \"file://$stage/source.git\", branch: \"main\", using: :git|" \
  > "$stage/tap/Formula/serfa.rb"
```

Homebrew loads only the formulas of a tap you trust. The local tap contains
only the candidate formula, and the approval covers both installations. It is
removed at the end, so the public tap test in step 4 asks for its own.

[`service.rb`](../tools/formula/service.rb) starts the command of the formula's
service on a free port, with a temporary database, and checks that Serfa
answers. It does not run `brew services`: step 4 does, on the port and the data
of a real installation.

```sh
git -C "$stage/tap" add Formula/serfa.rb
git -C "$stage/tap" -c user.name=Serfa -c user.email=serfa@example.invalid \
  commit -m "Stage the local release candidate"
brew tap bapmau/serfa "$stage/tap"
brew trust --tap bapmau/serfa
brew install serfa
brew test serfa
ruby tools/formula/service.rb "$stage/tap/Formula/serfa.rb" "$(brew --prefix serfa)/bin"
test "$(serfa --version)" = "$version"
share="$(brew --prefix serfa)/share/serfa"
diff -r "$stage/serfa-$version/skills" "$share/skills"
cmp "$stage/serfa-$version/GLOSSARY.md" "$share/GLOSSARY.md"
cmp "$stage/serfa-$version/SECURITY.md" "$share/SECURITY.md"
docs="$stage/serfa-$version/docs"
for doc in "$docs"/contract-v*.md "$docs/cli.md" "$docs/dashboard.md" "$docs/errors.md" "$docs/linux.md" "$docs/tailscale.md" "$docs/adr/0001-reecriture-rust.md"; do
  cmp "$doc" "$share/docs/${doc#"$docs"/}"
done
brew uninstall serfa
brew install --HEAD serfa
brew test --HEAD serfa
brew uninstall serfa
brew untap bapmau/serfa
brew untrust --tap bapmau/serfa
```

## Try the update before publishing

Try the update from the latest published release to the candidate, on
disposable data. It needs Google Chrome, and takes a few minutes the first
time, to build both versions.

```sh
(cd server/tests/browser && npm ci --include=dev --no-audit)
node tools/upgrade/upgrade.mjs --to "$commit" || echo "Read each FAIL line before going on."
```

[The script](../tools/upgrade/upgrade.mjs) checks that forms, answers, and pages
are kept, that links and tabs opened before the update still work, and that one
can go back to the old version with a copy of the database. Each `FAIL` line is
a regression to fix, or a break that the release notes must announce.

The last part updates a Serfa that has a public address. From 0.2.0, it prints a
`known` line: the new commands exit with `7` until the server restarts, as the
[notes of 0.2.1](releases/v0.2.1.md) announce. There is nothing to fix. If they
stop doing so, the line becomes a `FAIL`: correct the notes.

`--from` takes another version to update from. For a prerelease that no commit
gives, pass its program and the `skills/serfa` folder installed with it, with
`--from-binary` and `--from-skill`.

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
   In a pull request, replace `url` and `sha256` in `Formula/serfa.rb`
   with the printed lines. Keep the release assets associated with the tag.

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
   produce different bytes that Homebrew would reject.

   After the pull request is merged, for each release, run the
   [public installation workflow](../.github/workflows/public-install.yml)
   with `gh workflow run public-install.yml -f tag="$tag"`. On a clean macOS
   runner, it runs the block below, then creates a form and answers it on its
   page with `curl`.

   A runner does not show the permissions macOS asks for, the browser, or a
   person opening the link of a page. When a release changes the service or the
   pages, check these by hand: run the block on a clean Mac with port `7777`
   free, then open a form from its link and answer it. If Homebrew asks you
   to trust the public formula, run
   `brew trust --formula bapmau/serfa/serfa` after `brew tap`.

   ```sh
   set -eu
   tag=v0.2.1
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
   cmp "$stage/serfa-$version/GLOSSARY.md" "$share/GLOSSARY.md"
   cmp "$stage/serfa-$version/SECURITY.md" "$share/SECURITY.md"
   docs="$stage/serfa-$version/docs"
   for doc in "$docs"/contract-v*.md "$docs/cli.md" "$docs/dashboard.md" "$docs/errors.md" "$docs/linux.md" "$docs/tailscale.md" "$docs/adr/0001-reecriture-rust.md"; do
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
git clone --branch v0.2.1 --depth 1 https://github.com/bapmau/serfa.git serfa-v0.2.1
cd serfa-v0.2.1
cargo install --locked --path server
serfa --version
```

Run `serfa` to start the server. Follow the README to set up the skill,
with `$PWD/skills/serfa` as its location.
