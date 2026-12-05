# 19. A named logical wrapper rejects conforming literal values

Confirmed 4 December 2026 on stock Fluree DB v4.2.9 (`3b8d19e649a6`), over HTTP. **Not fixed.** No engine changes are included.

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

## Proposed fix and workaround

Resolve the complete referenced shape for literal focus values as well as IRI/blank-node values, evaluating its logical and value constraints with the original datatype and language. The existing literal-focus validation machinery is relevant, but a fix must preserve recursion guards, shape deactivation and violation propagation. Test valid and invalid literals, named wrapper chains and applicable logical operators. No fix is implemented by this record.

For this exact example, place the `sh:or` directly on the property, using named datatype members or inline datatype shapes. Both forms were measured. Do not generalize that workaround to mixed value/property constraints: [bug 18](18-named-shape-qualified-counts.md) also affects inline mixed shapes.

Not measured here: year datatypes, language-tagged strings, other logical operators, indexing/restart transitions, incremental model edits, JSON-LD input or concurrency. Earlier exploratory state-dependent observations are not treated as a separate confirmed cause.

## Reproduction and evidence

```bash
python3 -I known-issues/18-named-shape-qualified-counts/repro.py <fluree-binary> 19
```

The shared reproduction uses only Python 3's standard library and a temporary local in-memory server. Exit 1 means the expected refusals/acceptances differ; exit 2 means a harness/setup failure; exit 0 means all specified cases agree. Omitting `19` also runs bug 18.

- [Stock v4.2.9 combined results](18-named-shape-qualified-counts/results-stock-4.2.9.json).

The files include binary SHA-256 hashes and passing controls. These runs document existing failures; they do not qualify a fix or an application workflow.
