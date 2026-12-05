# 18. A nested shape's value constraints suppress its property checks

Confirmed 4 December 2026 on stock Fluree DB v4.2.9 (`3b8d19e649a6`), over HTTP. **Fixed in `BUG18_FIX_COMMIT`.** The original binary observations below are retained as before-fix evidence.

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

## Fix and limits

`BUG18_FIX_COMMIT` routes IRI/blank-node values through complete node-shape validation before considering the nested value-only copy. Named and anonymous node shapes preserve their property and logical constraints, deactivation and severity. Path-bearing inline shapes retain their existing evaluation.

[JSON-LD regression tests](../fluree-db-api/src/shacl_tests/bug18_regressions.rs) cover qualified minimum and maximum counts for named and inline mixed shapes, with valid and invalid controls. All four tests failed before the fix. Existing SHACL tests cover qualified disjointness, recursive references and severity handling; the shared HTTP reproduction supplies the SPARQL-input coverage.

The measured property-only variants avoid the original defect, but dropping a required node-kind constraint is not an equivalent general workaround. Inlining the mixed shape did **not** fix it on the stock binary.

This fixes the engine defect. Cross-ledger shape sources, indexing/restart transitions and concurrency are outside this qualification.

## Reproduction and evidence

```bash
python3 -I known-issues/18-named-shape-qualified-counts/repro.py <fluree-binary> 18
```

Python 3 standard library only. The script starts a temporary loopback HTTP server in memory, creates isolated ledgers, checks semantic expectations and shuts the server down. Exit 1 means mismatches reproduced; exit 2 is a harness/setup error; exit 0 means all specified cases match expectations. `19` selects [bug 19](19-named-logical-shapes-on-literals.md); omitting the selection runs both.

Saved combined-run results include full binary hashes and all 28 cases:

- [Stock v4.2.9](18-named-shape-qualified-counts/results-stock-4.2.9.json).

The stock combined run has four bug-18 mismatches and two bug-19 mismatches. These are expected failures documenting unfixed defects, not passing engine tests. No application data or private source documents are included.

## Fixed-build verification

See [the fixed-build HTTP results](18-named-shape-qualified-counts/results-fixed.json) for the exact binary SHA-256 and all 28 outcomes. The final build uses `CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 cargo build -p fluree-db-cli --no-default-features --features server,shacl` with Rust 1.97.0. All 28 HTTP cases pass. API and SHACL library unit suites with `fluree-db-api/shacl` enabled pass 1,043 tests, with one pre-existing ignored test. Scoped Clippy (`--lib --tests`, `-D warnings`), workspace formatting and an independent code review also pass.
