# 23 — Nested repetition inside a compound property path is unsupported

Confirmed on `main` at `f4de6c2`. This is a query-language compatibility gap,
not an application model restriction. Fixed by this change; the regressions below pass.

Simple `(ex:a/ex:b)+` already worked. `(ex:children/rdf:rest*/rdf:first)*` and
`((ex:all|ex:any)/rdf:rest*/rdf:first)+` failed lowering because an inner
repetition was treated as though it must be a predicate IRI.

Both SPARQL and JSON-LD path lowering now resolve such repeated units into a
shared finite-state representation. The traversal tracks `(node, state)` pairs,
preserving nested repetition, sequence, alternation, inverse traversal and
nullable units without expanding to a fixed maximum nesting depth. Existing
simple/composite paths retain their specialized execution routes.

The general traversal checks cancellation, memory and visited-state bounds and
uses the existing policy-aware edge reader. An unbound general path can scan the
active graph to enumerate possible starts; bound endpoints avoid that work.

Limits retained: transitive IR endpoints are references; nonzero traversal into
literal values remains unsupported, and a literal constant at a transitive path
endpoint still produces the documented error. Nullable-unit literal identity is
covered through variable bindings. Negated property sets inside a repeated
compound unit are not implemented here. Ordinary compact-list query semantics
are unchanged; RDF-cell query tests use the RDF-view option or explicit cells.

The three initial path regressions failed before the change. Coverage includes
depth five, cycles, diamond deduplication, backward and unbound evaluation,
inverse repetition inside sequences, optional and nullable units, graph isolation,
disk indexing, restart and historical reads. Run:

```sh
cargo test -p fluree-db-api --features shacl --test grp_query_sparql it_nested_compound_paths
```

Reference: [SPARQL 1.1 property-path evaluation](https://www.w3.org/TR/sparql11-query/#propertypaths).
