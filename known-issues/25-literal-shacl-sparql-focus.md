# 25 — SHACL-SPARQL refuses a literal focus

Confirmed on `main` at `f4de6c2`, while qualifying unchanged validation rules.
Fixed by this change; the regressions below pass.

A named shape can apply to a literal through `sh:node`, logical constraints or
an explicit literal target. A string lookup constraint such as
`SELECT $this WHERE { FILTER NOT EXISTS { ?entry ex:notation $this } }`
was refused before execution because SPARQL pre-binding accepted only node IDs.
The failure was closed, but prevented conforming values from being admitted.

The fix pre-binds an RDF term, preserving datatype and language, and reports the
literal focus/value through the existing report machinery. `$PATH` stays an IRI.
Malformed queries and unsupported Core literal paths continue to fail closed,
including under negation; warning severity remains governed by the outer shape.

Regression coverage is in `fluree-db-api/src/shacl_tests/literal_sparql.rs`.
This extends the explicit limitation retained by [19](19-named-logical-shapes-on-literals.md).

The two initial literal lookup/metadata tests fail before the extension.
`ConstraintFailure` now exposes the outer `focus_node` for transaction report
redaction; Rust source consumers constructing this struct must supply that field.
