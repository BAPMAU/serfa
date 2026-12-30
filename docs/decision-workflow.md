# Decision workflow: discovery, resume and authorization

## Find the skill before diagnosing the server

A skill catalog can retain a path that no longer exists: the agent then has no
Serfa instructions, while Serfa runs and its skill is installed. This is a
discovery failure, not evidence that Serfa is stopped.

To tell them apart without changing a configuration:

1. Check whether the Serfa `SKILL.md` path advertised by the host is readable.
2. Check the installed skill: `$(brew --prefix)/opt/serfa/share/serfa/skills/serfa/SKILL.md`
   on macOS with Homebrew, `~/.local/share/serfa/skills/serfa/SKILL.md` on Linux.
3. Compare the host's skill link with the installed path. See the README's
   agent skill installation instructions for Claude Code and Codex.
4. Run `serfa list > /dev/null`; interpret the exit code using the skill. In a
   sandbox that refuses loopback access, a failure does not mean that the server
   is stopped: only a check with network access can tell.
5. Start a fresh host session after fixing discovery. A loaded catalog may not
   update when its symlink changes.

Never print the token to diagnose discovery.

## When a resumed session asks again

The form and its answers are still in Serfa. Keep the form ID in the handoff of
the session. On resume, read the form with `serfa show <id> --json` before
asking again, and reuse its page instead of creating a duplicate.

## Copy an authorization when the host needs one

A Serfa form is always answered on its hosted page. The copy control is
only for a separate action authorization after that answer has been saved.

For forms selecting external actions, the optional schema annotation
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

Show the exact proposed comments with those IDs in the form page. The
annotation is displayed before submission. After the server confirms a valid
answer, both shipped templates offer a copy control containing the action,
form ID and submitted JSON, including the comment. The user reviews and
pastes it into chat only when needed. Ordinary preference forms omit the
annotation. Invalid or failed submissions do not produce authorization text.
Nothing is sent to chat automatically; copying does not execute the action.

Claude Code's [permission documentation](https://code.claude.com/docs/en/permission-modes#approvals-you-state-in-conversation)
requires the user's approval to identify the action and relevant specifics.
The paste is a convenience, not a promise that a host accepts every action.
Existing chat authorization should not be requested again.

The saved answer proves nothing about who gave it: its
[provenance](contract-v4.md#answer-provenance-17) names the credential used.
[Issue 10](https://github.com/BAPMAU/serfa/issues/10) holds the research on an
answer that a host could take as an authorization.
