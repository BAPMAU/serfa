# Contribute to Serfa

- **Report a bug or suggest a change** with an
  [issue](https://github.com/BAPMAU/serfa/issues/new/choose). A vulnerability
  goes through the [security policy](SECURITY.md) instead.
- **Send a small fix** directly as a pull request against `main`. For a change
  to a command, a route, or a page, open an issue first so that we agree on the
  behavior before you write it.
- **Before review**, run the checks below. `test`, `rust`, `macos`, `links`,
  `cargo-audit`, and `npm-audit` must pass to merge. Reviewers follow the
  [coding standards](CODING_STANDARDS.md).

A number such as `#17` in a code comment, a contract, or the ADR comes from the
tracker used before this repository was public. It is not the issue that has this
number here.

The [code of conduct](CODE_OF_CONDUCT.md) applies everywhere in this project.

## Run the CI checks from a fresh clone

Install Git, [rustup](https://rustup.rs/), a C compiler for bundled SQLite
(`build-essential` on Ubuntu or the Xcode Command Line Tools on macOS),
Node.js with npm, Python 3.9 or later, OpenSSL, and Google Chrome. The pinned Rust
version and its `rustfmt` and `clippy` components are in
[`rust-toolchain.toml`](rust-toolchain.toml). Rustup installs them on the
first `cargo` command. The Node.js version is in
[`.node-version`](.node-version). If you use `fnm`, run
`fnm install "$(cat .node-version)"` and `fnm use "$(cat .node-version)"`
from the repository root.

```sh
git clone https://github.com/bapmau/serfa.git
cd serfa
rustc --version
node --version
```

In [CI](.github/workflows/ci.yml), the `test` job runs these commands
from the repository root. The form tests use Playwright's `chrome`
channel in headless mode and simulate the page requests. One test,
`https.test.mjs`, builds Serfa with `cargo` and opens it behind an HTTPS proxy,
with a certificate that `openssl` makes for the run. Install
Google Chrome in its standard location. `npm ci` installs the
locked `playwright-core` version. Node.js tests the dashboard directly.
The Python tests cover the [worst-case probe](#measure-a-worst-case) on
fake servers. The last test checks that this file lists each command the
workflows run.

```sh
(cd server/tests/browser && npm ci --include=dev --no-audit && npm test)
cargo test --locked
node --test server/tests/dashboard.test.mjs
python3 tools/worst-case/test_probe.py
node --test server/tests/contributing.test.mjs
```

The `rust` job runs the commands below. Coordinate any change to a required
job name with a maintainer so branch protection stays in sync.

```sh
git ls-files -z | xargs -0 -I{} find {} -size +512k | awk '{ print } END { exit (NR > 0) }'
cargo fmt --check
cargo build --locked
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked --manifest-path tools/verdicts/Cargo.toml
```

The `macos` job runs the commands below on macOS arm64, the only runner
that compiles the code under `cfg(target_os = "macos")`. The rest of CI
runs on Ubuntu.

```sh
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

The `links` job checks the relative links and the anchors of every tracked
Markdown file with [lychee](https://github.com/lycheeverse/lychee). It
requests no external link. `tagged.sh` checks the links to a version of
this repository, such as those of the release notes, against the tag of that
version, or against your files while the version in `Cargo.toml` has no tag.
It checks the links to `main` against your files.
`installed.sh` checks the documents that the Homebrew formula and the Linux
archive install, from your last commit: a relative link there must lead to an
installed file. It needs Ruby and the GNU tools.
Run them on Linux or in CI to catch a file name in the wrong case, which macOS
accepts.

```sh
cargo install --locked --version 0.24.2 lychee
git ls-files -z '*.md' | xargs -0 lychee --offline --include-fragments --no-progress --root-dir "$PWD"
tools/links/tagged.sh
tools/links/installed.sh
```

The Rust integration tests open local ports. A clone, the tools listed
above, and access to the dependency registries are enough to run the checks.

## Commit identities

The `commit-identities` job ([workflow](.github/workflows/commit-identities.yml))
fails a pull request when one of its commits carries an author, committer or
`Co-authored-by` address missing from
[`.github/commit-identities`](.github/commit-identities). Add the
address you commit with to that file in your first pull request. The file is
public: to keep your own address private, commit under your GitHub `noreply`
address and add that one.

## Platforms and installation

- **Ubuntu 24.04 x64.** CI builds from source and runs the Rust, Node.js,
  and browser tests, formatting checks, and Clippy. The runner image
  provides Google Chrome.
- **macOS 15 arm64.** CI runs the Rust tests and Clippy, including the
  macOS-only code.
- **macOS with Homebrew.** The
  [release procedure](docs/release.md#test-the-installation-before-publishing)
  describes how to test the formula on a clean Mac. To verify the
  development channel from `main`, use Homebrew and the Xcode Command
  Line Tools. Homebrew builds the formula with its Rust toolchain,
  independently of `rust-toolchain.toml`.

  ```sh
  brew tap bapmau/serfa https://github.com/bapmau/serfa
  brew install --HEAD serfa
  brew test serfa
  ```

  Homebrew may upgrade its Rust toolchain first. To try the formula without it,
  [`replay.rb`](tools/formula/replay.rb) runs its `install` and `test` blocks,
  and [`service.rb`](tools/formula/service.rb) the command of its service.

- **Linux x86_64 and aarch64, from an archive.** For each version tag, and for
  pull requests that touch the packaging or the dependencies, the
  [Linux workflow](.github/workflows/linux.yml) builds a static musl binary
  and packs it with [`archive.sh`](packaging/linux/archive.sh). It runs the
  install, update, and remove commands of the [Linux guide](docs/linux.md)
  on the Ubuntu 24.04 runner, checks that the data stays, and starts the
  binary on Ubuntu 22.04 and Alpine. A runner cannot
  restart. Check the start at boot on a disposable machine when you change
  the [unit](packaging/linux/serfa.service).

Verify other installation targets before announcing support.

## Updates and security advisories

The [Dependabot configuration](.github/dependabot.yml) covers Cargo, npm,
and GitHub Actions. Automatic version update pull requests are paused.
The audit workflows remain active. GitHub Actions updates keep
a full SHA from the official repository. Verify the upstream tag and
commit during review.

The [audit workflow](.github/workflows/dependency-audit.yml) checks the
lockfiles on pull requests into `main`, pushes to `main`, and every week.
`cargo audit` uses the current RustSec database and fails on known
vulnerabilities. Review its informational warnings in the log.
`npm audit` includes development dependencies and fails at severity
`low` or higher. These audits report the separate checks `cargo-audit`
and `npm-audit`.

```sh
cargo install --locked --version 0.23.0 cargo-audit
cargo audit --file Cargo.lock
(cd server/tests/browser && npm audit --package-lock-only --include=dev --audit-level=low)
```

For each new advisory, record its ID and dependency path, check how it
affects Serfa, and prefer an update that fixes it. Rerun the audit and
tests after the update. Use a private channel for sensitive details.
If a fix has to wait, record the ID, rationale, mitigations, and a review
date in a follow-up approved by a maintainer. Limit a RustSec exception
in `.cargo/audit.toml` to the advisory ID and link to that follow-up.
Keep any npm advisory visible in the workflow result until it is resolved.

## Measure a worst case

A pull request that adds or changes an output that grows with untrusted input
gives its worst case, as the
[review guidelines](CODING_STANDARDS.md#review-guidelines) ask. Run the
[probe](tools/worst-case/probe.py) on requests you write:

```sh
tools/worst-case/probe.py requests.jsonl
```

It builds `origin/main` and `HEAD`, sends each request to a disposable server
of each build, and prints a table for the pull request: bytes sent and
returned, bytes added to the database and to the log, peak memory of the
server, and duration. The top of the script describes the request file,
including how to answer with the key of a form and how to send a request many
times at once. The probe measures HTTP requests only. It does not measure what a
CLI command prints.

## Upgrade jsonschema

Serfa compiles a form's schema again when it receives an answer, unless it
still has the validator in memory.
Changing the `jsonschema` version can affect how future answers to existing
forms are judged. Stored verdicts stay the same. Run the
[verdict comparison tool](tools/verdicts) for every upgrade of
`jsonschema` or `referencing`. The Dependabot configuration groups their
version updates, while an advisory might update just one package.
`referencing` provides the meta-schemas that
`server/src/schema.rs` uses with `jsonschema`.

The tool compiles `server/src/schema.rs` against the versions in
`tools/verdicts/old/Cargo.toml` and `tools/verdicts/new/Cargo.toml`.
It runs both against the
[JSON Schema Test Suite](https://github.com/json-schema-org/JSON-Schema-Test-Suite)
and `tools/verdicts/cases`. It runs each case as written under the
2020-12 default without `$schema`, then replaces `$schema` with the
meta-schema URL for 2019-09, draft-07, draft-06, and draft-04. It does this
regardless of the case's `compatibility` because a form can use any
supported draft. The output shows each change to schema acceptance or
answer validation with the draft, file, and description. The comparison
tool uses a separate workspace. The `rust` job checks that both sides
compile, but does not run the comparison.

1. In `old/Cargo.toml`, pin the exact `jsonschema` and `referencing` versions
   from the `main` lockfile. In `new/Cargo.toml`, set the candidate versions.
2. If the upgrade changes `server/src/schema.rs` and the old side cannot
   compile, copy the adapter from `main` with
   `git show origin/main:server/src/schema.rs > tools/verdicts/old/schema.rs`,
   and `bounds.rs` the same way. Set their paths in `old/lib.rs` to
   `schema.rs` and `bounds.rs`.
3. Add a file to `cases/` in the suite format, with one case per changelog
   fix and no `$schema`. Read the upstream changelog with
   `gh api repos/Stranger6667/jsonschema/contents/CHANGELOG.md -H "Accept: application/vnd.github.raw"`.
   The crates.io package omits it.
4. Run the comparison tool. The first run clones the test suite at the
   commit pinned in `run.sh` and reuses it on later runs. Update that
   commit if you need to upgrade the suite.

```sh
tools/verdicts/run.sh
```

List changed verdicts in the pull request with their cause from the
changelog. Maintainers review those changes. An upgrade without verdict
changes follows the usual review process. Cargo unifies dependencies that
both versions can use, such as `regex`. The old comparison target may
therefore use a different `regex` from `main`. The checked-in comparison
replays the upgrade from 0.60.2 to 0.63.1 and finds the expected 118
changes, one per case and draft, including 16 from the suite.

### Compare a change of `schema.rs`

The same tool shows what a change of `server/src/schema.rs` accepts, refuses
or judges otherwise. Pin the versions of the `main` lockfile in both
`Cargo.toml` files, copy the adapter of `main` as in step 2, and run the tool.
List the changes in the pull request, and do not commit those edits: the
checked-in comparison stays the one of the last upgrade.
