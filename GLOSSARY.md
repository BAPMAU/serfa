# Serfa

Serfa lets an agent or a script ask a person for a decision in a browser, and
read it back as JSON. These are the words its screens, commands and documents
use.

## Language

**Form** (French: *formulaire*):
The whole page a person fills in and submits at once, even when it asks a
single question. One id, one JSON Schema.
_Avoid_: question, for the page

**Question** (French: *question*):
One choice or entry in a form.
_Avoid_: field, which stays the word for a member of a JSON object

**Answer** (French: *réponse*):
What one submission of a form sends, for all its questions. A form can receive
several; the latest one counts unless the form says otherwise.
_Avoid_: response

## In the HTTP API

Routes, JSON keys and error codes call a form `question`: `/questions/{id}`,
`question_closed`, `question_key`.
