# Serfa contract v10 — A field can have any name

[Contract v9](contract-v9.md) still applies, and through it contracts v8, v7, v6,
v5, v4 and v3. V10 changes how Serfa reads a [schema](#schemas): the name of a
field is never taken for a keyword, and a reference leads where JSON Schema says.
It adds no route and no error code.

## Schemas

This section replaces what [contract v3](contract-v3.md#schemas-11) says of
references and of what counts in the cost of a schema. The limit does not change:
100,000 subschemas.

| Schema | v9 | v10 |
|---|---|---|
| With a field, or a definition, named `$ref` or `$dynamicRef` | `422 schema_invalid`, “too costly to check” | Accepted: it is a name |
| With a `$ref` in the value of a key in `x-` | Read as a reference, and refused if it named nothing | Accepted: the value belongs to the agent |
| With an `$id` in a subschema, which its references are read from | Often refused with “names nothing in the schema”, though the target was there | Accepted |
| With a reference to nothing that no other part of the schema leads to, when v9 looked it up in the wrong place, or took it for data under a name such as `default` | Accepted | `422 schema_invalid`, “names nothing in the schema” |
| With any other reference to nothing | “names nothing in the schema” | The same |

- **Names.** The keys under `properties`, `patternProperties`, `$defs`,
  `definitions`, `dependentSchemas`, `dependentRequired` and `dependencies` are
  names, whatever they spell.
- **References.** A subschema with an `$id` is a scope of its own: `#/$defs/a` and
  `#a` are looked up in it, and a relative `$id` or `$ref` is resolved against the
  `$id` around it. Nothing is read from a file or from the network, as before.
- **Cost.** It is an estimate of the work of the validator, and counts subschemas
  that v9 left out. What `const`, `enum`, `default` and `examples` hold is data, and
  so is what a keyword unknown to the draft of the schema holds. When the target of
  a `$dynamicRef` or a `$recursiveRef` depends on the way taken, the costliest one
  counts.

### Forms that already exist

Serfa does not check stored schemas again when it starts, and `serfa restore`
takes them. Each new answer is checked by the rules above:

- A form whose schema was refused by mistake could not be created: create it again.
- A form whose schema has a reference to nothing, refused in a new form, stays as it
  is: its new answers are validated as before, since the validator never comes to
  that reference.
- A form whose schema passes the limit, now that more of it counts, stays open and
  keeps its answers. Its new answers are stored with `valid: false` and the error
  “not checked: too costly to check”. To get a verdict again, create a form with a
  simpler schema that [supersedes it](contract-v5.md).
- An answer already stored keeps its verdict.

## Threat model

| Surface | Protection | Test |
|---|---|---|
| Schema that takes long to check, for each answer | An estimate of its cost has a limit, checked before the schema is compiled. The name of a field does not change it. | `a_name_is_never_a_keyword`, `a_reference_is_read_from_its_own_id`, `a_dynamic_reference_counts_the_costliest_target`, `only_an_embedded_meta_schema_has_a_fixed_cost` |

## Decisions (30 December 2026)

| Topic | Selection | Alternatives considered |
|---|---|---|
| Who resolves a reference | The validator's own library | Serfa's own reading: it differed from the validator on an `$id` in a subschema, so it refused good schemas and could count the wrong target. |
| A form that exists, with a reference to nothing that no other part leads to | Restored, answers validated | Refusing it as in a new form: it worked, and one such form would stop a whole restore. |
| A form past the limit now that more of it counts | Answers kept, “not checked” | Closing the form, or refusing the answer: what the person wrote would be lost. |
