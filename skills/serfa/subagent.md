# Asking from a subagent

Your final reply goes to your caller, not to the person, and a background command stops with it. Follow the steps of [SKILL.md](SKILL.md), with these changes. The caller's part is at the end.

## Show the form (step 4)

The person does not read your conversation: open the page in their browser, and leave the link to the final line below. If you cannot open it where they read, hand the wait back at once, without a cycle, even when the form is in their inbox: you cannot tell that they look there, and your caller can show them the link.

## Wait (step 5)

Wait in the foreground: run the command of step 5 as an ordinary shell call, with a timeout above S, and run it again in the same turn for each cycle. Wait for as long as your caller said, 30 minutes if they gave no limit, all forms included. Cycle C is your last when (C + 1) × S exceeds that limit in seconds: cycle 3 for 30 minutes with S = 580. A smaller S uses a short limit better: 280 for 15 minutes. The cycle that an invalid answer adds may go past the limit. Then hand the wait back, even with the form open and no answer.

Only your caller can ask the person something. Hand the wait back at once, before your limit, when an invalid answer is still unclear after its extra cycle, or when an authorization must be pasted in the chat, and say in your reply what to ask for.

## Close (end of the task)

Whoever applies the answer closes the form. If you applied it, close the form and delete its position file. If you hand the answer or the wait back, do neither, and leave the position as it is: the form, its position file and the wait are now your caller's.

## The final line

Always finish your reply with this line, even when nothing is left to wait for, so your caller goes on without reading the form again:

```json
{"form": "<id>", "page": "<url>", "state": "<state>", "read": <N>, "position": <handled>, "next_cycle": <C>, "interval_seconds": <S>, "answers": []}
```

- `form`: the last one, if you replaced another; every other field is about it.
- `page`: the whole link of step 3, key included. Only your caller reads this line; the position file still holds no key.
- `state`, how your wait ended: `answer` (you applied it or hand it back, even if you then closed the form), `silence`, `unseen` (you could not open the page), `closed` (add the `closure`) or `failed` (add the message).
- `read`: how many answers you read. `answers` holds each of them, as serfa printed it.
- `position`: how many you acted on yourself. Equal to `read` with `answer`, nothing is left to do.
- `next_cycle`: the C of the next watch: 1 if no cycle ran, the same C if the last one ended with an answer, one more if it ended in silence.
- `interval_seconds`: your S, even if no cycle ran.

## For the caller

Unless `position` equals `read` with `answer`, the form is yours. Show its page if the state is `unseen`, and handle the answers after `position` as in step 6. To watch it again, start from N = `read` and C = `next_cycle`, with the same S if your tool allows it.
