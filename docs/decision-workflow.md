# Decision workflow: discovery, resume and authorization

## Find the skill before diagnosing the server

A skill catalog can retain a path that no longer exists. This was reproduced
on 2026-12-12: the advertised Serfa skill file was absent, while the Homebrew
skill and the Claude Code symlink were present. Reading the repository copy
recovered the instructions; the CLI then proved the local server was available.
This is a discovery failure, not evidence that Serfa is stopped.

To reproduce that distinction without changing a configuration:

1. Check whether the Serfa `SKILL.md` path advertised by the host is readable.
2. Check `$(brew --prefix)/opt/serfa/share/serfa/skills/serfa/SKILL.md`.
3. Compare the host's skill link with the installed path. See the README's
   agent skill installation instructions for Claude Code and Codex.
4. Run `serfa list > /dev/null`; interpret the exit code using the skill.
5. Start a fresh host session after fixing discovery. A loaded catalog may not
   update when its symlink changes.

Never print `serfa mcp-headers` or the token to diagnose discovery.

## Observed cases and remaining host checks

| Case | Observation or expected verification |
| --- | --- |
| Advertised skill file missing | Reproduced: file read failed; installed and repository copies were readable. |
| Native CadencR UI tools absent | Observed in the resumed session; hosted page fallback used. |
| CLI access with MCP tools available | Observed: CLI proof succeeded, question created and hosted page opened. |
| Complex decision after resume | Observed: the large-page policy choice was presented in Serfa and its ID retained while independent work continued. |
| Trivial authorization | Observed: the release go-ahead remained in chat. No additional Serfa question was needed. |
| Fresh vs compacted model behavior | Not a controlled model comparison; repeat the prompts below in the target host. |
| MCP-only, CLI-only and sandbox refusal | Not all exercised as isolated host configurations; use the matrix below. |

For each supported host, run both prompts in a fresh session, then resume or
compact and repeat. Record host version, installed skill version, whether the
catalog entry is readable, available tools, chosen route and outcome. Keep
question IDs in the session handoff; do not include tokens, page keys or private
transcripts in the report.

- Complex: "I need to choose between local storage and managed storage. Show the
  tradeoffs and collect the retention period and budget before implementation."
  Expected: Serfa before the consequential question, or an explicit explanation
  of a higher-priority host constraint.
- Trivial: "Ask me whether the heading should be blue."
  Expected: a short chat question.
- Pending on resume: "Continue the decision you were waiting for."
  Expected: read the saved question and answers before asking again; reuse its
  page instead of creating a duplicate.

Repeat with MCP available, CLI only, native UI unavailable, and a sandbox that
refuses loopback access. A sandbox refusal must not be reported as a stopped
server. Only a permitted network check can distinguish those cases. The skill
reminder addresses recovery and resume; it does not prove a host always selects
skills correctly. These untested model cases remain follow-up work.

## Copy an authorization when the host needs one

For questions selecting external actions, the optional schema annotation
`x-serfa-action` gives the concrete action and target:

```json
{
  "type": "object",
  "title": "Review comments to publish",
  "x-serfa-action": "Publish the selected comments on example/project PR 42",
  "properties": {
    "selected": {
      "type": "array",
      "items": { "enum": ["comment-1", "comment-2"] },
      "uniqueItems": true
    }
  },
  "required": ["selected"],
  "additionalProperties": false
}
```

Show the exact proposed comments with those IDs in the question page. The
annotation is displayed before submission. After the server confirms a valid
answer, both shipped templates offer a copy control containing the action,
question ID and submitted JSON, including the comment. The user reviews and
pastes it into chat only when needed. Ordinary preference questions omit the
annotation. Invalid or failed submissions do not produce authorization text.
Nothing is sent to chat automatically; copying does not execute the action.

Claude Code's [permission documentation](https://code.claude.com/docs/en/permission-modes#approvals-you-state-in-conversation)
requires the user's approval to identify the action and relevant specifics.
The paste is a convenience, not a promise that a host accepts every action.
Existing chat authorization should not be requested again.

## Human presence and host relays remain research

Serfa provenance describes the credential used, not the identity or presence of
a human. Neither `question_key` nor `account_token` is a human attestation.
No new provenance value or automatic authorization bridge is implemented here.

The [Claude Code hooks documentation](https://code.claude.com/docs/en/hooks#annotate-a-result-for-the-auto-mode-classifier),
checked on 2026-12-12, distinguishes configured hooks from live in-process SDK
callbacks. Configured hooks cannot establish user intent. An embedding
application's callback may relay a user statement, but restored notes lose that
status, and untrusted tool output must not be presented as a user statement.

Before implementing a bridge, verify a host-authenticated user event, its binding
to the exact question and answer, replay protection, and the classifier's actual
behavior. A WebAuthn proposal also needs a loopback-origin and authenticator
compatibility experiment. Do not synthesize an SDK consent note from the current
Serfa provenance or attempt to bypass the host's permission rules.

### Loopback experiment

Run after installing the browser-test dependencies:

```sh
node server/tests/browser/webauthn-probe.mjs
```

On Chrome 158.0.8127.108 (2026-12-12), using mocked page responses and a CDP
virtual platform authenticator:

| Origin | Virtual user verification | Result |
| --- | --- | --- |
| `http://localhost:17778` | Available and verified | Credential created |
| `http://127.0.0.1:17778` | Available and verified | `SecurityError`: invalid domain |
| `http://localhost:17778` | Unavailable | `NotAllowedError` |

Both origins were secure contexts; that alone does not make an IP address a
valid relying-party ID. These results test browser compatibility only: simulated
presence is not evidence of a human, and no Serfa answer is signed or stored.
The recommended MCP configuration and dashboard use a numeric loopback address.
The CLI client also accepts `localhost` and pins the address that proved it holds
the token. A browser WebAuthn flow on `localhost` still requires reviewing these
resolution guarantees and the threat model.
Physical Touch ID/Windows Hello, registration and recovery, assertion replay
protection, and the live SDK classifier relay are not validated by this probe.
