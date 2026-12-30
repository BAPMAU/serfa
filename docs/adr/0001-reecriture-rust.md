---
status: accepted
---

# Rewrite Serfa in Rust with ports and adapters and SQLite

We chose to rewrite Serfa in Rust after testing a prototype in #2 on
3 and 4 November 2026. It passed the Go prototype's tests, including
contract v1. The Rust binary was about half the size and used about
one third of the memory for a service that stays up under
`brew services`. Compilation was eight times slower and the prototype
used about eight times as many dependencies. Those costs affect
installation. We chose the language based on these measurements.
The SQLite, token, and error-handling work in #11 already required
a rewrite, so we favored the lower runtime cost.

## Measurements

We compared the `rust/` prototype with the Go prototype on `main`
(contract v1) on an Apple Silicon Mac. The benchmark script
`rust/bench/measure.sh` was removed during the switch (#13).
It was available in the original history at commit `a4df1f2`.

| Metric | Go prototype | Rust prototype |
|---|---|---|
| Stripped binary | 8.7 MB | **4.7 MB** with `opt-level = "z"`, 8.3 MB with `opt-level = 3` |
| Idle memory (RSS) | 14.9 MB | **5.2 MB** |
| Memory after 500 answers and 50 reads | 20.6 MB | **8.6 MB** |
| Startup to first HTTP response, median of 20 | 9.5 ms | **5.2 ms** |
| Cold release build | **5.5 s** | 45 s |
| Edit one file and rerun tests | **1.8 s** | 2.9 s |
| Dependencies | **18 modules** | 141 crates |
| Lines of code outside tests | **About 490** (JSON store) | About 1,040, including 200 for SQLite and 60 for the loopback guard |
| Lines of tests | 338 | 660 (7 core tests, 5 contract tests) |

The prototype was written in one session and compiled on the first attempt.
Two points took extra work.

- For the `rmcp` 3.x HTTP server API, the source and tests provide examples
  missing from its README.
- On macOS, `strip = true` breaks procedural macros. Set `strip = false`
  under `[profile.release.build-override]`.

Build time is the main cost for a Homebrew formula that builds from source.

## Architecture

```mermaid
flowchart LR
  subgraph Inbound adapters
    MCP["MCP · rmcp (Streamable HTTP)"]
    HTTP["HTTP · axum (CORS, page, SSE)"]
  end
  subgraph core["serfa-core · no dependencies"]
    UC["Serfa operations"]
    DOM["Question, Answer (invariants, flag mode)"]
  end
  subgraph Outbound adapters
    SQL[("SQLite · rusqlite")]
    JS["JSON Schema · jsonschema"]
    CLK["System clock"]
    SIG["Signal · tokio broadcast"]
  end
  MCP --> UC
  HTTP --> UC
  UC --- DOM
  UC -->|Store| SQL
  UC -->|SchemaValidator| JS
  UC -->|Clock| CLK
  UC -->|AnswerSignal| SIG
  SIG -.notifies.-> HTTP
```

- **The core** (`core/`) enforces immutable questions with client-chosen
  unique IDs, append-only answers, the requirement for an answer or
  comment, a 1 MiB page limit, and `flag` mode. The JSON stays as text
  in the core. The core checks depth by reading brackets outside strings
  (#11). Only the validator parses the full value.
- **Ports** are traits in the core: `Store`, `SchemaValidator`,
  `Clock`, and `AnswerSignal`. The SSE stream subscribes to
  `AnswerSignal` and reads the store when an answer arrives.
- **The core is synchronous.** Inbound adapters call it in
  `spawn_blocking` because SQLite blocks.
- The CLI (#3) will be another inbound adapter.

## Implementation decisions

| Topic | Selection | Alternatives considered |
|---|---|---|
| SQL crate | `rusqlite` with `bundled` | SQLite would still be blocking and allow one writer with an async `sqlx` pool. `sqlx` would require an async `Store` port and maintaining a `.sqlx` cache. It uses 148 crates compared with 10 for `rusqlite`. |
| Security | Enforce loopback and require a per-user token in the first Rust version. | Loopback checks alone leave other machine accounts and `null`-origin iframes in scope. Browsers cannot connect to a Unix socket. |
| Distribution | Build the Homebrew formula from source with `depends_on "rust" => :build`. | cargo-dist and bottles were impractical while the repository was private because Homebrew fetches binaries without authenticating. |

The distribution decision used the proposed default. CI (#9) removed
one obstacle to cargo-dist, but the private repository was still
a constraint at the time. The repository has been public since December
2026, and the decision stands: the formula builds from source, with no
bottle.

The prototype already enforced three safeguards.

- A non-loopback `Host` is rejected to block DNS rebinding.
- A write from a remote `Origin` is rejected to block blind POST requests.
- The data directory is created with mode 0700.

The token work (#12) proposed these contract changes.

- The agent sends `Authorization: Bearer`.
- The question page opens through a link carrying a credential and sets
  a `SameSite=Strict` cookie. See [contract v2](../contract-v2.md) for
  the implemented design with question keys.

## Consequences

- Keep `go test` and `cargo test` during the transition (#13). The
  Go prototype is the installed version until the formula switches.
- The prototype selected `rmcp` 3.8 (Streamable HTTP, with `Host` validated
  by default), `axum` 0.8, `jsonschema` 0.60 with default features disabled
  to prevent network or file resolution of `$ref`, and `rusqlite` 0.41.
  `serde_json` uses `preserve_order` for schema property order and
  `raw_value` to return stored JSON as sent.
- SQLite stores a schema version in `PRAGMA user_version` (version 1
  since #11). Each schema change adds a transactional migration.
  Serfa rejects databases newer than the running binary.
- Milestone 2 tracks work outside the prototype, including retention
  (#14), importing data from `~/.serfa/store.json` (#15), and comprehensive
  error handling (#11).
