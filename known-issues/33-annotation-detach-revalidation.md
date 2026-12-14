# 33 — `sh:targetSubjectsOf rdf:reifies` selects no reifiers

Confirmed on `main` at `f41fd2c` with the engine tests below. Fixed by `97ae246`.

**Effect.** A shape targeting the subjects of `rdf:reifies` selects no
reifiers. A write can insert an annotation without its required type or
remove that type later while the annotation remains attached. Consider
this shape and an annotated edge in a graph with SHACL enabled in reject mode.

```turtle
# Shape
ex:Shape a sh:NodeShape ;
    sh:targetSubjectsOf rdf:reifies ;
    sh:class ex:MembershipTerms .

# Data
ex:alice ex:memberOf ex:workspace .
ex:membership rdf:reifies <<( ex:alice ex:memberOf ex:workspace )>> ;
    a ex:MembershipTerms ;
    ex:note "kept" .
```

Insert the data without `ex:membership a ex:MembershipTerms`, or insert
it as shown and then delete just that type. The note keeps the annotation
attached in both cases. Both writes commit despite the class constraint.

**Measured scope.** Six named-graph tests failed before the fix and pass
after it. On `f41fd2c`, the Core shape above accepted a new untyped reifier
and allowed removal of the type from a previously valid reifier. A SPARQL
constraint checking the same type also allowed its removal during whole-graph
target discovery. The fix rejects all three writes. Replacing the note while
keeping the type succeeded on both builds, as did writing the same subject
without a type in another graph where it reifies nothing.

The other three writes already failed on this revision. [Bug 24](24-shacl-dependent-targets.md)
makes SPARQL constraints rediscover targets across the graph. A shape
requiring an annotation on each `ex:memberOf` edge caught both an explicit
JSON-LD detach and removal of the last body property. A shape on the
edge's object caught removal of a required role with the note still present.
All three returned only `SHACL validation failed outside the transaction focus`.
They now give the shape's own message.

**Cause.** In `fluree-db-shacl/src/validate.rs`, both the per-node applicability
check and whole-graph discovery looked for stored `rdf:reifies` facts.
Fluree represents this predicate through an attachment bundle. In
`fluree-db-transact/src/stage.rs`, the transaction focus included staged
subjects and asserted reference objects. Detaching retracts the bundle,
and an edit to the body alone need not stage either endpoint. Reconstructing
focus from those facts alone hid the edited edge's results.

**Standards and documentation.** [SHACL §2.1.3.4](https://www.w3.org/TR/shacl/#targetSubjectsOf)
selects the subjects of triples with the target predicate in the data graph.
[RDF 1.2 Concepts §1.5](https://www.w3.org/TR/rdf12-concepts/)
identifies the subject of a reifying triple as the reifier. Fluree's
[SHACL guide](../docs/guides/cookbook-shacl.md#predicate-target-shapes)
describes transaction-time predicate targeting. Its
[edge annotation guide](../docs/concepts/edge-annotations.md) documents
the JSON-LD detach that leaves the edge asserted. Neither prescribes a
special validation rule for annotation edits.

**Fix.** Both subject-target checks use the graph's stored
`f:reifiesSubject` component for `rdf:reifies`. Staging includes the old
endpoints of edited annotations and the reference endpoints in changed
attachment facts. Assertions cover new endpoints. Ordinary retractions
still do not pull their objects into focus. Both constraint errors and
violations use that graph-local focus. Results found only through
dependencies stay generic. No switch is required.

**Workaround.** On the affected revision, target subjects of the base
predicate and check for a typed annotation in a SPARQL constraint if every
edge requires one. Otherwise check the type of each new or edited reifier
before submitting the write, including edits that leave other metadata behind.

**History.** First fixed on the unpublished `full-patch` branch as feature 2.
Moved to `main` on 14 December 2026.

**Reproduction.** Run the cases in `fluree-db-api/tests/it_edge_annotations.rs`
with just the test change on `f41fd2c`, then with the fix.

```sh
cargo test -p fluree-db-api --features shacl --test grp_misc it_edge_annotations::shacl_annotations
```
