# 18. A nested shape's value constraints suppress its property checks

Confirmed 4 December 2026 on stock Fluree DB v4.2.9 (`3b8d19e649a6`), over HTTP. **Not fixed.** This record adds no engine change and makes no claim about an untested newer binary.

**Severity:** wrong acceptance and wrong refusal. A qualified minimum can accept data with too few qualifying values; a qualified maximum can reject data with the right number. The initial symptom was a named qualifying shape, but an inline shape combining the same constraints fails too.

## Minimal example

```turtle
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <urn:example:> .

ex:RoleShape a sh:NodeShape ; sh:nodeKind sh:IRI ;
    sh:property [ sh:path ex:inScheme ; sh:hasValue ex:roles ] .
ex:MaxShape a sh:NodeShape ; sh:targetClass ex:MaxOne ;
    sh:property [ sh:path ex:kind ; sh:qualifiedMaxCount 1 ;
                  sh:qualifiedValueShape ex:RoleShape ] .

ex:unit ex:inScheme ex:roles .
ex:fixed ex:inScheme ex:types .
ex:item a ex:MaxOne ; ex:kind ex:unit, ex:fixed .
```

The data has one qualifying role, so a maximum of one must pass. Both values are IRIs, but only `ex:unit` satisfies the property check. Fluree counts both and refuses the write. Changing the constraint to a minimum of two reverses the error: the same data must fail, but commits.

## Measured scope

Shapes are in a separate graph of the **same ledger**; the reference facts and tested data are in the default graph. No cross-ledger source, additional-data graph, application vocabulary or condition-tree rewrite is involved.

| Qualifying shape | Maximum 1, one role + one non-role | Minimum 2, one role + one non-role |
|---|---|---|
| Named: `sh:nodeKind sh:IRI` plus property check | **Rejects; wrong** | **Accepts; wrong** |
| Named: property check alone | Accepts | Rejects |
| Inline: property check alone | Accepts | Rejects |
| Inline: `sh:nodeKind sh:IRI` plus property check | **Rejects; wrong** | **Accepts; wrong** |

For every variant, the two-roles controls correctly fail the maximum and pass the minimum. The stock binary gives four wrong outcomes out of 16 cases. The narrower property-only control shows that named qualifying shapes do not universally fail.

## Cause

Source inspected at `main` `2c7d41d`:

- [`compile.rs`](../fluree-db-shacl/src/compile.rs), `build_nested_shape_inner`: a shape with a value constraint such as `sh:nodeKind` has an entry in the property-shape map. With no `sh:path`, this branch builds a nested shape containing its value constraints, without the node shape's `sh:property` checks.
- [`validate.rs`](../fluree-db-shacl/src/validate.rs), `check_value_against_nested_shape`: after evaluating a nonempty `value_constraints` collection, it returns success without resolving the complete referenced shape. Qualified counts count this incomplete verdict.

The compiler's comment describes anonymous shapes, but the map-based branch also handles the named mixed shape in the reproduction. Merely resolving named shapes would not address the measured inline variant.

Under [SHACL qualified value shapes](https://www.w3.org/TR/shacl/#QualifiedValueShapeConstraintComponent), the bounds apply to values conforming to the qualifying shape, including its property constraints. Satisfying `sh:nodeKind` alone is insufficient.

## Proposed fix and limits

Preserve and evaluate the complete nested shape: value, property and logical constraints must all contribute. Resolve named references through the complete compiled shape and preserve equivalent constraints for anonymous nested shapes. Keep recursion/deactivation/severity behavior intact. Add min/max regressions for mixed constraints in named and inline forms, including invalid data that currently commits. These are requirements for a fix, not implemented behavior.

The measured property-only variants avoid this defect, but dropping a required node-kind constraint is not an equivalent general workaround. Inlining the mixed shape does **not** fix it.

Not measured here: qualified disjointness, cyclic references, SPARQL constraints, other logical operators, indexing/restart transitions, JSON-LD input, or concurrency. Related nested-shape code is shared; those surfaces need testing before claiming a complete fix.

## Reproduction and evidence

```bash
python3 -I known-issues/18-named-shape-qualified-counts/repro.py <fluree-binary> 18
```

Python 3 standard library only. The script starts a temporary loopback HTTP server in memory, creates isolated ledgers, checks semantic expectations and shuts the server down. Exit 1 means mismatches reproduced; exit 2 is a harness/setup error; exit 0 means all specified cases match expectations. `19` selects [bug 19](19-named-logical-shapes-on-literals.md); omitting the selection runs both.

Saved combined-run results include full binary hashes and all 28 cases:

- [Stock v4.2.9](18-named-shape-qualified-counts/results-stock-4.2.9.json).

The stock combined run has four bug-18 mismatches and two bug-19 mismatches. These are expected failures documenting unfixed defects, not passing engine tests. No application data or private source documents are included.
