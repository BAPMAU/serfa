# Serfa contract v1

> **An earlier contract.** `/questions` is `/forms` since [v7](contract-v7.md),
> and MCP is gone since [v6](contract-v6.md).
> For what Serfa does now, read the [CLI reference](cli.md) and the
> [current contract](https://github.com/BAPMAU/serfa/blob/main/README.md#reference-and-contribution).

This contract describes the guarantees Serfa makes to its clients. Agents use
MCP, while pages and scripts use HTTP. The Go prototype followed this
contract until it was retired (#13). The Rust server follows
[contract v2](contract-v2.md) and refers back to v1 for the behavior it
keeps. The [Serfa skill](../skills/serfa/SKILL.md) verified the full flow on
3 November 2026.

## Request flow

```mermaid
sequenceDiagram
  participant A as Agent
  participant S as serfa
  participant P as Browser page
  A->>S: MCP create_question {id, schema}
  A->>S: PUT /questions/{id}/page (HTML)
  A->>S: GET /questions/{id}/events (Monitor)
  P->>S: GET /questions/{id}/page, then GET /questions/{id}
  P->>S: POST /questions/{id}/answers {answer, comment}
  S-->>P: 201 with the answer (valid, errors)
  S-->>A: event: the answer
  A->>S: MCP get_question {id}
```

## Data model

A **question** is immutable after creation.

| Field | Type | Details |
|---|---|---|
| `id` | Non-empty string | The client chooses a unique ID. Serfa rejects duplicates. |
| `schema` | JSON Schema | Returned byte for byte, with properties in the order the client sent them. |
| `created_at` | RFC 3339, UTC | |
| `answers` | List of answers | Oldest first. |

A question can have a hosted HTML **page**. The question JSON omits the page.

An **answer** can only be appended. It is immutable and cannot be deleted.

| Field | Type | Details |
|---|---|---|
| `answer` | Optional JSON | Value to validate against the schema. |
| `comment` | Optional string | Free text. |
| `valid` | Boolean | `false` if `answer` violates the schema. Otherwise `true`, including without `answer`. |
| `errors` | List, only when `valid` is `false` | `[{"path": "/color", "message": "got number, want string"}]`. `path` is a JSON Pointer in `answer`. Use `""` for the root. |
| `created_at` | RFC 3339, UTC | |

Provide `answer` or `comment`, or both. A `null` answer counts as absent.

In **`flag` mode** (decided on 3 November 2026), Serfa stores an answer that
fails validation with `valid: false` and its `errors`. The reader decides how
to use it.

## MCP tools

The endpoint is `POST /mcp`, using the Streamable HTTP transport. Each tool
returns JSON in text content. A tool failure returns a result with `isError`.

| Tool | Input | Output | Errors |
|---|---|---|---|
| `create_question` | `{id, schema}` | The question | Empty ID, duplicate ID, invalid schema |
| `get_question` | `{id}` | The question and all its answers | Unknown question |
| `list_questions` | `{}` | All questions, in unspecified order | |

## HTTP routes

| Route | Body | Success | Errors |
|---|---|---|---|
| `GET /questions` | | `200`, question list | |
| `GET /questions/{id}` | | `200`, the question | `404` |
| `POST /questions/{id}/answers` | `{"answer": <json>, "comment": "..."}` | `201`, the stored answer with `valid` and `errors` | `400` unreadable body, `404`, `422` missing both `answer` and `comment` |
| `PUT /questions/{id}/page` | Raw HTML, up to 1 MiB | `204` and replaces any existing page | `400` empty page, `404`, `413` page too large |
| `GET /questions/{id}/page` | | `200`, `text/html; charset=utf-8`, the page as uploaded | `404` unknown question or missing page |
| `GET /questions/{id}/events` | | `200`, `text/event-stream`, open until the client disconnects | `404` |

All HTTP errors use the body `{"error": "<message>"}`.

The event stream sends one event per answer. `id` is its position, starting
at 1. `data` is the answer as single-line JSON.

```text
id: 1
data: {"answer":{"color":"blue"},"valid":true,"created_at":"2026-11-03T22:35:33Z"}

```

By default, the stream sends existing answers first and then sends each new
answer as it arrives. `?after=N` skips the first `N` answers so a client can
resume a stream.

## CORS

The `/questions…` routes accept local pages with a `null` origin, such as a
page opened from `file://`, and loopback origins on `localhost`,
`127.0.0.1`, or `[::1]` on any port using `http` or `https`. For these
origins, Serfa sends `Access-Control-Allow-Origin: <origin>` and
`Vary: Origin`. It answers preflight requests with `204` and allows
`GET, POST, PUT, OPTIONS` and the `Content-Type` header. The browser prevents
other origins from reading responses because they receive no CORS headers.
Pages served by Serfa share its origin. `/mcp` sends no CORS headers.

A sandboxed iframe on a remote site also has a `null` origin. In v1, such a
site could read questions, submit answers, and upload a page that Serfa would
then serve from its own origin. This was a known shared-machine security
risk (#2).

## Prototype decisions (3 November 2026)

| Topic | Selection | Alternatives considered |
|---|---|---|
| Where the page comes from | Revised on 4 November (#5). The agent starts from a skill example and adapts it while keeping the page contract. Use `page.html` for values or `briefing.html` for a decision. | Uploading a generic template by default (the 3 November decision), a template registry, a rendering engine |
| How the page is served | Serfa hosts the HTML uploaded by the client through `PUT /questions/{id}/page`. The client supplies the HTML. | `file://`, which the built-in browser rejects, or a separate local server |
| How the agent learns that a new answer arrived | `Monitor` on `GET /questions/{id}/events` | Agent polling, a long-polling `wait_for_answer`, MCP notifications |
| Relationship with `ask-page` | The `ask-page` briefing became `briefing.html` in the Serfa skill, alongside the generic form (#6). | A separate skill using Serfa as a backend, or independent skills |

## Open questions for milestone 2

- ID characters and length. At this stage, any non-empty string is accepted.
- The order of `list_questions` and `GET /questions`.
- Which JSON Schema draft to support. The prototype follows `$schema` and defaults to 2020-12.
