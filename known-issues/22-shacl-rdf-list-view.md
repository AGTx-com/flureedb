# 22 — SHACL reads compact list members as property values

Confirmed on `main` at `f4de6c2`, before this fix. Fixed by this change; the regressions below pass.

For `ex:root ex:items (1 2)`, the RDF value of `ex:items` is one list head.
Previously Core counted two values, while a SPARQL constraint following
`ex:items/rdf:rest*/rdf:first` found no members. A negative second member could
therefore evade a SPARQL constraint, and a valid list could fail `sh:maxCount 1`.

SHACL now shares one validation-scoped RDF view between Core, target discovery,
and SPARQL. It reuses the existing list-view implementation, retaining order,
datatype and language. Compact storage and ordinary query member-value semantics
are unchanged. RDF exports already use the RDF view.

The graph read retains fuel tracking and an explicitly supplied cancellation
handle. Its large asynchronous read future is boxed to avoid multiplying inline
stack space through nested shapes. The nesting test uses the CLI worker's
8 MiB stack. An unoptimized 2 MiB embedding still overflows on the deep fixture;
that smaller stack budget is not qualified by this change. Transaction request cancellation wiring is
not added by this fix; cancellation tests exercise the explicit validation API.

Regression coverage: `fluree-db-api/src/shacl_tests/rdf_list_paths.rs`, including
single-head cardinality, both list members, nested named shapes, virtual targets,
rejected-write rollback, fuel and explicit cancellation. Disk/index/restart and
historical traversal coverage is in `tests/it_nested_compound_paths.rs`.

Run:

```sh
cargo test -p fluree-db-api --features shacl --lib rdf_list_paths
cargo test -p fluree-db-api --features shacl --test grp_query_sparql it_nested_compound_paths
```

The initial three list/SHACL regressions failed before the changes. See also
[24](24-shacl-dependent-targets.md) for staged target and graph-dependency handling.
The semantic reference is [SHACL's RDF data model and value nodes](https://www.w3.org/TR/shacl/).
