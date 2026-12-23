# Contribute to Serfa

## Run the CI checks from a fresh clone

Install Git, [rustup](https://rustup.rs/), a C compiler for bundled SQLite
(`build-essential` on Ubuntu or the Xcode Command Line Tools on macOS),
Node.js with npm, and Google Chrome. The pinned Rust version and its
`rustfmt` and `clippy` components are in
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
channel in headless mode and simulate the page requests. Install
Google Chrome in its standard location. `npm ci` installs the
locked `playwright-core` version. Node.js tests the dashboard directly.
The last test checks that this file lists each command the workflows run.

```sh
(cd server/tests/browser && npm ci --include=dev --no-audit && npm test)
cargo test --locked
node --test server/tests/dashboard.test.mjs
node --test server/tests/contributing.test.mjs
```

The `rust` job runs the commands below. Coordinate any change to a required
job name with a maintainer so branch protection stays in sync.

```sh
git ls-files -z | xargs -0 -I{} find {} -size +512k | awk '{ print } END { exit (NR > 0) }'
cargo fmt --check
cargo build --locked
cargo clippy --all-targets --locked -- -D warnings
```

The `macos` job runs the commands below on macOS arm64, the only runner
that compiles the code under `cfg(target_os = "macos")`. The rest of CI
runs on Ubuntu.

```sh
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

The Rust integration tests open local ports. A clone, the tools listed
above, and access to the dependency registries are enough to run the checks.

## Commit identities

The `commit-identities` job ([workflow](.github/workflows/commit-identities.yml))
fails a pull request when one of its commits carries an author, committer or
`Co-authored-by` address missing from
[`.github/commit-identities`](.github/commit-identities). That file is public: to
contribute under another address, add it in your pull request, or commit under
your GitHub `noreply` address.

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
  Line Tools. You need access to the tap. Homebrew builds the formula
  with its Rust toolchain, independently of `rust-toolchain.toml`.

  ```sh
  brew tap bapmau/serfa https://github.com/bapmau/serfa
  brew install --HEAD serfa
  brew test serfa
  ```

- **Linux x86_64 and aarch64, from an archive.** For each version tag, and for
  pull requests that touch the packaging or the dependencies, the
  [Linux workflow](.github/workflows/linux.yml) builds a static musl binary
  and packs it with [`archive.sh`](packaging/linux/archive.sh). It follows
  the [Linux guide](docs/linux.md) with the systemd user manager of the
  Ubuntu 24.04 runner, installs over the first copy to check that the data
  stays, and starts the binary on Ubuntu 22.04 and Alpine. A runner cannot
  restart. Check the start at boot on a disposable machine when you change
  the [unit](packaging/linux/serfa.service).

Verify other installation targets before announcing support.

## Updates and security advisories

The [Dependabot configuration](.github/dependabot.yml) covers Cargo, npm,
and GitHub Actions. Automatic version update pull requests are paused at
launch. The audit workflows remain active. GitHub Actions updates keep
a full SHA from the official repository. Verify the upstream tag and
commit during review.

The `mcp_responses_match_the_reference` test in `server/tests/contract.rs`
compares MCP responses with
[`server/tests/mcp-responses.json`](server/tests/mcp-responses.json).
It covers `initialize` for each protocol version, `notifications/initialized`,
`tools/list`, and successful and failed `tools/call` requests. The reference
replaces request IDs, dates, session IDs, and the Serfa version with
placeholders. The test catches response changes from Serfa or `rmcp` and
protocol versions added or removed by the SDK. When the change is intended,
regenerate the reference and review the diff in the pull request.

```sh
SERFA_MCP_REFERENCE=write cargo test --locked --test contract mcp_responses_match_the_reference
```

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

## Upgrade jsonschema

Serfa recompiles a question's schema when it receives an answer.
Changing the `jsonschema` version can affect how future answers to existing
questions are judged. Stored verdicts stay the same. Run the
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
regardless of the case's `compatibility` because a question can use any
supported draft. The output shows each change to schema acceptance or
answer validation with the draft, file, and description. The comparison
tool uses a separate workspace outside the standard CI build.

1. In `old/Cargo.toml`, pin the exact `jsonschema` and `referencing` versions
   from the `main` lockfile. In `new/Cargo.toml`, set the candidate versions.
2. If the upgrade changes `server/src/schema.rs` and the old side cannot
   compile, copy the adapter from `main` with
   `git show origin/main:server/src/schema.rs > tools/verdicts/old/schema.rs`.
   Set `[lib]`'s `path` in `old/Cargo.toml` to `schema.rs`.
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
