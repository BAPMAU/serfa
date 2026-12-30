# When an action needs an authorization in the chat

Some hosts ask for an authorization in the conversation before an external action (publish, send, delete), even when the person has just chosen it on a form. A form can then give them the text to paste. A form that asks for a preference needs none of this, nor does an action that the conversation already authorizes.

1. **In the schema**, set `x-serfa-action` to the concrete action and its target, for example `Publish the selected review comments on example/project PR 42`. Put stable item ids and the exact proposed contents in the form. Both example pages show the action before the person sends.
2. **After a valid answer**, the page stays in place and offers a copy control: its text holds the action, the form id, the answer and the comment.
3. **The person** reviews that text and pastes it, only if the host asks for it and the answer chooses the action. Never paste it for them, relax a permission rule, or claim that the host will accept it.

The answer stays data: the page neither authorizes a tool nor proves who answered. See the [decision workflow notes](https://github.com/BAPMAU/serfa/blob/main/docs/decision-workflow.md).
