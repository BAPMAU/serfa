# Coding standards

Consult this document during code review. Enforce mechanical rules with
checks. Use this document for decisions that require reviewer judgment.

## Where the rules live

- **Production code avoids panics.** See the `deny` lints at the top
  of `server/src/lib.rs` and `server/src/main.rs`. The
  [error contract](docs/errors.md#panics-and-shutdown) covers review
  checks that Clippy misses, such as `_ = x;` and `.ok();`.
- **Disallowed methods.** `clippy.toml` lists each method and the reason.
- **Bounded waits in tests.** Clippy refuses the waits that end only
  when the other side does: a channel's `recv`, a thread's `join`, a
  child's `wait`, `output` and `status`, and Tokio's `read_to_end` and
  `read_to_string`. In `server/tests`, `bounded::status` and
  `bounded::output` wait for a child with a bound. A wait bounded another
  way, such as a timeout around it or a child already killed, carries
  `#[allow(clippy::disallowed_methods, reason = "...")]` naming its
  bound. Review still covers what Clippy cannot see: requests and
  streams awaited outside `tokio::time::timeout`, Tokio channels, and
  `std::io::Read` on a pipe or a socket.
- **Checks before merging.** Run the [CI commands](CONTRIBUTING.md) and
  verify `test`, `rust`, `macos`, `links`, `cargo-audit`, and `npm-audit`.
- **Observable behavior.** [Contract v10](docs/contract-v10.md) links to
  earlier contracts. See also the [CLI reference](docs/cli.md) and
  [error contract](docs/errors.md). Update these documents when a
  pull request changes the behavior they describe.
- **One contract number per release.** Until a release ships the latest
  contract, changes go into its file. The first change after that release
  opens the next number.

## Review guidelines

- **Show that a test can fail.** For a fix, run the new test before the
  fix and confirm that it fails. For existing behavior, such as during a
  refactor or when covering an existing issue, change the code temporarily
  to violate that behavior and name the mutation in the pull request.
  Bound waits on streams, channels, threads, and requests. A mutation
  that removes the expected event should cause a test failure instead of
  hanging. For a negative assertion such as “no event” or “no
  duplicate,” wait for a bounded interval and set up a case where an
  incorrect event could occur. A test with no pending answer proves
  nothing about whether an event arrives. Arrange the test so a safe
  failing case runs first and stops the test before it can perform the
  behavior the fix prohibits, such as listening on the network or
  contacting the installed Serfa. See `an_address_off_loopback_is_refused`.
- **The test sets the time.** A rule that depends on time is tested through
  the `Clock` port, on both sides of its bound: see `start_at` in
  `server/tests/contract.rs`. A test that sleeps, or measures the machine,
  fails when the machine is busy.
  A bound on a cost is the one exception, when the result alone does not
  show the cost: set it at five times the normal time or more, and below the
  measured cost of the regression it guards against. Cut the wait short with
  `tokio::time::timeout`, as `schema_validation` does. A clock read after the
  answer never fails if the answer takes hours.
- **Initialize handler extensions on every path.** When middleware sets
  an Axum extension for a handler, test every branch that reaches the
  handler. A missing extension can make Axum return a plain-text 500
  instead of the format in [the error contract](docs/errors.md).
  `POST /forms//answers` once did: the middleware does not take an empty ID
  for a form page, so it set nothing, and the router still called the handler.
- **Bound every output that grows with untrusted input.** This covers a
  refusal, an error list, a log line, and a response. Name the bound with
  a constant, as `MAX_FIELDS` in `server/src/http.rs` and `MAX_ERRORS` in
  `server/src/bounds.rs` do. A bound on the number of items is not enough
  when each item can repeat the input: bound the size of each, and of the
  whole. Apply the bound while the output is built, not to a finished one,
  and check what a dependency builds before it returns. The pull request
  that introduces the output gives its worst case, measured on a disposable
  instance: size sent, size returned, peak memory.
  [The probe](tools/worst-case/probe.py) measures them before and after the
  change, on the requests you give it.
  [SECURITY.md](SECURITY.md) says who can send what.
- **Ask the library instead of imitating it.** A guard that foresees what a
  dependency will do takes its facts from that dependency: `with_refs` in
  `server/src/schema.rs` resolves references with the validator's own
  `referencing`, and asks the draft which keywords it has. A second reading
  of the same format differs one day, and then refuses good input or lets
  the costly one through. A pull request that changes `schema.rs` lists the
  verdicts that move: see
  [how to compare them](CONTRIBUTING.md#compare-a-change-of-schemars).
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
  as in `localhost_stays_on_the_address_that_proved_itself`: Serfa and the
  program that must not get the token both listen on a port the test opened.
  Use a temporary `--data` directory for other local mutations. On pull
  requests touching `core/src` or `server/src`, the optional `in-diff` job
  mutates changed lines. Review any surviving mutation by adding a test or
  explaining why the mutation is equivalent. Pull requests that add only
  tests, including `#[cfg(test)]` modules, wait for the next `scope: workspace` run.
  A mutation under `cfg(target_os = "macos")` always survives on Ubuntu.
  Note it in the pull request with the test that catches it on macOS.
- **Keep shared contract tests easy to integrate.** Server changes
  share `server/tests/contract.rs`. Add tests without rearranging existing
  ones. If a fix makes a block obsolete, remove that block and explain
  why in the pull request.
