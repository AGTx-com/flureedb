# 19. A named logical wrapper rejects conforming literal values

Confirmed 4 December 2026 on stock Fluree DB v4.2.9 (`3b8d19e649a6`), over HTTP. **Fixed in `1dd8388`, with guards in `ac0e3ad` for unsupported literal constraints.** The original binary observations below are retained as before-fix evidence.

**Severity:** wrong refusals. A decimal or string satisfying a named `sh:or` wrapper is refused when a property reaches that wrapper through `sh:node`.

## Minimal example

```turtle
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
@prefix ex: <urn:example:> .

ex:Decimal a sh:NodeShape ; sh:datatype xsd:decimal .
ex:Text a sh:NodeShape ; sh:datatype xsd:string .
ex:DecimalOrText a sh:NodeShape ; sh:or ( ex:Decimal ex:Text ) .
ex:ValueShape a sh:NodeShape ; sh:targetClass ex:Thing ;
    sh:property [ sh:path ex:value ; sh:node ex:DecimalOrText ] .

ex:item a ex:Thing ; ex:value "20.0"^^xsd:decimal .
```

The decimal conforms to one alternative, so the write must pass. It is refused. A string is refused too. A boolean is correctly refused.

## Measured scope

Same-ledger shapes, generic reference/data IRIs, HTTP SPARQL updates; each variant starts in its own fresh ledger.

| Property constraint | Decimal | String | Boolean |
|---|---|---|---|
| `sh:node ex:DecimalOrText` (named logical wrapper) | **Rejects; wrong** | **Rejects; wrong** | Rejects |
| `sh:or ( ex:Decimal ex:Text )` directly on the property | Accepts | Accepts | Rejects |
| `sh:or ( [ sh:datatype xsd:decimal ] [ sh:datatype xsd:string ] )` directly on the property | Accepts | Accepts | Rejects |
| `sh:node ex:Decimal` (named datatype shape without wrapper) | Accepts | Rejects | Rejects |

The stock binary gives two wrong outcomes out of 12 cases. The failure is **not every named shape applied to a literal**, nor every `sh:or` listing named shapes. These passing controls narrow the earlier, broader description of the symptom.

## Cause

Source inspected at `main` `2c7d41d`:

- [`compile.rs`](../fluree-db-shacl/src/compile.rs), `build_nested_shape_inner`: the named logical wrapper has no inline value constraints and becomes a reference for runtime resolution.
- [`validate.rs`](../fluree-db-shacl/src/validate.rs), `check_value_against_nested_shape`: value constraints are evaluated inline when present. Otherwise only `FlakeValue::Ref` reaches `validate_nested_shape`, which resolves the referenced shape. A literal falls through to `Ok(false)` before resolving the wrapper.
- Direct named datatype members have inline value constraints and therefore pass through the first branch; this explains the controls.

[SHACL `sh:node`](https://www.w3.org/TR/shacl/#NodeConstraintComponent) requires conformance to the referenced shape. [SHACL `sh:or`](https://www.w3.org/TR/shacl/#OrConstraintComponent) accepts a value conforming to at least one alternative. A literal is a valid focus for datatype constraints; naming the logical wrapper does not change that.

## Fix and limits

`1dd8388` resolves the complete compiled node shape for literal focus values, preserving datatype and language through logical wrappers. Literal validation now honors deactivation, uses the existing recursion convention with a term-aware guard, and checks required property values as well as minimum counts.

[JSON-LD regression tests](../fluree-db-api/src/shacl_tests/bug19_regressions.rs) cover decimal/string acceptance, boolean rejection, wrapper chains, datatype controls, language tags, deactivation, recursion, `sh:not`, `sh:xone`, and mixed literal value/property constraints. The original wrapper regressions failed before the fix. The HTTP reproduction covers the original SPARQL-input cases.

Review found that the existing literal evaluator cannot execute SPARQL constraints or traverse paths that may reach nodes from a literal. These now produce explicit validation failures, including under `sh:not`, with the outer reporting severity and graph validation mode. Deactivated constraints are skipped. Plain forward predicates, forward-first sequences, all-forward alternatives and qualifying one-or-more paths are safely recognized as empty. Inverse and zero-length literal paths remain unsupported; this change does not implement them. The same explicit failure handling also applies to top-level literal targets; direct path-bearing nested shapes keep their pre-existing route. `ConstraintFailure` now carries a `ConstraintFailureKind` field, so source consumers constructing that public Rust struct must supply the kind.

For an older binary, placing `sh:or` directly on the property using named datatype members or inline datatype shapes still avoids this exact wrapper defect. Do not generalize that workaround to [bug 18](18-named-shape-qualified-counts.md).

Cross-ledger sources, indexing/restart transitions, incremental model edits and concurrency are outside this qualification.

## Reproduction and evidence

```bash
python3 -I known-issues/18-named-shape-qualified-counts/repro.py <fluree-binary> 19
```

The shared reproduction uses only Python 3's standard library and a temporary local in-memory server. Exit 1 means the expected refusals/acceptances differ; exit 2 means a harness/setup failure; exit 0 means all specified cases agree. Omitting `19` also runs bug 18.

- [Stock v4.2.9 combined results](18-named-shape-qualified-counts/results-stock-4.2.9.json).

The files include binary SHA-256 hashes and passing controls. These runs document existing failures; they do not qualify a fix or an application workflow.

## Fixed-build verification

See [the fixed-build HTTP results](18-named-shape-qualified-counts/results-fixed.json) for the exact binary SHA-256 and all 28 outcomes. The final build uses `CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 cargo build -p fluree-db-cli --no-default-features --features server,shacl` with Rust 1.97.0. All 28 HTTP cases pass. API and SHACL library unit suites with `fluree-db-api/shacl` enabled pass 1,043 tests, with one pre-existing ignored test. Scoped Clippy (`--lib --tests`, `-D warnings`), workspace formatting and an independent code review also pass.

Literal SHACL-SPARQL execution is subsequently extended by [25](25-literal-shacl-sparql-focus.md); malformed constraints still fail closed. Unsupported Core paths from literals remain separate.
