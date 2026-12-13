# 12. A GRAPH block drops a variable the row before it left unbound

Found on 26 November 2026 while fixing bug 11 (`b13dc10`). Confirmed the same day on the stock v4.2.9 release (`3b8d19e649a6`), on the fork's full-patch build and on a build of `b13dc10`, which does not change it. **Fixed by `b3a30bf`.** Not reported to Fluree.

**Severity:** wrong answers. A solution loses a binding it should have. A policy that reads the dropped variable after the block sees it unbound (see [Who is affected](#who-is-affected)).

**Cause in brief.** A `GRAPH` block runs once per incoming row and joins its own solutions to that row. When the row already has a column for one of the block's variables, Fluree copies the row's value into the result, even when that value is unbound and the block bound the variable. SPARQL's join keeps the block's value: an unbound variable is compatible with any value.

## What goes wrong

The row reaching the `GRAPH` block leaves `?reader` unbound, and the block binds `?reader` itself:

```sparql
SELECT ?reader ?person WHERE {
  OPTIONAL { <urn:x:a> <urn:x:none> ?reader }
  GRAPH <urn:g:shared> { ?reader <urn:x:person> ?person }
}
```

SPARQL answers `(u:1, p:1)` and `(u:2, p:2)`. Fluree returns `p:1` and `p:2` with no `?reader`.

Two ways the row gets there:
- an OPTIONAL that found nothing, written before the block and sharing the variable (its left-join barrier keeps the block after it);
- a BIND whose expression errors, so the variable is unbound on that row: `VALUES ?v { "x" } BIND(IRI(?v + 1) AS ?reader)`, with the block planned after the BIND.

## Original scope, measured

Each case ran on the three builds above, before and after `fluree reindex`. All builds gave identical results. Full output: [stock](12-graph-drops-unbound-variable/results-stock-4.2.9.txt), [full-patch build](12-graph-drops-unbound-variable/results-patched-4.2.9.txt), [`b13dc10`](12-graph-drops-unbound-variable/results-b13dc10.txt). The reworked bug 11 fix, `738a4cc`, also leaves it unchanged: [`738a4cc`](12-graph-drops-unbound-variable/results-738a4cc.txt).

| Case | Expected | Got |
|---|---|---|
| OPTIONAL found nothing, then `GRAPH <iri>` | u:1 p:1; u:2 p:2 | - p:1; - p:2 |
| BIND errors, then `GRAPH <iri>` | u:1 p:1; u:2 p:2 | - p:1; - p:2 |
| BIND errors, then `GRAPH ?g` | u:1 p:1; u:2 p:2 | - p:1; - p:2 |
| BIND errors, then a UNION with a `GRAPH` branch | u:1 p:1; u:2 p:2 | - p:1; - p:2 |

**Controls, all correct:**
- the same rows followed by a default-graph triple that binds `?reader`, after the OPTIONAL and after the erroring BIND;
- a BIND that binds `?reader`, then the `GRAPH <iri>` block.

A VALUES column that is all `UNDEF` did not trigger it in a probe, probably because the planner drops such a column before planning (`drop_undef_values_columns`); not traced.

**Not run in the original probe:** JSON-LD and Cypher spellings; a partly-`UNDEF` VALUES column; R2RML graph sources, which take the batched path. The regression tests below add JSON-LD and partly-`UNDEF` coverage. Cypher syntax and live R2RML sources remain untested here.

## Cause before the fix

In `GraphOperator::next_streamed` (`fluree-db-query/src/graph.rs`, the per-row arm around line 679 on `main`), each output column that belongs to the parent schema is filled by copying the parent row's binding into every inner solution:

```rust
Ok(if i < parent_len {
    // Copy the parent binding into every row.
    vec![parent_row[i].clone(); kept.len()]
```

The inner subplan was seeded with the parent row, so when the parent's value is bound, the inner value equals it and the copy is harmless. When the parent's value is unbound, the inner scan runs with the variable free and binds it, and the copy overwrites that binding with the parent's unbound value. Native graphs always take this per-row arm. The batched arm, used only for R2RML graph sources, was not traced in the original investigation; its later source review is recorded below.

## What the standards say

SPARQL 1.1 section 18.5 defines Join by merging compatible solutions. A solution that leaves a variable unbound is compatible with one that binds it, and the merged solution takes the bound value. Fluree's OPTIONAL merge already follows this (`fluree-db-api/tests/it_optional_after_union.rs`).

## Fix

The working-tree fix changes the per-row arm of `GraphOperator::next_streamed`: a parent `Binding::Unbound` now takes the inner batch's column, when present, for each retained solution. The inner value leaves through `ScopeCrossing::leave_column`, preserving the existing materialization/provenance boundary. A bound parent, a `Poisoned` parent, and a parent column absent from the inner batch keep the parent value. This is a generic query-engine change with no configuration switch.

`Poisoned` is deliberately not treated as `Unbound`: the merge preserves it, and the seeded triple join's existing `has_poisoned_binding` check prevents it from matching. No Cypher null semantics were changed.

### Regression coverage

`fluree-db-api/tests/it_graph_unbound.rs` tests all four original failing cases, both default-graph controls, a bound-parent control, and partly-`UNDEF` VALUES. Each case runs in SPARQL and JSON-LD, before and after indexing; the indexed lane asserts that an installed binary store exists. Exact row multisets check both recovered bindings and multiplicity.

Before the fix, the four reported cases and partly-`UNDEF` failed on all four language/storage combinations (20 failing comparisons); the three controls passed (12 comparisons). The query-unit test `graph::tests::streamed_graph_fills_only_unbound_parent_columns` also failed before the fix. It checks two inner solutions, a bound parent, a poisoned parent, and a column absent from the inner schema.

Validation after the fix (offline, shared target, debug info and incremental compilation disabled):

- `cargo test -p fluree-db-api --test it_graph_unbound`: 8 passed (32 language/storage comparisons).
- `cargo test -p fluree-db-query --lib`: 1,914 passed, 2 ignored performance tests.
- `cargo test -p fluree-db-api --lib`: 866 passed, 1 ignored performance test.
- `cargo clippy -p fluree-db-query -p fluree-db-api --all-targets --no-deps -- -D warnings`: passed.
- `cargo fmt --all -- --check` and `git diff --check`: passed.

These are the crate library suites plus the focused integration target, not the full API integration suite or workspace suite.

### Related operator audit and remaining scope

| Path | Finding | Disposition |
|---|---|---|
| GRAPH per-row | Unconditionally copied parent cells over inner solutions. | Fixed here. |
| GRAPH batched / R2RML | Seeds the entire parent batch; `next_streamed` projects the inner output through `leave_batch`. It does not overwrite inner cells with saved parent values. | No equivalent copy found; live R2RML and cross-scope decoding were not exercised by this regression. |
| Local SERVICE, `execute_against_ledger` | Copies every parent cell, then appends only new variables. An inner binding for an existing unbound column is discarded. | Same copy remains; recorded here for a separate SERVICE fix and endpoint/provenance tests. |
| Remote SERVICE, `execute_remote` | Likewise copies parent cells before appending remote-only variables. | Same copy remains; remote join compatibility also needs its own tests. Not changed here. |
| Default graph-source fallback, `run_inner_and_merge` | Copies parent cells and appends only newly introduced columns. | Same copy remains on this fallback; recorded for a separate graph-source regression. The direct/default-graph controls above do not cover this path. |
| Subquery, `merge_row` | Already fills parent columns from selected inner values when absent. | No unbound-copy defect. Its existing treatment of `Poisoned` as fillable is broader than GRAPH's; recorded as a separate null-semantics follow-up, not changed here. |
| EXISTS / NOT EXISTS | Tests inner row existence and filters the original rows; inner bindings do not escape by definition. | Copying parent output is correct. Nested GRAPH uses the fix above. |
| UNION | Normalizes the seeded branch output, without restoring saved parent cells. | No equivalent overwrite found. |
| OPTIONAL and membership join | OPTIONAL already fills unbound shared variables; the membership join fallback prefers inner values. | No equivalent overwrite found. |

## Workaround on an unfixed build

Make the variable bound on every row before the block, for example `BIND(COALESCE(?keyAccount, $identity) AS ?reader)`; or bind a fresh variable inside the block and test compatibility yourself: `GRAPH <g> { ?r <urn:x:person> ?person } FILTER(!BOUND(?reader) || ?r = ?reader)`. The second form was not run.

## Who is affected

A query or policy condition in which a `GRAPH <iri>` or `GRAPH ?g` block binds a variable that an earlier `OPTIONAL` (written before the block and sharing the variable) or an erroring `BIND` can leave unbound, and that reads the variable afterwards, in the projection or in a later pattern or `FILTER`. Not affected: a `GRAPH` block whose variables are bound on every incoming row (for example by `COALESCE` with a constant or `$identity` fallback), and default-graph triples.

## History

- **13 December 2026:** fixed the per-row GRAPH merge by `b3a30bf`, with regression coverage for both query languages and both storage states. Related SERVICE/default-source copies and the subquery null-semantics difference are explicitly recorded above; they are not included in this fix.

- **26 November 2026:** found while writing bug 11's first fix (`b13dc10`), whose hold could route a plan through this path. Confirmed the same day on stock, on the full-patch build and on `b13dc10`. Recorded as `21ba453` on `fix/bug-11-bind-order` and as `562a685` on `main`; the run on `738a4cc` and the completed record added in `a82e1bb`. Not fixed.

## Related

[Bug 11](11-lookup-before-bind.md)'s fix (`5b5f18d` on `main`, first written as `b13dc10`) avoids sending new plans through this path: a lookup with a `GRAPH` block waits for its `BIND` only when every pattern that could run before it binds its variables on every row.

## Reproduction

[`query_repro.py`](12-graph-drops-unbound-variable/query_repro.py): `python3 -I query_repro.py <fluree-binary>`. It needs no server, uses a fresh temporary ledger, and exits non-zero while the bug is present.
