# Coding standards

Consult this document during code review. Enforce mechanical rules with
checks. Use this document for decisions that require reviewer judgment.

## Where the rules live

- **Production code avoids panics.** See the `deny` lints at the top
  of `server/src/lib.rs` and `server/src/main.rs`. The
  [error contract](docs/errors.md#panics-and-shutdown) covers review
  checks that Clippy misses, such as `_ = x;` and `.ok();`.
- **Disallowed methods.** `clippy.toml` lists each method and the reason.
- **Checks before merging.** Run the [CI commands](CONTRIBUTING.md) and
  verify `test`, `rust`, `macos`, `cargo-audit`, and `npm-audit`.
- **Observable behavior.** [Contract v4](docs/contract-v4.md) links to
  earlier contracts. See also the [CLI reference](docs/cli.md) and
  [error contract](docs/errors.md). Update these documents when a
  pull request changes the behavior they describe.

## Review guidelines

- **Show that a test can fail.** For a fix, run the new test before the
  fix and confirm that it fails. For existing behavior, such as during a
  refactor or when covering an existing issue, change the code temporarily
  to violate that behavior and name the mutation in the pull request.
  Bound waits on streams, channels, threads, and requests. A mutation
  that removes the expected event should cause a test failure instead of
  hanging (#127). For a negative assertion such as “no event” or “no
  duplicate,” wait for a bounded interval and set up a case where an
  incorrect event could occur. A test with no pending answer proves
  nothing about whether an event arrives. Arrange the test so a safe
  failing case runs first and stops the test before it can perform the
  behavior the fix prohibits, such as listening on the network or
  contacting the installed Serfa. See `an_address_off_loopback_is_refused`.
- **Initialize handler extensions on every path.** When middleware sets
  an Axum extension for a handler, test every branch that reaches the
  handler. A missing extension can make Axum return a plain-text 500
  instead of the format in [the error contract](docs/errors.md). See
  #90 and `POST /questions//answers`.
- **Mutation testing.** For a `core/` refactor, run `cargo mutants` with
  the manual [mutation workflow](.github/workflows/mutation.yml) to find
  changes missed by tests. It can remove branches and replace operators.
  Widening a pattern still requires a manual mutation. Run server
  mutations on the isolated runner with `scope: workspace`. Locally,
  a mutant that ignores `--addr` can reach the installed Serfa at
  `127.0.0.1:7777`. This also applies to manual mutations involving the
  address, proof, token, database or log path, `--data`, `HOME`, or a
  default value (`cli/client.rs`, `args`, `loopback_addr`, `listen_addrs`,
  `token.rs`, `log.rs`, or `main.rs`). Reason about these cases in the
  pull request. Run one locally only when the task explicitly allows it
  and you have verified that the test can reach only a disposable port,
  as with `localhost` pinning in #133. Use a temporary `--data` directory
  for other local mutations. On pull requests touching `core/src` or
  `server/src`, the optional `in-diff` job mutates changed lines. Review
  any surviving mutation by adding a test or explaining why the mutation
  is equivalent. Pull requests that add only tests, including
  `#[cfg(test)]` modules, wait for the next `scope: workspace` run.
  A mutation under `cfg(target_os = "macos")` always survives on Ubuntu.
  Note it in the pull request with the test that catches it on macOS.
- **Keep shared contract tests easy to integrate.** Server changes
  share `server/tests/contract.rs`. Add tests without rearranging existing
  ones. If a fix makes a block obsolete, remove that block and explain
  why in the pull request.
