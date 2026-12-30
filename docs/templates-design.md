# Serfa · Choose and customize an HTML page

The **JSON schema** defines the expected answer. The **HTML page** presents the decision and collects the answer. The [two example pages of Serfa](../skills/serfa/SKILL.md) embed their script and their CSS. You can copy and adapt them.

The interface of Serfa, with its buttons and messages, is in English. Write what goes into your form, such as its title, questions and choices, in the language of the conversation.

## From the link to the decision

1. **Create the form.** With the local server running and the ID `q1` free, pair the [release notes schema](../examples/quickstart/schema.json) with the generic page, from the root of the repository.

   ```sh
   serfa ask q1 --schema examples/quickstart/schema.json --page skills/serfa/page.html
   ```

2. **Open the page** with the private link printed after `page:`. [Serfa](../server/src/http.rs) exchanges the key for a cookie and reloads the page without the key. The script reads `q1` in the URL and loads the form with `GET /forms/q1`.
3. **Choose “Thursday”, then “Send”.** The page sends `{"answer":{"day":"Thursday"},"comment":""}` to `POST /forms/q1/answers`, shows the result, and refreshes [the history](../examples/quickstart/form.png). In a browser where the dashboard has been opened, it returns to the dashboard instead.
4. **Read the answer** with `serfa show q1 --json`, or follow the answers with [`serfa watch q1 --json`](cli.md). Before you continue, check that the last answer is valid and contains `answer.day`. The [server](../core/src/lib.rs) keeps the answers that do not match the schema, with `valid: false` and their errors. A comment alone can be valid.

The [dashboard](dashboard.md) opens on **To answer**. This tab holds the forms without an answer, or whose last answer does not match the schema. The others are in **Answered**. The list reloads when you come back to it.

## Where to customize

| Need | Starting point | What you can change |
| --- | --- | --- |
| Collect a value | [page.html](../skills/serfa/page.html) | In the schema, `title` and `description` give the labels and the help texts. The `field()` function shows the values of `enum` as radio buttons. Nested arrays and objects are typed as raw JSON. |
| Explain a tradeoff | [briefing.html](../skills/serfa/briefing.html) and [briefing.json](../skills/serfa/briefing.json) | Adapt the cards and the ranking in `<main>`. Match each `data-key` to a property of the schema. With `data-show-if="archi=queue"`, the storage question appears only if the person chooses a queue. The script leaves out the hidden sections and puts the remarks in `comment`. |
| Show a result | [announcement.html](../examples/quickstart/announcement.html) | `serfa publish` serves a standalone page with the listed assets, without a form or built-in collection. |

**Design.** In the CSS of each example page, change `--accent` for the actions and `--line` for the borders, under `:root`. The briefing keeps a local draft and follows the theme of the system. The [dashboard](../server/src/dashboard.html) defines its own light and dark palettes.

**Limits.** Each form takes one HTML file of 1 MiB at most, which `serfa upload <id> <page.html>` replaces. A change of schema needs a new ID.
